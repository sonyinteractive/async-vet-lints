use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_span::Span;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet, VecDeque},
};

/// What a direct site does to an async context that reaches it. Each effect has its own lint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Effect {
    /// Blocks the executor thread (`async_vet_may_block`).
    Block,
    /// Waits for a `std::sync` lock (`async_vet_std_lock`).
    StdLock,
    /// Panics when it runs on a Tokio runtime thread (`async_vet_may_panic`).
    Panic,
}

impl Effect {
    pub const ALL: [Effect; 3] = [Effect::Block, Effect::StdLock, Effect::Panic];
}

#[derive(Debug, Clone)]
pub struct DirectSite {
    pub callee: Option<DefId>,
    pub span: Span,
    pub reason: SiteReason,
    pub effect: Effect,
    /// For `SiteReason::ExternalSummary`: the sink and the function that calls it, as exported by
    /// the callee's crate.
    pub summary_sink: Option<String>,
    pub summary_site: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteReason {
    KnownFn,
    KnownMethod,
    UnknownCallTreatedBlocking,
    ExternalSummary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    pub callee: LocalDefId,
    /// The call in the caller's body; `None` for the link from an `async fn` to its body.
    pub span: Option<Span>,
}

impl Edge {
    /// Path lengths count calls, so the link from an `async fn` to its body is free.
    pub fn cost(&self) -> usize {
        usize::from(self.span.is_some())
    }
}

#[derive(Default)]
pub struct CallGraph {
    /// caller -> local callees, one entry per distinct call site (intra-crate only)
    pub edges: HashMap<LocalDefId, Vec<Edge>>,
    /// caller -> every direct site in its body
    pub direct_sites: HashMap<LocalDefId, Vec<DirectSite>>,
    /// def_id -> span for reporting
    pub def_spans: HashMap<LocalDefId, Span>,
    /// nodes that are "async contexts" (async fn + async blocks)
    pub async_defs: HashSet<LocalDefId>,
}

/// The definitions that reach a direct site of one effect.
#[derive(Default)]
pub struct Reach {
    /// Each definition that reaches a site, and the number of calls on its shortest path to one.
    pub dist: HashMap<LocalDefId, usize>,
    /// The next definition on a shortest path to a direct site, for chain reconstruction.
    pub next: HashMap<LocalDefId, LocalDefId>,
}

impl Reach {
    pub fn contains(&self, def: LocalDefId) -> bool {
        self.dist.contains_key(&def)
    }
}

impl CallGraph {
    pub fn add_edge(&mut self, caller: LocalDefId, callee: LocalDefId, span: Option<Span>) {
        let edge = Edge { callee, span };
        let edges = self.edges.entry(caller).or_default();
        if !edges.contains(&edge) {
            edges.push(edge);
        }
    }

    /// An async block's body is visited from its parent and on its own, so a site can be
    /// recorded twice. Different sinks at one span, as a macro can write, are kept.
    pub fn add_direct_site(&mut self, caller: LocalDefId, site: DirectSite) {
        let sites = self.direct_sites.entry(caller).or_default();
        if !sites.iter().any(|known| {
            known.span == site.span && known.effect == site.effect && known.callee == site.callee
        }) {
            sites.push(site);
        }
    }

    pub fn sites(&self, def: LocalDefId, effect: Effect) -> impl Iterator<Item = &DirectSite> {
        self.direct_sites
            .get(&def)
            .into_iter()
            .flatten()
            .filter(move |site| site.effect == effect)
    }

    /// The body coroutine of an `async fn` item, which it links to with a span-less edge.
    pub fn async_body(&self, def: LocalDefId) -> Option<LocalDefId> {
        self.edges
            .get(&def)?
            .iter()
            .find(|edge| edge.span.is_none())
            .map(|edge| edge.callee)
    }

    /// The earliest direct site of `effect` in `def`, by source position.
    pub fn first_site(&self, def: LocalDefId, effect: Effect) -> Option<&DirectSite> {
        self.sites(def, effect)
            .min_by_key(|site| (site.span.lo(), site.span.hi()))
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

pub fn compute_reach(graph: &CallGraph, effect: Effect) -> Reach {
    // Reverse edges for efficient propagation, with the cheapest edge per caller.
    let mut reverse: HashMap<LocalDefId, Vec<(LocalDefId, usize)>> = HashMap::new();
    for (caller, edges) in &graph.edges {
        for edge in edges {
            reverse
                .entry(edge.callee)
                .or_default()
                .push((*caller, edge.cost()));
        }
    }
    for callers in reverse.values_mut() {
        callers.sort_by(|lhs, rhs| compare_defs(graph, lhs.0, rhs.0).then(lhs.1.cmp(&rhs.1)));
        callers.dedup_by_key(|(caller, _)| *caller);
    }

    let mut result = Reach::default();
    let mut seeds: Vec<LocalDefId> = graph
        .direct_sites
        .iter()
        .filter(|(_, sites)| sites.iter().any(|site| site.effect == effect))
        .map(|(def, _)| *def)
        .collect();
    seeds.sort_by(|lhs, rhs| compare_defs(graph, *lhs, *rhs));
    let mut queue: VecDeque<LocalDefId> = seeds.iter().copied().collect();

    for &f in &seeds {
        result.dist.insert(f, 0);
    }

    // A 0-1 breadth-first search selects a path with the fewest calls. Sorting both the seeds and
    // reverse edges makes ties resolve by source order instead of HashMap iteration order.
    while let Some(reached) = queue.pop_front() {
        let dist = result.dist[&reached];
        for &(caller, cost) in reverse.get(&reached).into_iter().flatten() {
            let via = dist + cost;
            if result.dist.get(&caller).is_some_and(|&known| known <= via) {
                continue;
            }
            result.dist.insert(caller, via);
            result.next.insert(caller, reached);
            if cost == 0 {
                queue.push_front(caller);
            } else {
                queue.push_back(caller);
            }
        }
    }

    result
}

/// The definitions from `start` to the first one with a direct site of `effect`, following the
/// shortest-path links of `reach`.
pub fn chain_to_site(
    graph: &CallGraph,
    reach: &Reach,
    effect: Effect,
    start: LocalDefId,
) -> Vec<LocalDefId> {
    let mut out = vec![start];
    let mut cur = start;
    // `next` links form a forest rooted at direct sites, so a chain visits each node once.
    for _ in 0..=reach.next.len() {
        if graph.first_site(cur, effect).is_some() {
            break;
        }
        let Some(&next) = reach.next.get(&cur) else {
            break;
        };
        out.push(next);
        cur = next;
    }
    out
}
