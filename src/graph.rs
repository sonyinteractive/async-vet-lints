use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_span::Span;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet, VecDeque},
};

#[derive(Debug, Clone)]
pub struct DirectBlockingSite {
    pub callee: Option<DefId>,
    pub span: Span,
    pub reason: DirectBlockingReason,
    pub external_blocking_sink: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectBlockingReason {
    KnownBlockingFn,
    KnownBlockingMethod,
    UnknownCallTreatedBlocking,
    ExternalSummary,
}

#[derive(Default)]
pub struct CallGraph {
    /// caller -> local callees (intra-crate only)
    pub edges: HashMap<LocalDefId, Vec<LocalDefId>>,
    /// caller -> first direct blocking site
    pub direct_blocking: HashMap<LocalDefId, DirectBlockingSite>,
    /// def_id -> span for reporting
    pub def_spans: HashMap<LocalDefId, Span>,
    /// nodes that are "async contexts" (async fn + async blocks)
    pub async_defs: HashSet<LocalDefId>,
}

#[derive(Default)]
pub struct MayBlockResult {
    pub may_block: HashSet<LocalDefId>,
    /// predecessor mapping for chain reconstruction: f -> g
    pub parent: HashMap<LocalDefId, LocalDefId>,
}

impl CallGraph {
    pub fn add_edge(&mut self, caller: LocalDefId, callee: LocalDefId) {
        let callees = self.edges.entry(caller).or_default();
        if !callees.contains(&callee) {
            callees.push(callee);
        }
    }

    pub fn set_direct_blocking_if_absent(&mut self, caller: LocalDefId, site: DirectBlockingSite) {
        match self.direct_blocking.entry(caller) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(site);
            }
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                let current = entry.get();
                if (site.span.lo(), site.span.hi()) < (current.span.lo(), current.span.hi()) {
                    entry.insert(site);
                }
            }
        }
    }
}

/// Compare definitions by source position, with the local definition index used only to make the
/// ordering total for generated definitions that share a span.
pub fn compare_defs(graph: &CallGraph, lhs: LocalDefId, rhs: LocalDefId) -> Ordering {
    let lhs_span = graph.def_spans.get(&lhs).copied().unwrap_or_default();
    let rhs_span = graph.def_spans.get(&rhs).copied().unwrap_or_default();

    (lhs_span.lo(), lhs_span.hi())
        .cmp(&(rhs_span.lo(), rhs_span.hi()))
        .then_with(|| lhs.local_def_index.cmp(&rhs.local_def_index))
}

pub fn compute_may_block(graph: &CallGraph) -> MayBlockResult {
    // Reverse edges for efficient propagation.
    let mut reverse: HashMap<LocalDefId, Vec<LocalDefId>> = HashMap::new();
    for (caller, callees) in &graph.edges {
        for callee in callees {
            reverse.entry(*callee).or_default().push(*caller);
        }
    }
    for callers in reverse.values_mut() {
        callers.sort_by(|lhs, rhs| compare_defs(graph, *lhs, *rhs));
        callers.dedup();
    }

    let mut result = MayBlockResult::default();
    let mut seeds: Vec<LocalDefId> = graph.direct_blocking.keys().copied().collect();
    seeds.sort_by(|lhs, rhs| compare_defs(graph, *lhs, *rhs));
    let mut queue: VecDeque<LocalDefId> = seeds.iter().copied().collect();

    for &f in &seeds {
        result.may_block.insert(f);
    }

    // Breadth-first propagation selects a shortest call chain. Sorting both the seeds and reverse
    // edges makes ties resolve by source order instead of HashMap iteration order.
    while let Some(blocking) = queue.pop_front() {
        if let Some(callers) = reverse.get(&blocking) {
            for &caller in callers {
                if result.may_block.insert(caller) {
                    result.parent.insert(caller, blocking);
                    queue.push_back(caller);
                }
            }
        }
    }

    result
}
