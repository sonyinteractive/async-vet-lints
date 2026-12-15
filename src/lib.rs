#![feature(rustc_private)]

extern crate rustc_errors;
extern crate rustc_hir;
extern crate rustc_lint;
extern crate rustc_middle;
extern crate rustc_session;
extern crate rustc_span;

mod config;
mod graph;
mod summary;
mod visitor;

use crate::{
    config::AsyncVetConfig,
    graph::{DirectBlockingReason, compare_defs, compute_may_block},
    summary::SummaryIndex,
    visitor::BodyCollector,
};
use rustc_hir::{
    Body, CoroutineDesugaring, CoroutineKind, CoroutineSource, FnDecl, intravisit::Visitor,
};
use rustc_lint::{LateContext, LateLintPass, LintStore};
use rustc_span::Span;
use std::collections::HashSet;

dylint_linting::dylint_library!();

rustc_session::declare_lint! {
    pub ASYNC_VET_MAY_BLOCK,
    Deny,
    "async code should not transitively call blocking operations"
}

pub struct AsyncVet {
    enabled: bool,
    cfg: AsyncVetConfig,
    graph: graph::CallGraph,
    summaries: SummaryIndex,
    computed: bool,
    may_block: HashSet<rustc_hir::def_id::LocalDefId>,
    parent: std::collections::HashMap<rustc_hir::def_id::LocalDefId, rustc_hir::def_id::LocalDefId>,
}

rustc_session::impl_lint_pass!(AsyncVet => [ASYNC_VET_MAY_BLOCK]);

#[unsafe(no_mangle)]
pub fn register_lints(sess: &rustc_session::Session, lint_store: &mut LintStore) {
    dylint_linting::init_config(sess);

    // Source-map files are written to rustc's dep-info, so Cargo re-runs the lint when
    // `async_vet.toml` changes instead of replaying cached diagnostics. Read errors are reported
    // when the lint pass loads the configuration.
    if let Some(path) = config::find_config_file() {
        let _ = sess.source_map().load_file(&path);
    }

    lint_store.register_lints(&[ASYNC_VET_MAY_BLOCK]);
    lint_store.register_late_lint_pass(Box::new(|tcx| Box::new(AsyncVet::new(tcx))));
}

impl AsyncVet {
    pub fn new(tcx: rustc_middle::ty::TyCtxt<'_>) -> Self {
        let (cfg, enabled) = match AsyncVetConfig::load_from_repo_root() {
            Ok(cfg) => (cfg, true),
            Err(error) => {
                tcx.dcx().err(error);
                (AsyncVetConfig::default_with_builtins(), false)
            }
        };
        let summaries = if enabled {
            summary::load_summaries(&cfg)
        } else {
            SummaryIndex::default()
        };
        Self {
            enabled,
            cfg,
            graph: graph::CallGraph::default(),
            summaries,
            computed: false,
            may_block: HashSet::new(),
            parent: std::collections::HashMap::new(),
        }
    }

    fn record_async_fn(&mut self, def_id: rustc_hir::def_id::LocalDefId, span: Span) {
        self.graph.async_defs.insert(def_id);
        self.graph.def_spans.insert(def_id, span);
    }

    fn ensure_computed(&mut self) {
        if self.computed {
            return;
        }
        let res = compute_may_block(&self.graph);
        self.may_block = res.may_block;
        self.parent = res.parent;
        self.computed = true;
    }

    fn display_def(&self, cx: &LateContext<'_>, def_id: rustc_hir::def_id::LocalDefId) -> String {
        let did = def_id.to_def_id();
        if let Some(CoroutineKind::Desugared(desugaring, source)) = cx.tcx.coroutine_kind(did)
            && matches!(
                desugaring,
                CoroutineDesugaring::Async | CoroutineDesugaring::AsyncGen
            )
        {
            let parent = self.enclosing_named_def(cx, did);
            return match source {
                CoroutineSource::Fn => parent,
                CoroutineSource::Block => format!("async block in {parent}"),
                CoroutineSource::Closure => format!("async closure in {parent}"),
            };
        }

        match cx.tcx.def_kind(did) {
            rustc_hir::def::DefKind::Closure => {
                format!("closure in {}", self.enclosing_named_def(cx, did))
            }
            rustc_hir::def::DefKind::SyntheticCoroutineBody => self.enclosing_named_def(cx, did),
            _ => cx.tcx.def_path_str(did),
        }
    }

    fn enclosing_named_def(
        &self,
        cx: &LateContext<'_>,
        def_id: rustc_hir::def_id::DefId,
    ) -> String {
        let mut current = def_id;
        for _ in 0..64 {
            let parent = cx.tcx.parent(current);
            if parent == current {
                break;
            }
            current = parent;
            if matches!(
                cx.tcx.def_kind(current),
                rustc_hir::def::DefKind::Fn | rustc_hir::def::DefKind::AssocFn
            ) {
                return cx.tcx.def_path_str(current);
            }
        }
        cx.tcx.def_path_str(def_id)
    }

    fn build_chain(
        &self,
        start: rustc_hir::def_id::LocalDefId,
    ) -> Vec<rustc_hir::def_id::LocalDefId> {
        let mut out = vec![start];
        let mut cur = start;
        let mut guard = 0usize;
        while guard < 64 {
            guard += 1;
            let Some(&next) = self.parent.get(&cur) else {
                break;
            };
            out.push(next);
            cur = next;
            if self.graph.direct_blocking.contains_key(&cur) {
                break;
            }
        }
        out
    }
}

impl<'tcx> LateLintPass<'tcx> for AsyncVet {
    fn check_fn(
        &mut self,
        cx: &LateContext<'tcx>,
        kind: rustc_hir::intravisit::FnKind<'tcx>,
        _decl: &'tcx FnDecl<'tcx>,
        body: &'tcx Body<'tcx>,
        span: Span,
        def_id: rustc_hir::def_id::LocalDefId,
    ) {
        if !self.enabled {
            return;
        }

        self.graph.def_spans.insert(def_id, span);

        if kind.asyncness().is_async() {
            self.record_async_fn(def_id, span);
        }

        let mut collector = BodyCollector::new(
            cx,
            &self.cfg,
            &mut self.graph,
            Some(&self.summaries),
            def_id,
        );
        collector.visit_body(body);
    }

    fn check_crate_post(&mut self, cx: &LateContext<'tcx>) {
        if !self.enabled {
            return;
        }

        self.ensure_computed();
        summary::write_summary(&self.cfg, cx, &self.graph, &self.may_block, &self.parent);

        let mut async_defs = self.graph.async_defs.iter().copied().collect::<Vec<_>>();
        async_defs.sort_by(|lhs, rhs| compare_defs(&self.graph, *lhs, *rhs));

        for async_def in async_defs {
            if !self.may_block.contains(&async_def) {
                continue;
            }

            let async_name = self.display_def(cx, async_def);
            // Lint at the async context's node so `#[allow]`/`#[expect]` on it or an enclosing
            // item apply; `cx.emit_span_lint` here would use the crate root's lint level.
            let hir_id = cx.tcx.local_def_id_to_hir_id(async_def);

            if let Some(site) = self.graph.direct_blocking.get(&async_def) {
                let msg = match site.reason {
                    DirectBlockingReason::UnknownCallTreatedBlocking => {
                        format!(
                            "Async context `{async_name}` calls an unknown target treated as blocking"
                        )
                    }
                    _ => {
                        let blocking_name = site
                            .external_blocking_sink
                            .clone()
                            .or_else(|| site.callee.map(|d| cx.tcx.def_path_str(d)))
                            .unwrap_or_else(|| "<unknown>".to_string());
                        format!(
                            "Async context `{async_name}` directly calls blocking function `{blocking_name}`"
                        )
                    }
                };

                cx.tcx.emit_node_span_lint(
                    ASYNC_VET_MAY_BLOCK,
                    hir_id,
                    site.span,
                    rustc_errors::DiagDecorator(|diag| {
                        diag.primary_message(msg);
                        if let Some(callee) = site.callee {
                            let callee_name = cx.tcx.def_path_str(callee);
                            diag.note(format!("blocking site: {async_name} -> {callee_name}"));
                        }
                    }),
                );
                continue;
            }

            let chain = self.build_chain(async_def);
            let last = *chain.last().unwrap_or(&async_def);
            let blocking_site = self.graph.direct_blocking.get(&last);
            let last_local_name = self.display_def(cx, last);
            let blocking_name = blocking_site
                .and_then(|s| {
                    s.external_blocking_sink
                        .clone()
                        .or_else(|| s.callee.map(|d| cx.tcx.def_path_str(d)))
                })
                .unwrap_or_else(|| "<unknown>".to_string());

            let mut chain_str = chain
                .iter()
                .take(5)
                .map(|d| self.display_def(cx, *d))
                .collect::<Vec<_>>()
                .join(" -> ");
            if chain.len() > 5 {
                chain_str.push_str(" -> ...");
            }
            chain_str.push_str(&format!(" -> {blocking_name}"));

            let span = self
                .graph
                .def_spans
                .get(&async_def)
                .copied()
                .unwrap_or(cx.tcx.def_span(async_def.to_def_id()));

            let msg = format!(
                "Async context `{async_name}` transitively calls blocking function `{blocking_name}`"
            );

            cx.tcx.emit_node_span_lint(
                ASYNC_VET_MAY_BLOCK,
                hir_id,
                span,
                rustc_errors::DiagDecorator(|diag| {
                    diag.primary_message(msg);
                    diag.note(format!("call chain: {chain_str}"));
                    diag.note(format!(
                        "blocking site: {last_local_name} -> {blocking_name}"
                    ));
                }),
            );
        }
    }
}

#[cfg(test)]
mod ui_tests {
    #[test]
    fn ui_without_dependencies() {
        let mut test = dylint_testing::ui::Test::src_base(
            env!("CARGO_CRATE_NAME"),
            concat!(env!("CARGO_MANIFEST_DIR"), "/ui"),
        );
        test.rustc_flags(["--edition=2024"]);
        test.run();
    }

    #[test]
    fn ui_rejects_invalid_config() {
        let mut test = dylint_testing::ui::Test::src_base(
            env!("CARGO_CRATE_NAME"),
            concat!(env!("CARGO_MANIFEST_DIR"), "/ui_invalid_config"),
        );
        test.rustc_flags(["--edition=2024"]);
        test.run();
    }

    #[test]
    fn ui_local_config() {
        let mut test = dylint_testing::ui::Test::src_base(
            env!("CARGO_CRATE_NAME"),
            concat!(env!("CARGO_MANIFEST_DIR"), "/ui_local_config"),
        );
        test.rustc_flags(["--edition=2024"]);
        test.run();
    }

    #[test]
    fn ui_with_tokio() {
        // Dependency-bearing fixtures need Cargo's `--extern` flags, which `ui_test_example`
        // recovers from the example target before invoking the Dylint driver.
        dylint_testing::ui_test_example(env!("CARGO_CRATE_NAME"), "allowed_tokio_boundaries");
    }
}
