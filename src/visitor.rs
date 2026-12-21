use crate::{
    config::{AsyncVetConfig, UnknownMode},
    graph::{CallGraph, DirectSite, Effect, SiteReason},
    summary::SummaryIndex,
};
use rustc_ast::LitKind;
use rustc_crate_store::{ExternCrate, ExternCrateSource};
use rustc_hir::{
    Body, ClosureKind, CoroutineDesugaring, CoroutineKind, CoroutineSource, Expr, ExprKind, HirId,
    MatchSource, Pat, PatKind, QPath, Stmt, StmtKind, UnOp,
    def::{DefKind, Res},
    def_id::{CrateNum, DefId, LOCAL_CRATE, LocalDefId},
    intravisit::{Visitor, walk_expr, walk_stmt},
};
use rustc_lint::LateContext;
use rustc_middle::ty::Ty;
use rustc_span::{Span, sym};
use std::collections::HashSet;

/// Tokio APIs that run the future passed to them as a separate task.
const TASK_SPAWNERS: &[&str] = &[
    "tokio::spawn",
    "tokio::task::spawn",
    "tokio::task::spawn_local",
    "tokio::runtime::Handle::spawn",
    "tokio::runtime::Runtime::spawn",
    "tokio::task::JoinSet::spawn",
    "tokio::task::JoinSet::spawn_on",
    "tokio::task::JoinSet::spawn_local",
    "tokio::task::JoinSet::spawn_local_on",
    "tokio::task::LocalSet::spawn_local",
];

/// `tracing` adapters that wrap a future without polling it.
const LAZY_FUTURE_ADAPTERS: &[&str] = &[
    "instrument",
    "in_current_span",
    "with_subscriber",
    "with_current_subscriber",
];

/// `core` methods that call a closure argument before they return.
const CLOSURE_RUNNING_METHODS: &[(&str, &[&str])] = &[
    (
        "Option",
        &[
            "map",
            "map_or",
            "map_or_else",
            "and_then",
            "or_else",
            "unwrap_or_else",
            "ok_or_else",
            "filter",
            "inspect",
            "is_some_and",
            "is_none_or",
            "get_or_insert_with",
            "take_if",
        ],
    ),
    (
        "Result",
        &[
            "map",
            "map_err",
            "map_or",
            "map_or_else",
            "and_then",
            "or_else",
            "unwrap_or_else",
            "inspect",
            "inspect_err",
            "is_ok_and",
            "is_err_and",
        ],
    ),
    ("Iterator", EAGER_ITERATOR_METHODS),
];

/// `Iterator` methods that consume the iterator and call a closure argument before they return.
const EAGER_ITERATOR_METHODS: &[&str] = &[
    "for_each",
    "try_for_each",
    "fold",
    "try_fold",
    "reduce",
    "any",
    "all",
    "find",
    "find_map",
    "position",
    "partition",
    "max_by",
    "max_by_key",
    "min_by",
    "min_by_key",
];

/// `Iterator` adapters that call a closure argument only when the iterator is consumed.
const LAZY_ITERATOR_ADAPTERS: &[&str] = &[
    "map",
    "filter",
    "filter_map",
    "flat_map",
    "inspect",
    "map_while",
    "scan",
    "skip_while",
    "take_while",
];

/// `Iterator` adapters without a closure argument, which consume the adapters before them only
/// when they are consumed themselves.
const PASSING_ITERATOR_ADAPTERS: &[&str] = &[
    "enumerate",
    "zip",
    "chain",
    "take",
    "skip",
    "step_by",
    "rev",
    "cloned",
    "copied",
    "peekable",
    "fuse",
    "flatten",
];

/// `Iterator` methods without a closure argument that consume the iterator before they return.
const ITERATOR_CONSUMERS: &[&str] = &[
    "collect", "count", "sum", "product", "last", "nth", "max", "min", "unzip",
];

pub struct BodyCollector<'a, 'tcx> {
    pub cx: &'a LateContext<'tcx>,
    pub cfg: &'a AsyncVetConfig,
    pub graph: &'a mut CallGraph,
    pub summaries: Option<&'a SummaryIndex>,
    pub caller: LocalDefId,
    pub in_boundary: usize,
    /// `async fn` calls whose futures do not run in the caller: handed to a task spawner, or
    /// dropped without being polled.
    detached_calls: HashSet<HirId>,
    /// The Tokio crate whose `Handle::try_current()` found no runtime, in a branch that runs only
    /// then and cannot suspend.
    no_runtime: Option<CrateNum>,
}

/// The `Result` variant a pattern matches; `Ok` records whether its fields match anything.
enum ResultPattern {
    Ok { catch_all: bool },
    Err,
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
            detached_calls: HashSet::new(),
            no_runtime: None,
        }
    }

    /// Records the calls and sites of `body`, the body of `caller`.
    pub fn collect(&mut self, body: &'tcx Body<'tcx>) {
        let mut scan = UnpolledScan {
            cx: self.cx,
            reads: HashSet::new(),
            candidates: Vec::new(),
        };
        scan.visit_body(body);
        self.detached_calls.extend(
            scan.candidates
                .into_iter()
                .filter(|(_, binding)| binding.is_none_or(|b| !scan.reads.contains(&b)))
                .map(|(call, _)| call),
        );
        self.visit_body(body);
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

    /// A `core` method of `owner` named in `methods`.
    fn is_core_method(&self, callee: DefId, owner: &str, methods: &[&str]) -> bool {
        if !self.is_core(callee) {
            return false;
        }
        let path = self.def_path(callee);
        methods
            .iter()
            .any(|method| path_matches(&path, &format!("{owner}::{method}")))
    }

    fn is_known_eager_closure_executor(&self, callee: DefId) -> bool {
        CLOSURE_RUNNING_METHODS
            .iter()
            .any(|(owner, methods)| self.is_core_method(callee, owner, methods))
    }

    fn is_iterator_consumer(&self, callee: DefId) -> bool {
        self.is_core_method(callee, "Iterator", ITERATOR_CONSUMERS)
            || self.is_core_method(callee, "Iterator", EAGER_ITERATOR_METHODS)
    }

    /// Connects the closures of the lazy adapters that `iter` chains, for an iterator consumed
    /// where it is written.
    fn connect_lazy_adapters(&mut self, mut iter: &'tcx Expr<'tcx>) {
        while let ExprKind::MethodCall(_, receiver, args, _) = iter.kind {
            let Some(did) = self.cx.typeck_results().type_dependent_def_id(iter.hir_id) else {
                return;
            };
            if self.is_core_method(did, "Iterator", LAZY_ITERATOR_ADAPTERS) {
                for arg in args {
                    self.connect_eager_closure(iter, arg);
                }
            } else if !self.is_core_method(did, "Iterator", PASSING_ITERATOR_ADAPTERS) {
                return;
            }
            iter = receiver;
        }
    }

    fn is_task_spawner(&self, callee: DefId) -> bool {
        // The crate check keeps a local `mod tokio` from matching.
        let path = self.def_path(callee);
        self.is_tokio(callee)
            && TASK_SPAWNERS
                .iter()
                .any(|spawner| path_matches(&path, spawner))
    }

    fn is_lazy_future_adapter(&self, expr: &Expr<'tcx>) -> bool {
        let tcx = self.cx.tcx;
        self.cx
            .typeck_results()
            .type_dependent_def_id(expr.hir_id)
            .is_some_and(|did| {
                tcx.crate_name(did.krate).as_str() == "tracing"
                    && LAZY_FUTURE_ADAPTERS.contains(&tcx.item_name(did).as_str())
            })
    }

    /// The effect of calling `callee` at `expr`, if it is a direct site. Panics are checked
    /// first, and a configured blocking function or type takes precedence over the lock list.
    fn site_effect(&self, expr: &'tcx Expr<'tcx>, callee: DefId) -> Option<Effect> {
        let path = self.def_path(callee);
        if self.is_tokio(callee) && Self::matches_any(&path, &self.cfg.panic_functions) {
            // A zero timeout returns before Tokio checks whether it may block, and without a
            // runtime there is nothing to check against.
            let zero_timeout = path.ends_with("::shutdown_timeout")
                && timeout_arg(expr).is_some_and(|arg| self.is_zero_duration(arg));
            let no_runtime = self.no_runtime == Some(callee.krate);
            return (!zero_timeout && !no_runtime).then_some(Effect::Panic);
        }
        if Self::matches_any(&path, &self.cfg.blocking_functions)
            || blocking_method_by_receiver_type(self.cx, self.cfg, expr)
        {
            return Some(Effect::Block);
        }
        Self::matches_any(&path, &self.cfg.std_lock_functions).then_some(Effect::StdLock)
    }

    /// `Duration::ZERO`, `Duration::default()`, `Duration::new(0, 0)`, or a `Duration::from_*`
    /// constructor called with a literal zero.
    fn is_zero_duration(&self, expr: &'tcx Expr<'tcx>) -> bool {
        let is_duration_item = |did: DefId, names: &[&str]| {
            let path = self.def_path(did);
            self.is_core(did)
                && names
                    .iter()
                    .any(|name| path_matches(&path, &format!("time::Duration::{name}")))
        };
        match expr.kind {
            ExprKind::Path(ref qpath) => self
                .cx
                .typeck_results()
                .qpath_res(qpath, expr.hir_id)
                .opt_def_id()
                .is_some_and(|did| is_duration_item(did, &["ZERO"])),
            ExprKind::Call(callee, args) => {
                let Some(did) = resolve_call_def_id(self.cx, callee) else {
                    return false;
                };
                match args {
                    [] => {
                        self.is_core(did)
                            && path_matches(&self.def_path(did), "default::Default::default")
                            && self.is_duration(self.cx.typeck_results().expr_ty(expr))
                    }
                    [value] => {
                        is_duration_item(
                            did,
                            &[
                                "from_secs",
                                "from_millis",
                                "from_micros",
                                "from_nanos",
                                "from_secs_f32",
                                "from_secs_f64",
                            ],
                        ) && is_zero_literal(value)
                    }
                    [secs, nanos] => {
                        is_duration_item(did, &["new"])
                            && is_zero_literal(secs)
                            && is_zero_literal(nanos)
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    fn is_duration(&self, ty: Ty<'tcx>) -> bool {
        matches!(ty.kind(), rustc_middle::ty::Adt(adt, _)
            if self.is_core(adt.did()) && path_matches(&self.def_path(adt.did()), "time::Duration"))
    }

    /// Defined in `core`, as `std::time::Duration` is, so a local type of the same name is not.
    fn is_core(&self, did: DefId) -> bool {
        self.cx.tcx.crate_name(did.krate).as_str() == "core"
    }

    fn is_tokio(&self, did: DefId) -> bool {
        self.cx.tcx.crate_name(did.krate).as_str() == "tokio"
    }

    /// The Tokio crate of a `tokio::runtime::Handle::try_current()` call.
    fn try_current_crate(&self, expr: &'tcx Expr<'tcx>) -> Option<CrateNum> {
        let ExprKind::Call(callee, []) = expr.kind else {
            return None;
        };
        let did = resolve_call_def_id(self.cx, callee)?;
        (self.is_tokio(did)
            && path_matches(&self.def_path(did), "tokio::runtime::Handle::try_current"))
        .then_some(did.krate)
    }

    /// For an `if` condition that tests `Handle::try_current()`, whether the then-branch is the
    /// one that runs without a runtime, and the Tokio crate tested. The then-branch is for
    /// `is_err()` or `let Err(_)`, the else-branch for `is_ok()` or `let Ok(_)`, flipped by `!`.
    fn no_runtime_branch(&self, cond: &'tcx Expr<'tcx>) -> Option<(bool, CrateNum)> {
        match cond.kind {
            ExprKind::DropTemps(inner) => self.no_runtime_branch(inner),
            ExprKind::Unary(UnOp::Not, inner) => self
                .no_runtime_branch(inner)
                .map(|(then, krate)| (!then, krate)),
            ExprKind::MethodCall(_, receiver, [], _) => {
                let krate = self.try_current_crate(receiver)?;
                let did = self
                    .cx
                    .typeck_results()
                    .type_dependent_def_id(cond.hir_id)?;
                if self.is_core_method(did, "result::Result", &["is_err"]) {
                    Some((true, krate))
                } else if self.is_core_method(did, "result::Result", &["is_ok"]) {
                    Some((false, krate))
                } else {
                    None
                }
            }
            ExprKind::Let(let_expr) => {
                let krate = self.try_current_crate(let_expr.init)?;
                match self.result_pattern(let_expr.pat)? {
                    ResultPattern::Err => Some((true, krate)),
                    ResultPattern::Ok { catch_all: true } => Some((false, krate)),
                    ResultPattern::Ok { catch_all: false } => None,
                }
            }
            _ => None,
        }
    }

    fn result_pattern(&self, pat: &Pat<'_>) -> Option<ResultPattern> {
        let PatKind::TupleStruct(ref qpath, fields, _) = pat.kind else {
            return None;
        };
        let Res::Def(DefKind::Ctor(..), ctor) = self.cx.qpath_res(qpath, pat.hir_id) else {
            return None;
        };
        let tcx = self.cx.tcx;
        let variant = tcx.opt_parent(ctor)?;
        if !tcx.is_diagnostic_item(sym::Result, tcx.opt_parent(variant)?) {
            return None;
        }
        match tcx.item_name(variant) {
            sym::Err => Some(ResultPattern::Err),
            sym::Ok => Some(ResultPattern::Ok {
                catch_all: fields.iter().all(is_catch_all),
            }),
            _ => None,
        }
    }

    /// Visits a branch and its match guard. If the branch runs only when `no_runtime`'s
    /// `try_current()` failed and cannot suspend, which would let the future resume on a runtime,
    /// the direct calls in it are made without that crate's runtime.
    fn visit_branch(
        &mut self,
        guard: Option<&'tcx Expr<'tcx>>,
        branch: &'tcx Expr<'tcx>,
        no_runtime: Option<CrateNum>,
    ) {
        let outer = self.no_runtime;
        if no_runtime.is_some() && !guard.is_some_and(suspends) && !suspends(branch) {
            self.no_runtime = no_runtime;
        }
        if let Some(guard) = guard {
            self.visit_expr(guard);
        }
        self.visit_expr(branch);
        self.no_runtime = outer;
    }

    /// `match Handle::try_current()`: an `Err(_)` arm runs without a runtime, and so does a
    /// catch-all arm after an unguarded `Ok(_)` arm, unless an earlier guard can suspend.
    fn visit_try_current_match(
        &mut self,
        scrutinee: &'tcx Expr<'tcx>,
        arms: &'tcx [rustc_hir::Arm<'tcx>],
        krate: CrateNum,
    ) {
        self.visit_expr(scrutinee);
        let (mut ok_handled, mut suspended) = (false, false);
        for arm in arms {
            let without_runtime = !suspended
                && match self.result_pattern(arm.pat) {
                    Some(ResultPattern::Err) => true,
                    Some(ResultPattern::Ok { catch_all }) => {
                        ok_handled |= catch_all && arm.guard.is_none();
                        false
                    }
                    None => ok_handled && is_catch_all(arm.pat),
                };
            self.visit_branch(arm.guard, arm.body, without_runtime.then_some(krate));
            suspended |= arm.guard.is_some_and(suspends);
        }
    }

    /// Records the `async fn` call whose future a spawner argument hands off, looking through
    /// `tracing` adapters such as `.instrument(span)`. Calling an `async fn` only constructs its
    /// future, so the spawned body does not run in the caller. Its arguments, including any
    /// `.await`, still do, and so does a future passed through other methods, which may poll it.
    fn mark_spawned_future(&mut self, mut arg: &'tcx Expr<'tcx>) {
        loop {
            if is_async_fn_call(self.cx, arg) {
                self.detached_calls.insert(arg.hir_id);
                return;
            }
            let ExprKind::MethodCall(_, receiver, _, _) = arg.kind else {
                return;
            };
            if !self.is_lazy_future_adapter(arg) {
                return;
            }
            arg = receiver;
        }
    }

    fn mark_unknown_blocking(&mut self, span: Span) {
        if self.in_boundary > 0 {
            return;
        }
        if self.cfg.unknown_mode != UnknownMode::AssumeBlocking {
            return;
        }
        self.graph.add_direct_site(
            self.caller,
            DirectSite {
                callee: None,
                span,
                reason: SiteReason::UnknownCallTreatedBlocking,
                effect: Effect::Block,
                summary_sink: None,
                summary_site: None,
            },
        );
    }

    /// Records a resolved call: an edge to a local callee, the sites a dependency's summary
    /// exports for an external one, and a direct site if the callee is a known sink.
    fn record_call(&mut self, expr: &'tcx Expr<'tcx>, callee_def: DefId, reason: SiteReason) {
        if self.in_boundary > 0 || self.detached_calls.contains(&expr.hir_id) {
            return;
        }
        if let Some(callee) = callee_def.as_local() {
            self.graph.add_edge(self.caller, callee, Some(expr.span));
        }
        // Before summary sites, so a known sink is reported as itself.
        if let Some(effect) = self.site_effect(expr, callee_def) {
            self.graph.add_direct_site(
                self.caller,
                DirectSite {
                    callee: Some(callee_def),
                    span: expr.span,
                    reason,
                    effect,
                    summary_sink: None,
                    summary_site: None,
                },
            );
        }
        if !callee_def.is_local() {
            self.add_external_summary_sites(expr.span, callee_def);
        }
    }

    fn handle_call(&mut self, expr: &'tcx Expr<'tcx>, callee_expr: &'tcx Expr<'tcx>) {
        match resolve_call_def_id(self.cx, callee_expr) {
            Some(callee_def) => self.record_call(expr, callee_def, SiteReason::KnownFn),
            None => self.mark_unknown_blocking(expr.span),
        }
    }

    fn handle_method_call(&mut self, expr: &'tcx Expr<'tcx>) {
        match self.cx.typeck_results().type_dependent_def_id(expr.hir_id) {
            Some(callee_def) => self.record_call(expr, callee_def, SiteReason::KnownMethod),
            None => self.mark_unknown_blocking(expr.span),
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

        let ClosureKind::Coroutine(CoroutineKind::Desugared(desugaring, source)) = closure.kind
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

        // An `async fn` body is a separate coroutine. Linking the function to it lets callers
        // that call or await the function inherit its status.
        if source == CoroutineSource::Fn {
            self.graph.add_edge(self.caller, owner, None);
        }

        // The body may be polled by a runtime, as by the `block_on` it is passed to.
        let (saved_caller, saved_no_runtime) = (self.caller, self.no_runtime);
        self.caller = owner;
        self.no_runtime = None;
        let body = self.cx.tcx.hir_body(closure.body);
        self.visit_body(body);
        (self.caller, self.no_runtime) = (saved_caller, saved_no_runtime);
    }

    fn connect_eager_closure(&mut self, call: &'tcx Expr<'tcx>, arg: &'tcx Expr<'tcx>) {
        let ExprKind::Closure(closure) = arg.kind else {
            return;
        };
        if closure.kind != ClosureKind::Closure {
            return;
        }

        self.graph.def_spans.insert(closure.def_id, arg.span);
        self.graph
            .add_edge(self.caller, closure.def_id, Some(call.span));
    }

    fn add_external_summary_sites(&mut self, span: Span, callee_def: DefId) {
        let Some(index) = self.summaries else {
            return;
        };
        let callee_crate = self.cx.tcx.crate_name(callee_def.krate);
        // The defining path, not a re-export, matches the key the defining crate exported.
        let callee_path =
            rustc_middle::ty::print::with_no_visible_paths!(self.cx.tcx.def_path_str(callee_def));
        for effect in Effect::ALL {
            let Some(entry) = index.lookup(callee_crate.as_str(), &callee_path, effect) else {
                continue;
            };
            self.graph.add_direct_site(
                self.caller,
                DirectSite {
                    callee: Some(callee_def),
                    span,
                    reason: SiteReason::ExternalSummary,
                    effect,
                    summary_sink: entry.sink.clone(),
                    summary_site: entry.site.clone(),
                },
            );
        }
    }
}

impl<'tcx> Visitor<'tcx> for BodyCollector<'_, 'tcx> {
    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        match expr.kind {
            // A closure called where it is written runs in the caller, like a block.
            ExprKind::Call(callee_expr, _)
                if let ExprKind::Closure(closure) = callee_expr.kind
                    && closure.kind == ClosureKind::Closure =>
            {
                if self.in_boundary == 0 {
                    self.graph
                        .def_spans
                        .insert(closure.def_id, callee_expr.span);
                    self.graph
                        .add_edge(self.caller, closure.def_id, Some(expr.span));
                }
                walk_expr(self, expr);
            }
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

                if resolve_call_def_id(self.cx, callee_expr)
                    .is_some_and(|did| self.is_task_spawner(did))
                {
                    for arg in args {
                        self.mark_spawned_future(arg);
                    }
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

                if callee.is_some_and(|did| self.is_task_spawner(did))
                    && let ExprKind::MethodCall(_, _, args, _) = expr.kind
                {
                    for arg in args {
                        self.mark_spawned_future(arg);
                    }
                }

                if callee.is_some_and(|did| self.is_known_eager_closure_executor(did))
                    && let ExprKind::MethodCall(_, _, args, _) = expr.kind
                {
                    for arg in args {
                        self.connect_eager_closure(expr, arg);
                    }
                }

                if callee.is_some_and(|did| self.is_iterator_consumer(did))
                    && let ExprKind::MethodCall(_, receiver, _, _) = expr.kind
                {
                    self.connect_lazy_adapters(receiver);
                }

                walk_expr(self, expr);
            }
            ExprKind::Closure(_) => {
                self.handle_async_closure(expr);
                walk_expr(self, expr);
            }
            ExprKind::If(cond, then, otherwise)
                if let Some((then_without_runtime, krate)) = self.no_runtime_branch(cond) =>
            {
                self.visit_expr(cond);
                self.visit_branch(None, then, then_without_runtime.then_some(krate));
                if let Some(otherwise) = otherwise {
                    self.visit_branch(None, otherwise, (!then_without_runtime).then_some(krate));
                }
            }
            ExprKind::Match(scrutinee, arms, MatchSource::Normal)
                if let Some(krate) = self.try_current_crate(scrutinee) =>
            {
                self.visit_try_current_match(scrutinee, arms, krate);
            }
            // `for` consumes the iterator it is given.
            ExprKind::Match(head, _, MatchSource::ForLoopDesugar) => {
                if let ExprKind::Call(_, [iter]) = head.kind {
                    self.connect_lazy_adapters(iter);
                }
                walk_expr(self, expr);
            }
            _ => walk_expr(self, expr),
        }
    }
}

/// A pattern that matches any value: `_` or a plain binding.
fn is_catch_all(pat: &Pat<'_>) -> bool {
    matches!(pat.kind, PatKind::Wild | PatKind::Binding(_, _, _, None))
}

/// Whether `expr` can suspend the function it is written in: an `.await` or `yield` outside the
/// closures and async blocks it contains.
fn suspends(expr: &Expr<'_>) -> bool {
    struct Finder(bool);
    impl<'v> Visitor<'v> for Finder {
        fn visit_expr(&mut self, expr: &'v Expr<'v>) {
            if matches!(expr.kind, ExprKind::Yield(..)) {
                self.0 = true;
            } else if !self.0 {
                walk_expr(self, expr);
            }
        }
    }
    let mut finder = Finder(false);
    finder.visit_expr(expr);
    finder.0
}

/// Finds `async fn` calls whose future is dropped without being polled, so its body never runs:
/// a call statement, `let _ = call;`, `drop(call)`, or `let x = call;` where `x` is never read.
/// Nested closure and async block bodies are scanned too, because a binding can be read inside
/// them.
struct UnpolledScan<'a, 'tcx> {
    cx: &'a LateContext<'tcx>,
    reads: HashSet<HirId>,
    /// The call, and the binding that holds its future, if any.
    candidates: Vec<(HirId, Option<HirId>)>,
}

impl<'tcx> Visitor<'tcx> for UnpolledScan<'_, 'tcx> {
    fn visit_stmt(&mut self, stmt: &'tcx Stmt<'tcx>) {
        match stmt.kind {
            StmtKind::Semi(expr) if is_async_fn_call(self.cx, expr) => {
                self.candidates.push((expr.hir_id, None));
            }
            StmtKind::Let(local)
                if let Some(init) = local.init
                    && local.els.is_none()
                    && is_async_fn_call(self.cx, init) =>
            {
                match local.pat.kind {
                    PatKind::Wild => self.candidates.push((init.hir_id, None)),
                    PatKind::Binding(_, binding, _, None) => {
                        self.candidates.push((init.hir_id, Some(binding)));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        match expr.kind {
            ExprKind::Path(QPath::Resolved(None, path)) => {
                if let Res::Local(binding) = path.res {
                    self.reads.insert(binding);
                }
            }
            ExprKind::Closure(closure) => {
                self.visit_body(self.cx.tcx.hir_body(closure.body));
            }
            ExprKind::Call(callee, [arg])
                if resolve_call_def_id(self.cx, callee)
                    .is_some_and(|did| self.cx.tcx.is_diagnostic_item(sym::mem_drop, did))
                    && is_async_fn_call(self.cx, arg) =>
            {
                self.candidates.push((arg.hir_id, None));
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

fn is_async_fn_call<'tcx>(cx: &LateContext<'tcx>, expr: &'tcx Expr<'tcx>) -> bool {
    let callee = match expr.kind {
        ExprKind::Call(callee_expr, _) => resolve_call_def_id(cx, callee_expr),
        ExprKind::MethodCall(..) => cx.typeck_results().type_dependent_def_id(expr.hir_id),
        _ => None,
    };
    callee.is_some_and(|did| {
        matches!(cx.tcx.def_kind(did), DefKind::Fn | DefKind::AssocFn)
            && cx.tcx.asyncness(did).is_async()
    })
}

/// The duration argument of `rt.shutdown_timeout(d)` or `Runtime::shutdown_timeout(rt, d)`.
fn timeout_arg<'tcx>(expr: &'tcx Expr<'tcx>) -> Option<&'tcx Expr<'tcx>> {
    match expr.kind {
        ExprKind::MethodCall(_, _, args, _) => args.first(),
        ExprKind::Call(_, args) => args.get(1),
        _ => None,
    }
}

fn is_zero_literal(expr: &Expr<'_>) -> bool {
    let ExprKind::Lit(lit) = expr.kind else {
        return false;
    };
    match lit.node {
        LitKind::Int(value, _) => value.get() == 0,
        LitKind::Float(value, _) => value.as_str().replace('_', "").parse() == Ok(0.0_f64),
        _ => false,
    }
}

/// `def_path_str` omits the crate name for items of the crate being compiled and includes the
/// generic arguments of a method's type, as in `std::sync::Mutex::<T>::lock`. Normalizing both lets
/// a configured `my_crate::Type::method` match inside `my_crate`, from its dependents, and on
/// generic types.
pub(crate) fn qualified_def_path(cx: &LateContext<'_>, def_id: DefId) -> String {
    let path = strip_generic_args(&cx.tcx.def_path_str(def_id));
    if !def_id.is_local() {
        return unaliased_crate_path(cx, def_id.krate, path);
    }
    let path = path.strip_prefix("crate::").unwrap_or(&path);
    format!("{}::{path}", cx.tcx.crate_name(LOCAL_CRATE))
}

/// How a diagnostic names `def_id`: as rustc prints it, but with an aliased crate's own name.
pub(crate) fn display_path(cx: &LateContext<'_>, def_id: DefId) -> String {
    let path = cx.tcx.def_path_str(def_id);
    if def_id.is_local() {
        return path;
    }
    unaliased_crate_path(cx, def_id.krate, path)
}

/// After `extern crate foo as bar;`, rustc prints every path into `foo` as `bar::...`, even one
/// written as `foo::...`. Configured paths name the crate, so the alias is replaced by its name.
fn unaliased_crate_path(cx: &LateContext<'_>, krate: CrateNum, path: String) -> String {
    let Some(&ExternCrate {
        src: ExternCrateSource::Extern(item),
        dependency_of: LOCAL_CRATE,
        ..
    }) = cx.tcx.extern_crate(krate)
    else {
        return path;
    };
    let alias = rustc_middle::ty::print::with_no_visible_paths!(cx.tcx.def_path_str(item));
    match path
        .strip_prefix(alias.as_str())
        .and_then(|rest| rest.strip_prefix("::"))
    {
        Some(rest) => format!("{}::{rest}", cx.tcx.crate_name(krate)),
        None => path,
    }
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
