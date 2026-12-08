use crate::{config::AsyncVetConfig, graph::CallGraph};
use rustc_hir::def_id::LocalDefId;
use rustc_lint::LateContext;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryFile {
    pub crate_name: String,
    pub toolchain: Option<String>,
    pub entries: HashMap<String, SummaryEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryEntry {
    pub may_block: bool,
    pub blocking_sink: Option<String>,
    pub blocking_site: Option<String>,
}

#[derive(Debug, Default, Clone)]
pub struct SummaryIndex {
    entries: HashMap<String, SummaryEntry>,
}

impl SummaryIndex {
    pub fn lookup(&self, def_path: &str) -> Option<&SummaryEntry> {
        self.entries.get(def_path).or_else(|| {
            self.entries
                .iter()
                .find(|(k, _)| def_path.ends_with(k.as_str()))
                .map(|(_, v)| v)
        })
    }
}

pub fn should_import(cfg: &AsyncVetConfig) -> bool {
    cfg.summaries_enabled
}

pub fn should_export(cfg: &AsyncVetConfig) -> bool {
    cfg.summaries_enabled
}

pub fn load_summaries(cfg: &AsyncVetConfig) -> SummaryIndex {
    let mut out = SummaryIndex::default();
    if !should_import(cfg) {
        return out;
    }
    let dir = &cfg.summaries_dir;
    let Ok(rd) = fs::read_dir(dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(sf) = serde_json::from_str::<SummaryFile>(&raw) else {
            continue;
        };
        out.entries.extend(sf.entries);
    }
    out
}

pub fn write_summary<'tcx>(
    cfg: &AsyncVetConfig,
    cx: &LateContext<'tcx>,
    graph: &CallGraph,
    may_block: &std::collections::HashSet<LocalDefId>,
    parent: &std::collections::HashMap<LocalDefId, LocalDefId>,
) {
    if !should_export(cfg) {
        return;
    }

    let _ = fs::create_dir_all(&cfg.summaries_dir);

    let crate_name = cx
        .tcx
        .crate_name(rustc_hir::def_id::LOCAL_CRATE)
        .to_string();
    let toolchain = std::env::var("RUSTUP_TOOLCHAIN").ok();

    let mut entries: HashMap<String, SummaryEntry> = HashMap::new();

    // Export only defs that are may_block=true and are functions/methods (best-effort).
    for &def_id in may_block {
        let did = def_id.to_def_id();
        match cx.tcx.def_kind(did) {
            rustc_hir::def::DefKind::Fn
            | rustc_hir::def::DefKind::AssocFn
            | rustc_hir::def::DefKind::Closure
            | rustc_hir::def::DefKind::SyntheticCoroutineBody => {}
            _ => continue,
        }

        let key = cx.tcx.def_path_str(did);
        let (blocking_site, blocking_sink) = compute_blocking_tail(cx, graph, def_id, parent);

        entries.insert(
            key,
            SummaryEntry {
                may_block: true,
                blocking_sink,
                blocking_site,
            },
        );
    }

    let sf = SummaryFile {
        crate_name: crate_name.clone(),
        toolchain,
        entries,
    };

    let out_path = cfg.summaries_dir.join(format!("{crate_name}.json"));
    if let Ok(json) = serde_json::to_string_pretty(&sf) {
        let _ = fs::write(&out_path, json);
    }
}

fn compute_blocking_tail<'tcx>(
    cx: &LateContext<'tcx>,
    graph: &CallGraph,
    start: LocalDefId,
    parent: &std::collections::HashMap<LocalDefId, LocalDefId>,
) -> (Option<String>, Option<String>) {
    // Follow parent pointers until we hit a def with a direct blocking site.
    let mut cur = start;
    for _ in 0..64 {
        if let Some(site) = graph.direct_blocking.get(&cur) {
            let blocking_site = Some(cx.tcx.def_path_str(cur.to_def_id()));
            let blocking_sink = site
                .external_blocking_sink
                .clone()
                .or_else(|| site.callee.map(|d| cx.tcx.def_path_str(d)));
            return (blocking_site, blocking_sink);
        }
        let Some(&next) = parent.get(&cur) else {
            break;
        };
        cur = next;
    }
    (None, None)
}
