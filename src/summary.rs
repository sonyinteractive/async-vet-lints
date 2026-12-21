use crate::{
    config::AsyncVetConfig,
    graph::{CallGraph, Effect, Reach, SiteReason, chain_to_site},
    visitor::{display_path, qualified_def_path},
};
use rustc_hir::def::DefKind;
use rustc_lint::LateContext;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs};

/// Bumped when the meaning of entries changes, so files from an older lint are ignored instead
/// of misread. Version 2 split locks and panics from blocking calls; earlier files have none.
pub const FORMAT_VERSION: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryFile {
    #[serde(default)]
    pub format: u32,
    pub crate_name: String,
    pub toolchain: Option<String>,
    /// Functions that reach a blocking call.
    pub entries: HashMap<String, SummaryEntry>,
    /// Functions that reach a `std::sync` lock.
    #[serde(default)]
    pub locks: HashMap<String, SummaryEntry>,
    /// Functions that reach a Tokio API that panics on a runtime thread.
    #[serde(default)]
    pub panics: HashMap<String, SummaryEntry>,
}

/// Where a function's shortest path to a sink ends.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryEntry {
    /// The sink, such as `std::thread::sleep`.
    pub sink: Option<String>,
    /// The crate-qualified function that calls the sink.
    pub site: Option<String>,
}

type Entries = HashMap<String, SummaryEntry>;

#[derive(Debug, Default, Clone)]
pub struct SummaryIndex {
    /// Entries by exporting crate, so a function cannot match another crate's summary.
    crates: HashMap<String, [Entries; 3]>,
}

fn slot(effect: Effect) -> usize {
    match effect {
        Effect::Block => 0,
        Effect::StdLock => 1,
        Effect::Panic => 2,
    }
}

impl SummaryIndex {
    /// Keys are paths within the exporting crate, so `def_path` without its crate name must match
    /// one exactly; a function of the same name in another module is a different function.
    pub fn lookup(
        &self,
        crate_name: &str,
        def_path: &str,
        effect: Effect,
    ) -> Option<&SummaryEntry> {
        let key = def_path.strip_prefix(crate_name)?.strip_prefix("::")?;
        self.crates.get(crate_name)?[slot(effect)].get(key)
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
        if sf.format != FORMAT_VERSION {
            continue;
        }
        let maps = out.crates.entry(sf.crate_name).or_default();
        maps[slot(Effect::Block)].extend(sf.entries);
        maps[slot(Effect::StdLock)].extend(sf.locks);
        maps[slot(Effect::Panic)].extend(sf.panics);
    }
    out
}

pub fn write_summary<'tcx>(
    cfg: &AsyncVetConfig,
    cx: &LateContext<'tcx>,
    graph: &CallGraph,
    reaches: &[(Effect, Reach)],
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

    let mut maps: [Entries; 3] = Default::default();
    for (effect, reach) in reaches {
        maps[slot(*effect)] = summary_entries(cx, graph, reach, *effect);
    }
    let [entries, locks, panics] = maps;

    let sf = SummaryFile {
        format: FORMAT_VERSION,
        crate_name: crate_name.clone(),
        toolchain,
        entries,
        locks,
        panics,
    };

    let out_path = cfg.summaries_dir.join(format!("{crate_name}.json"));
    if let Ok(json) = serde_json::to_string_pretty(&sf) {
        let _ = fs::write(&out_path, json);
    }
}

/// Exports the functions and closures that reach a site of `effect`, with the end of their
/// shortest path. A path that ends in another crate's summary exports that crate's site and sink.
fn summary_entries(
    cx: &LateContext<'_>,
    graph: &CallGraph,
    reach: &Reach,
    effect: Effect,
) -> Entries {
    let mut entries = Entries::new();
    for &def_id in reach.dist.keys() {
        let did = def_id.to_def_id();
        if !matches!(
            cx.tcx.def_kind(did),
            DefKind::Fn | DefKind::AssocFn | DefKind::Closure | DefKind::SyntheticCoroutineBody
        ) {
            continue;
        }
        let chain = chain_to_site(graph, reach, effect, def_id);
        let terminal = *chain.last().unwrap_or(&def_id);
        let Some(site) = graph.first_site(terminal, effect) else {
            continue;
        };
        let entry = if site.reason == SiteReason::ExternalSummary {
            SummaryEntry {
                sink: site.summary_sink.clone(),
                site: site.summary_site.clone(),
            }
        } else {
            SummaryEntry {
                sink: site.callee.map(|d| display_path(cx, d)),
                site: Some(qualified_def_path(cx, terminal.to_def_id())),
            }
        };
        entries.insert(cx.tcx.def_path_str(did), entry);
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_matches_only_the_exporting_crate_and_full_path() {
        let entry = SummaryEntry {
            sink: Some("std::thread::sleep".to_string()),
            site: None,
        };
        let mut index = SummaryIndex::default();
        index.crates.entry("crate_a".to_string()).or_default()[slot(Effect::Block)].extend([
            ("blocking_helper".to_string(), entry.clone()),
            ("helpers::blocking_async_helper".to_string(), entry),
        ]);

        assert!(
            index
                .lookup("crate_a", "crate_a::blocking_helper", Effect::Block)
                .is_some()
        );
        assert!(
            index
                .lookup(
                    "crate_a",
                    "crate_a::helpers::blocking_async_helper",
                    Effect::Block
                )
                .is_some()
        );
        // The same name in another crate or module, or as a partial segment, is a different function.
        assert!(
            index
                .lookup("crate_c", "crate_c::blocking_helper", Effect::Block)
                .is_none()
        );
        assert!(
            index
                .lookup("crate_a", "crate_a::other::blocking_helper", Effect::Block)
                .is_none()
        );
        assert!(
            index
                .lookup("crate_a", "crate_a::not_blocking_helper", Effect::Block)
                .is_none()
        );
        assert!(
            index
                .lookup(
                    "crate_a",
                    "crate_a::other::blocking_async_helper",
                    Effect::Block
                )
                .is_none()
        );
        // Each effect has its own entries.
        assert!(
            index
                .lookup("crate_a", "crate_a::blocking_helper", Effect::Panic)
                .is_none()
        );
    }

    #[test]
    fn ignores_files_written_before_the_effect_split() {
        // Before the split, a function that only takes a `std::sync` lock was exported as blocking.
        let legacy = r#"{
            "crate_name": "old_crate",
            "toolchain": null,
            "entries": {
                "helper": {
                    "may_block": true,
                    "blocking_sink": "std::sync::Mutex::lock",
                    "blocking_site": "old_crate::helper"
                }
            }
        }"#;
        let current = serde_json::json!({
            "format": FORMAT_VERSION,
            "crate_name": "new_crate",
            "toolchain": null,
            "entries": {},
            "locks": {
                "helper": { "sink": "std::sync::Mutex::lock", "site": "new_crate::helper" }
            },
            "panics": {}
        });

        let dir = std::env::temp_dir().join(format!("async-vet-summaries-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("old_crate.json"), legacy).unwrap();
        fs::write(dir.join("new_crate.json"), current.to_string()).unwrap();
        let mut cfg = AsyncVetConfig::default_with_builtins();
        cfg.summaries_enabled = true;
        cfg.summaries_dir = dir.clone();
        let index = load_summaries(&cfg);
        fs::remove_dir_all(&dir).unwrap();

        for effect in Effect::ALL {
            assert!(
                index
                    .lookup("old_crate", "old_crate::helper", effect)
                    .is_none()
            );
        }
        assert!(
            index
                .lookup("new_crate", "new_crate::helper", Effect::StdLock)
                .is_some()
        );
        assert!(
            index
                .lookup("new_crate", "new_crate::helper", Effect::Block)
                .is_none()
        );
    }
}
