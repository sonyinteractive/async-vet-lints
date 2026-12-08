use crate::{
    config::{AsyncVetConfig, UnknownMode},
    graph::{CallGraph, DirectBlockingReason, DirectBlockingSite},
    summary::SummaryIndex,
};
use rustc_hir::{
    ClosureKind, CoroutineDesugaring, CoroutineKind, Expr, ExprKind, QPath,
    def::{DefKind, Res},
    def_id::{DefId, LOCAL_CRATE, LocalDefId},
    intravisit::{Visitor, walk_expr},
};
use rustc_lint::LateContext;
use rustc_middle::ty::Ty;

pub struct BodyCollector<'a, 'tcx> {
    pub cx: &'a LateContext<'tcx>,
    pub cfg: &'a AsyncVetConfig,
    pub graph: &'a mut CallGraph,
    pub summaries: Option<&'a SummaryIndex>,
    pub caller: LocalDefId,
    pub in_boundary: usize,
}

impl<'a, 'tcx> BodyCollector<'a, 'tcx> {
    pub fn new(
        cx: &'a LateContext<'tcx>,
        cfg: &'a AsyncVetConfig,
        graph: &'a mut CallGraph,
        summaries: Option<&'a SummaryIndex>,
        caller: LocalDefId,
    ) -> Self {
        Self {
            cx,
            cfg,
            graph,
            summaries,
            caller,
            in_boundary: 0,
        }
    }

    fn def_path(&self, def_id: DefId) -> String {
        qualified_def_path(self.cx, def_id)
    }

    fn matches_any(def_path: &str, patterns: &[String]) -> bool {
        patterns.iter().any(|p| path_matches(def_path, p))
    }

    fn is_boundary(&self, callee: DefId) -> bool {
        let p = self.def_path(callee);
        Self::matches_any(&p, &self.cfg.boundaries)
    }

    fn is_known_eager_closure_executor(&self, callee: DefId) -> bool {
        let path = self.def_path(callee);
        path.ends_with("::Iterator::for_each")
    }

    fn is_blocking_fn(&self, callee: DefId) -> bool {
        Self::matches_any(&self.def_path(callee), &self.cfg.blocking_functions)
    }

    fn mark_unknown_blocking(&mut self, span: rustc_span::Span) {
        if self.in_boundary > 0 {
            return;
        }
        if self.cfg.unknown_mode != UnknownMode::AssumeBlocking {
            return;
        }
        self.graph.set_direct_blocking_if_absent(
            self.caller,
            DirectBlockingSite {
                callee: None,
                span,
                reason: DirectBlockingReason::UnknownCallTreatedBlocking,
                external_blocking_sink: None,
            },
        );
    }

    fn handle_call(&mut self, expr: &'tcx Expr<'tcx>, callee_expr: &'tcx Expr<'tcx>) {
        let callee_def = resolve_call_def_id(self.cx, callee_expr);
        let Some(callee_def) = callee_def else {
            self.mark_unknown_blocking(expr.span);
            return;
        };

        if self.in_boundary == 0 {
            if callee_def.is_local() {
                self.graph.add_edge(self.caller, callee_def.expect_local());
            } else {
                self.maybe_mark_external_summary_blocking(expr.span, callee_def);
            }
            if self.is_blocking_fn(callee_def) {
                self.graph.set_direct_blocking_if_absent(
                    self.caller,
                    DirectBlockingSite {
                        callee: Some(callee_def),
                        span: expr.span,
                        reason: DirectBlockingReason::KnownBlockingFn,
                        external_blocking_sink: None,
                    },
                );
            }
        }
    }

    fn handle_method_call(&mut self, expr: &'tcx Expr<'tcx>) {
        let callee_def = self.cx.typeck_results().type_dependent_def_id(expr.hir_id);
        let Some(callee_def) = callee_def else {
            self.mark_unknown_blocking(expr.span);
            return;
        };

        if self.in_boundary == 0 {
            if callee_def.is_local() {
                self.graph.add_edge(self.caller, callee_def.expect_local());
            } else {
                self.maybe_mark_external_summary_blocking(expr.span, callee_def);
            }
            if self.is_blocking_fn(callee_def)
                || blocking_method_by_receiver_type(self.cx, self.cfg, expr)
            {
                self.graph.set_direct_blocking_if_absent(
                    self.caller,
                    DirectBlockingSite {
                        callee: Some(callee_def),
                        span: expr.span,
                        reason: DirectBlockingReason::KnownBlockingMethod,
                        external_blocking_sink: None,
                    },
                );
            }
        }
    }

    fn handle_async_closure(&mut self, expr: &'tcx Expr<'tcx>) {
        let ExprKind::Closure(closure) = expr.kind else {
            return;
        };

        if let ClosureKind::CoroutineClosure(desugaring) = closure.kind {
            if matches!(
                desugaring,
                CoroutineDesugaring::Async | CoroutineDesugaring::AsyncGen
            ) {
                let body = self.cx.tcx.hir_body(closure.body);
                self.handle_async_closure(body.value);
            }
            return;
        }

        let ClosureKind::Coroutine(CoroutineKind::Desugared(desugaring, _source)) = closure.kind
        else {
            return;
        };
        if !matches!(
            desugaring,
            CoroutineDesugaring::Async | CoroutineDesugaring::AsyncGen
        ) {
            return;
        }

        let owner = closure.def_id;
        self.graph.async_defs.insert(owner);
        self.graph.def_spans.insert(owner, expr.span);

        let saved = self.caller;
        self.caller = owner;
        let body = self.cx.tcx.hir_body(closure.body);
        self.visit_body(body);
        self.caller = saved;
    }

    fn connect_eager_closure(&mut self, expr: &'tcx Expr<'tcx>) {
        let ExprKind::Closure(closure) = expr.kind else {
            return;
        };
        if closure.kind != ClosureKind::Closure {
            return;
        }

        self.graph.def_spans.insert(closure.def_id, expr.span);
        self.graph.add_edge(self.caller, closure.def_id);
    }

    fn maybe_mark_external_summary_blocking(&mut self, span: rustc_span::Span, callee_def: DefId) {
        let Some(index) = self.summaries else {
            return;
        };
        let callee_path = self.cx.tcx.def_path_str(callee_def);
        let Some(entry) = index.lookup(&callee_path) else {
            return;
        };
        if !entry.may_block {
            return;
        }
        self.graph.set_direct_blocking_if_absent(
            self.caller,
            DirectBlockingSite {
                callee: Some(callee_def),
                span,
                reason: DirectBlockingReason::ExternalSummary,
                external_blocking_sink: entry.blocking_sink.clone(),
            },
        );
    }
}

impl<'tcx> Visitor<'tcx> for BodyCollector<'_, 'tcx> {
    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        match expr.kind {
            ExprKind::Call(callee_expr, args) => {
                self.handle_call(expr, callee_expr);

                let is_boundary = resolve_call_def_id(self.cx, callee_expr)
                    .is_some_and(|did| self.is_boundary(did));
                if is_boundary {
                    self.visit_expr(callee_expr);
                    for arg in args {
                        if matches!(arg.kind, ExprKind::Closure(_)) {
                            self.in_boundary += 1;
                            self.visit_expr(arg);
                            self.in_boundary -= 1;
                        } else {
                            self.visit_expr(arg);
                        }
                    }
                    return;
                }

                walk_expr(self, expr);
            }
            ExprKind::MethodCall(..) => {
                self.handle_method_call(expr);

                let callee = self.cx.typeck_results().type_dependent_def_id(expr.hir_id);
                let is_boundary = callee.is_some_and(|did| self.is_boundary(did));

                if is_boundary {
                    if let ExprKind::MethodCall(_, receiver, args, _) = expr.kind {
                        self.visit_expr(receiver);
                        for arg in args {
                            if matches!(arg.kind, ExprKind::Closure(_)) {
                                self.in_boundary += 1;
                                self.visit_expr(arg);
                                self.in_boundary -= 1;
                            } else {
                                self.visit_expr(arg);
                            }
                        }
                    }
                    return;
                }

                if callee.is_some_and(|did| self.is_known_eager_closure_executor(did))
                    && let ExprKind::MethodCall(_, _, args, _) = expr.kind
                {
                    for arg in args {
                        self.connect_eager_closure(arg);
                    }
                }

                walk_expr(self, expr);
            }
            ExprKind::Closure(_) => {
                self.handle_async_closure(expr);
                walk_expr(self, expr);
            }
            _ => walk_expr(self, expr),
        }
    }
}

/// `def_path_str` omits the crate name for items of the crate being compiled and includes the
/// generic arguments of a method's type, as in `std::sync::Mutex::<T>::lock`. Normalizing both lets
/// a configured `my_crate::Type::method` match inside `my_crate`, from its dependents, and on
/// generic types.
fn qualified_def_path(cx: &LateContext<'_>, def_id: DefId) -> String {
    let path = strip_generic_args(&cx.tcx.def_path_str(def_id));
    if !def_id.is_local() {
        return path;
    }
    let path = path.strip_prefix("crate::").unwrap_or(&path);
    format!("{}::{path}", cx.tcx.crate_name(LOCAL_CRATE))
}

/// A configured path matches the full path or a suffix of whole `::`-separated segments.
fn path_matches(def_path: &str, pattern: &str) -> bool {
    def_path
        .strip_suffix(pattern)
        .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with("::"))
}

/// Removes `::<...>` generic argument lists: `std::sync::Mutex::<T>::lock` becomes
/// `std::sync::Mutex::lock`.
pub(crate) fn strip_generic_args(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut depth = 0usize;
    let mut prev = '\0';
    let mut rest = path;
    while let Some(c) = rest.chars().next() {
        if depth == 0 && rest.starts_with("::<") {
            depth = 1;
            prev = '<';
            rest = &rest[3..];
            continue;
        }
        match c {
            _ if depth == 0 => out.push(c),
            '<' => depth += 1,
            // The `>` of an `->` in a function type does not close a list.
            '>' if prev != '-' => depth -= 1,
            _ => {}
        }
        prev = c;
        rest = &rest[c.len_utf8()..];
    }
    out
}

fn resolve_call_def_id<'tcx>(
    cx: &LateContext<'tcx>,
    callee_expr: &'tcx Expr<'tcx>,
) -> Option<DefId> {
    match callee_expr.kind {
        ExprKind::Path(ref qpath) => match qpath {
            QPath::Resolved(_, path) => match path.res {
                Res::Def(DefKind::Fn | DefKind::AssocFn, def_id) => Some(def_id),
                Res::Def(_, def_id) => Some(def_id),
                _ => None,
            },
            _ => Some(
                cx.typeck_results()
                    .qpath_res(qpath, callee_expr.hir_id)
                    .opt_def_id()?,
            ),
        },
        _ => None,
    }
}

fn blocking_method_by_receiver_type<'tcx>(
    cx: &LateContext<'tcx>,
    cfg: &AsyncVetConfig,
    expr: &'tcx Expr<'tcx>,
) -> bool {
    let ExprKind::MethodCall(segment, receiver, _, _) = expr.kind else {
        return false;
    };
    let method_name = segment.ident.as_str();

    // Methods that are commonly blocking on sync std types.
    // This is intentionally conservative and relies on the receiver type being a configured
    // blocking type.
    if !matches!(
        method_name,
        // std::sync primitives / threads
        "lock" | "wait" | "wait_timeout" | "join" |
        // channels
        "recv" | "recv_timeout" |
        // std::io Read/Write/BufRead
        "read" | "read_exact" | "read_to_end" | "read_to_string" |
        "write" | "write_all" | "flush" |
        "read_line" | "read_until" |
        // networking (rare as method, but harmless here)
        "accept" | "connect"
    ) {
        return false;
    }

    let ty: Ty<'tcx> = cx.typeck_results().expr_ty(receiver);
    receiver_type_may_block(cx, cfg, ty, 0)
}

fn receiver_type_may_block<'tcx>(
    cx: &LateContext<'tcx>,
    cfg: &AsyncVetConfig,
    ty: Ty<'tcx>,
    depth: usize,
) -> bool {
    if depth >= 8 {
        return false;
    }

    let ty = ty.peel_refs();
    let rustc_middle::ty::Adt(adt_def, _) = ty.kind() else {
        return false;
    };
    let def_path = qualified_def_path(cx, adt_def.did());

    if cfg
        .blocking_types
        .iter()
        .any(|t| path_matches(&def_path, t))
    {
        return true;
    }

    let is_std_io_wrapper = def_path.starts_with("std::io::")
        && ["::BufReader", "::BufWriter", "::LineWriter"]
            .iter()
            .any(|suffix| def_path.ends_with(suffix));

    is_std_io_wrapper
        && ty
            .walk()
            .skip(1)
            .filter_map(|arg| arg.as_type())
            .any(|inner| receiver_type_may_block(cx, cfg, inner, depth + 1))
}

#[cfg(test)]
mod tests {
    use super::{path_matches, strip_generic_args};

    #[test]
    fn strips_generic_argument_lists() {
        for (path, expected) in [
            ("std::sync::Mutex::<T>::lock", "std::sync::Mutex::lock"),
            (
                "std::collections::HashMap::<K, V, S>::get",
                "std::collections::HashMap::get",
            ),
            (
                "my_crate::Pool::<Vec<u8>, fn() -> u8>::get",
                "my_crate::Pool::get",
            ),
            ("std::fs::File::open", "std::fs::File::open"),
            (
                "<my_crate::A as my_crate::B>::run",
                "<my_crate::A as my_crate::B>::run",
            ),
        ] {
            assert_eq!(strip_generic_args(path), expected, "{path}");
        }
    }

    #[test]
    fn matches_full_paths_and_whole_segment_suffixes() {
        for pattern in ["my_crate::legacy::call", "legacy::call", "call"] {
            assert!(path_matches("my_crate::legacy::call", pattern), "{pattern}");
        }
    }

    #[test]
    fn rejects_partial_segments() {
        for pattern in ["y_crate::legacy::call", "acy::call", "all", "Reader"] {
            assert!(
                !path_matches("my_crate::legacy::call", pattern),
                "{pattern}"
            );
        }
        assert!(!path_matches("std::io::BufReader", "Reader"));
    }
}
