// Records exchanged between the lint and `cargo-async-vet`, and the configuration discovery rule
// both of them apply. The frontend compiles this file with `include!`, so it has no inner
// attributes and depends only on `serde`, `serde_json` and `sha2`.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// Bumped when a record changes meaning. The frontend rejects records of another version.
pub const PROTOCOL_VERSION: u32 = 1;

/// Each record is a diagnostic note: this prefix, then one line of JSON.
pub const NOTE_PREFIX: &str = "async-vet-protocol: ";

/// Records are written only when rustc gets `--cfg=async_vet_protocol="1"`.
pub const PROTOCOL_CFG: &str = "async_vet_protocol";

pub const CONFIG_FILE: &str = "async_vet.toml";

/// The lints, in the order of `active` counts.
pub const LINT_NAMES: [&str; 3] = [
    "async_vet_may_block",
    "async_vet_may_panic",
    "async_vet_std_lock",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub v: u32,
    #[serde(flatten)]
    pub record: Record,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Record {
    Finding(FindingRecord),
    Unit(UnitMarker),
}

/// Attached to each emitted async-vet diagnostic, so `#[allow]` and `#[expect]` remove it too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindingRecord {
    #[serde(rename = "crate")]
    pub crate_name: String,
    /// Whether the unit was compiled with `--test`, which Cargo's diagnostic messages don't say.
    pub test: bool,
    pub lint: String,
    /// The async context's definition path, such as `server::handle::{closure#0}`.
    pub root: String,
    /// The async context as the diagnostic names it.
    pub async_context: String,
    /// The paths the diagnostic shows, primary first. Not every reachable operation.
    pub paths: Vec<PathRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathRecord {
    /// The definition that calls the operation.
    pub caller: String,
    /// The blocking, locking or panicking operation.
    pub operation: String,
    /// Where the path leaves the async context.
    pub span: Option<SpanRecord>,
    /// The call of the operation, or `None` if it is in another crate or its macro.
    pub operation_span: Option<SpanRecord>,
    /// From the async context to the operation.
    pub chain: Vec<String>,
}

/// A source range. Lines and columns count from 1; the end is exclusive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpanRecord {
    pub file: String,
    pub lo: [u32; 2],
    pub hi: [u32; 2],
}

/// One per compilation unit the lint ran on, emitted as a plain note that lint levels can't
/// remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitMarker {
    #[serde(rename = "crate")]
    pub crate_name: String,
    pub crate_types: Vec<String>,
    pub test: bool,
    pub lint_version: String,
    /// The configuration file the lint loaded, or `None` for the built-in defaults.
    pub config: Option<ConfigRef>,
    /// Whether cross-crate summaries were read or written, which a verified check rejects.
    pub summaries: bool,
    /// Diagnostics emitted at warning or error level, by lint name.
    pub active: BTreeMap<String, u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigRef {
    pub path: String,
    pub sha256: String,
}

impl Envelope {
    pub fn new(record: Record) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            record,
        }
    }

    /// The note text for this record.
    pub fn encode(&self) -> String {
        let json = serde_json::to_string(self).expect("protocol records serialize");
        format!("{NOTE_PREFIX}{json}")
    }

    /// Parses a note written by `encode`. Used by the frontend; the lint only writes. `None` if `message` is not a protocol note; an error if
    /// it is one but can't be read.
    #[allow(dead_code)]
    pub fn decode(message: &str) -> Option<Result<Self, String>> {
        let json = message.strip_prefix(NOTE_PREFIX)?;
        Some(
            serde_json::from_str::<Self>(json)
                .map_err(|error| error.to_string())
                .and_then(|envelope| {
                    if envelope.v == PROTOCOL_VERSION {
                        Ok(envelope)
                    } else {
                        Err(format!(
                            "protocol version {} instead of {PROTOCOL_VERSION}",
                            envelope.v
                        ))
                    }
                }),
        )
    }
}

/// The `async_vet.toml` that applies to a crate whose manifest is in `manifest_dir`: the first one
/// found there or in a parent directory.
pub fn find_config(manifest_dir: &Path) -> Option<PathBuf> {
    let mut dir = manifest_dir.to_path_buf();
    loop {
        let candidate = dir.join(CONFIG_FILE);
        if candidate.exists() {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// How the lint reads a `summaries` string, kept for configurations written before it became a
/// boolean. `None` for a word it rejects.
pub fn summaries_word(word: &str) -> Option<bool> {
    match word.trim().to_ascii_lowercase().as_str() {
        "off" | "false" | "0" | "no" => Some(false),
        "on" | "true" | "1" | "yes" | "both" | "export" | "import" => Some(true),
        _ => None,
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
