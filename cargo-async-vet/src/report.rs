//! Reads Cargo's JSON messages, checks that every selected unit was analyzed, and writes the
//! human or JSON report.

use crate::{
    protocol::{self, Envelope, FindingRecord, Record, SpanRecord, UnitMarker},
    tools::same_path,
    workspace::{MemberConfig, Root, Workspace},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Debug, Deserialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
enum Message {
    CompilerArtifact(Artifact),
    CompilerMessage(CompilerMessage),
    BuildFinished {
        success: bool,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct Artifact {
    package_id: String,
    target: Target,
    profile: Profile,
    fresh: bool,
}

#[derive(Debug, Deserialize)]
struct Profile {
    /// Whether the unit was compiled with `cfg(test)`.
    test: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct CompilerMessage {
    package_id: String,
    target: Target,
    message: Diagnostic,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Diagnostic {
    message: String,
    #[serde(default)]
    code: Option<Code>,
    level: String,
    #[serde(default)]
    spans: Vec<DiagnosticSpan>,
    #[serde(default)]
    children: Vec<Diagnostic>,
    #[serde(default)]
    rendered: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct Code {
    code: String,
}

#[derive(Debug, Clone, Deserialize)]
struct DiagnosticSpan {
    file_name: String,
    line_start: u32,
    line_end: u32,
    column_start: u32,
    column_end: u32,
    is_primary: bool,
}

/// A compilation unit. Cargo's diagnostic messages don't say whether a unit was compiled with
/// `cfg(test)`, so for markers and findings `test` comes from the lint's record; for artifacts,
/// from Cargo's profile.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct UnitKey {
    package_id: String,
    target: String,
    kind: String,
    test: bool,
}

impl UnitKey {
    fn new(package_id: &str, target: &Target, test: bool) -> Self {
        Self {
            package_id: package_id.to_string(),
            target: target.name.clone(),
            kind: target.kind.join(","),
            test,
        }
    }
}

#[derive(Debug)]
struct ReceivedFinding {
    key: UnitKey,
    target: Target,
    diagnostic: Diagnostic,
    record: FindingRecord,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilerError {
    pub message: String,
    pub rendered: String,
}

/// What one Dylint run sent back.
#[derive(Debug, Default)]
pub struct RunData {
    artifacts: Vec<(UnitKey, bool)>,
    markers: BTreeMap<UnitKey, Vec<UnitMarker>>,
    findings: Vec<ReceivedFinding>,
    /// Compiler errors.
    errors: Vec<CompilerError>,
    /// Problems with records, such as an async-vet diagnostic without one.
    protocol_errors: Vec<String>,
    other_warnings: usize,
    build_success: Option<bool>,
}

impl RunData {
    /// Reads one line of Cargo's output. Lines that aren't Cargo messages are returned, so the
    /// caller can pass them on.
    pub fn ingest(&mut self, line: &str) -> Option<String> {
        let Ok(message) = serde_json::from_str::<Message>(line) else {
            return Some(line.to_string());
        };
        match message {
            Message::CompilerArtifact(artifact) => self.artifacts.push((
                UnitKey::new(
                    &artifact.package_id,
                    &artifact.target,
                    artifact.profile.test,
                ),
                artifact.fresh,
            )),
            Message::CompilerMessage(message) => self.ingest_diagnostic(message),
            Message::BuildFinished { success } => self.build_success = Some(success),
            Message::Other => {}
        }
        None
    }

    fn ingest_diagnostic(&mut self, message: CompilerMessage) {
        let target_name = message.target.name.clone();
        let mut diagnostic = message.message;
        if let Some(decoded) = Envelope::decode(&diagnostic.message) {
            match decoded {
                Ok(Envelope {
                    record: Record::Unit(marker),
                    ..
                }) => {
                    let key = UnitKey::new(&message.package_id, &message.target, marker.test);
                    self.markers.entry(key).or_default().push(marker);
                }
                Ok(_) => self.protocol_errors.push(format!(
                    "a finding record outside a diagnostic in `{target_name}`"
                )),
                Err(error) => self.protocol_errors.push(format!(
                    "unreadable unit marker in `{target_name}`: {error}"
                )),
            }
            return;
        }

        let is_async_vet = diagnostic
            .code
            .as_ref()
            .is_some_and(|code| code.code.starts_with("async_vet_"));
        if !is_async_vet {
            match diagnostic.level.as_str() {
                "error" | "error: internal compiler error" => {
                    let rendered = diagnostic
                        .rendered
                        .unwrap_or_else(|| diagnostic.message.clone());
                    self.errors.push(CompilerError {
                        message: diagnostic.message,
                        rendered,
                    });
                }
                "warning" => self.other_warnings += 1,
                _ => {}
            }
            return;
        }

        let position = diagnostic
            .children
            .iter()
            .position(|child| child.message.starts_with(protocol::NOTE_PREFIX));
        let Some(position) = position else {
            self.protocol_errors.push(format!(
                "an async-vet diagnostic without a record in `{target_name}`: {}",
                diagnostic.message
            ));
            return;
        };
        let child = diagnostic.children.remove(position);
        diagnostic.rendered = diagnostic.rendered.map(|rendered| strip_records(&rendered));
        match Envelope::decode(&child.message) {
            Some(Ok(Envelope {
                record: Record::Finding(record),
                ..
            })) => self.findings.push(ReceivedFinding {
                key: UnitKey::new(&message.package_id, &message.target, record.test),
                target: message.target,
                diagnostic,
                record,
            }),
            Some(Err(error)) => self.protocol_errors.push(format!(
                "unreadable finding record in `{target_name}`: {error}"
            )),
            _ => self.protocol_errors.push(format!(
                "a unit marker inside a diagnostic in `{target_name}`"
            )),
        }
    }

    pub fn build_success(&self) -> Option<bool> {
        self.build_success
    }
}

/// Removes protocol notes from rendered diagnostics.
fn strip_records(rendered: &str) -> String {
    rendered
        .split_inclusive('\n')
        .filter(|line| !line.contains(protocol::NOTE_PREFIX))
        .collect()
}

/// Why a run's results can't be trusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub message: String,
    /// Whether running again, without Cargo's message cache, can fix it.
    pub retryable: bool,
    /// Whether it is reported when the build failed too. Most problems are then expected: units
    /// after a failed one were never built or analyzed.
    pub despite_failure: bool,
}

/// What a complete run must show, from Cargo's plan for it.
pub struct Expectations<'a> {
    pub workspace: &'a Workspace,
    /// The packages Dylint analyzes.
    pub scope: &'a [String],
    pub roots: &'a [Root],
    pub configs: &'a BTreeMap<String, Option<MemberConfig>>,
    pub lint_version: &'a str,
}

impl RunData {
    pub fn problems(&self, expected: &Expectations<'_>) -> Vec<Problem> {
        let mut problems = Vec::new();
        let retryable = |message: String| Problem {
            message,
            retryable: true,
            despite_failure: false,
        };
        let fatal = |message: String| Problem {
            message,
            retryable: false,
            despite_failure: false,
        };
        let name = |key: &UnitKey| {
            let package = expected
                .workspace
                .members
                .get(&key.package_id)
                .map_or(key.package_id.as_str(), |package| package.name.as_str());
            let test = if key.test { " test" } else { "" };
            format!("`{package}` ({}{test} `{}`)", key.kind, key.target)
        };

        for error in &self.protocol_errors {
            problems.push(retryable(error.clone()));
        }

        let mut expected_units = BTreeMap::<&UnitKey, usize>::new();
        for (key, _) in &self.artifacts {
            if expected.scope.contains(&key.package_id) {
                *expected_units.entry(key).or_default() += 1;
            }
        }
        if expected_units.is_empty() {
            problems.push(fatal(
                "no target of the selected packages was checked; check the target and feature \
                 selection, such as `required-features`"
                    .to_string(),
            ));
        }
        // Each unit Cargo planned to check must have been built. The plan doesn't tell a library's
        // normal and test builds apart, so this is a lower bound: per target, at least as many
        // artifacts as roots.
        if self.build_success == Some(true) {
            let mut planned = BTreeMap::<&Root, usize>::new();
            for root in expected.roots {
                *planned.entry(root).or_default() += 1;
            }
            for (root, count) in planned {
                let built = self
                    .artifacts
                    .iter()
                    .filter(|(key, _)| {
                        key.package_id == root.package_id
                            && key.target == root.target
                            && key.kind == root.kind
                    })
                    .count();
                if built < count {
                    let key = UnitKey {
                        package_id: root.package_id.clone(),
                        target: root.target.clone(),
                        kind: root.kind.clone(),
                        test: false,
                    };
                    problems.push(fatal(format!(
                        "Cargo planned to check {} {count} time(s) but reported building it \
                         {built} time(s)",
                        name(&key)
                    )));
                }
            }
        }
        for (key, count) in &expected_units {
            let markers = self.markers.get(*key).map_or(0, Vec::len);
            if markers != *count {
                problems.push(retryable(format!(
                    "{} was compiled {count} time(s) but analyzed {markers} time(s)",
                    name(key)
                )));
                continue;
            }
            let mut active = BTreeMap::<&str, u32>::new();
            for marker in &self.markers[*key] {
                for (lint, count) in &marker.active {
                    *active.entry(lint.as_str()).or_default() += count;
                }
            }
            let mut received = BTreeMap::<&str, u32>::new();
            for finding in self.findings.iter().filter(|finding| finding.key == **key) {
                *received.entry(finding.record.lint.as_str()).or_default() += 1;
            }
            active.retain(|_, count| *count > 0);
            if active != received {
                problems.push(retryable(format!(
                    "{}: the lint reported {active:?} but Cargo returned {received:?}",
                    name(key)
                )));
            }
        }
        let received = self
            .markers
            .keys()
            .chain(self.findings.iter().map(|finding| &finding.key))
            .collect::<BTreeSet<_>>();
        // Results from outside the scope mean the plan isn't what ran, whether or not the build
        // finished. The lint analyzes a unit only with `CARGO_PRIMARY_PACKAGE`.
        for key in received
            .iter()
            .filter(|key| !expected.scope.contains(&key.package_id))
        {
            problems.push(Problem {
                message: format!(
                    "{} was analyzed, but Cargo's plan doesn't check that package; check whether \
                     `CARGO_PRIMARY_PACKAGE` is set for it, as Cargo's `[env]` can",
                    name(key)
                ),
                retryable: false,
                despite_failure: true,
            });
        }
        // Results for a unit Cargo didn't build mean they were matched to the wrong unit. A unit
        // that failed has no artifact, so this holds only for a build that succeeded.
        if self.build_success == Some(true) {
            let orphans = received.iter().copied().filter(|key| {
                expected.scope.contains(&key.package_id) && !expected_units.contains_key(*key)
            });
            for key in orphans {
                let flipped = UnitKey {
                    test: !key.test,
                    ..key.clone()
                };
                let message = if expected_units.contains_key(&flipped) {
                    // Such as `--cfg test` in RUSTFLAGS for a normal build.
                    format!(
                        "{} was analyzed with `cfg(test)` {}, unlike Cargo's build of it; check \
                         RUSTFLAGS for `--cfg test`",
                        name(key),
                        if key.test { "set" } else { "unset" }
                    )
                } else {
                    format!(
                        "{} was analyzed, but Cargo didn't report building it",
                        name(key)
                    )
                };
                problems.push(fatal(message));
            }
        }

        let mut with_summaries = BTreeSet::new();
        for (key, markers) in &self.markers {
            if !expected.scope.contains(&key.package_id) {
                continue;
            }
            for marker in markers {
                if marker.summaries {
                    with_summaries.insert(key.package_id.clone());
                }
                if marker.lint_version != expected.lint_version {
                    problems.push(retryable(format!(
                        "{} was analyzed by lint {} instead of {}",
                        name(key),
                        marker.lint_version,
                        expected.lint_version
                    )));
                }
                let resolved = expected.configs.get(&key.package_id).cloned().flatten();
                let matches = match (&marker.config, &resolved) {
                    (None, None) => true,
                    (Some(loaded), Some(resolved)) => {
                        same_path(Path::new(&loaded.path), &resolved.path)
                            && loaded.sha256 == resolved.sha256
                    }
                    _ => false,
                };
                if !matches {
                    let describe = |path: Option<&str>| {
                        path.map_or_else(|| "no file".to_string(), |path| format!("`{path}`"))
                    };
                    problems.push(retryable(format!(
                        "{} loaded {} as its configuration, but {} applies",
                        name(key),
                        describe(marker.config.as_ref().map(|config| config.path.as_str())),
                        describe(
                            resolved
                                .as_ref()
                                .map(|config| config.path.to_str().unwrap_or("?"))
                        )
                    )));
                }
            }
        }

        if !with_summaries.is_empty() {
            let packages = with_summaries
                .iter()
                .map(|id| {
                    expected
                        .workspace
                        .members
                        .get(id)
                        .map_or(id.as_str(), |package| package.name.as_str())
                })
                .collect::<Vec<_>>();
            problems.push(fatal(summaries_message(&packages)));
        }

        let unique = problems.iter().cloned().collect::<BTreeSet<_>>();
        unique.into_iter().collect()
    }
}

pub fn summaries_message(packages: &[&str]) -> String {
    format!(
        "cross-crate summaries are turned on for `{}`. They are files Cargo doesn't track, \
         so `cargo async-vet` can't show they were current; use `cargo dylint` for that workflow",
        packages.join("`, `")
    )
}

impl PartialOrd for Problem {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Problem {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (&self.message, self.retryable, self.despite_failure).cmp(&(
            &other.message,
            other.retryable,
            other.despite_failure,
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Passed,
    Violations,
    Error,
}

impl Status {
    pub fn exit_code(self) -> u8 {
        match self {
            Status::Passed => 0,
            Status::Violations => 1,
            Status::Error => 2,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Position {
    pub file: String,
    /// Line and column, counting from 1.
    pub start: [u32; 2],
    /// Exclusive.
    pub end: [u32; 2],
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct UnitRef {
    pub name: String,
    pub kind: String,
    pub test: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Operation {
    pub name: String,
    /// The definition that calls it.
    pub caller: String,
    pub location: Option<Position>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathOut {
    /// Where the path leaves the async context.
    pub location: Option<Position>,
    pub operation: Operation,
    pub chain: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub rule: String,
    pub level: String,
    pub package: String,
    pub targets: Vec<UnitRef>,
    pub message: String,
    pub async_context: String,
    /// The diagnostic's primary location.
    pub caller: Option<Position>,
    pub operation: Operation,
    pub chain: Vec<String>,
    /// Every path the diagnostic shows, primary first.
    pub paths: Vec<PathOut>,
    pub help: Vec<String>,
    #[serde(skip)]
    pub rendered: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ErrorOut {
    pub kind: &'static str,
    pub message: String,
}

#[derive(Debug, Default, Serialize)]
pub struct Summary {
    pub findings: usize,
    pub by_rule: BTreeMap<String, usize>,
    pub packages: usize,
    pub units: usize,
    pub units_from_cache: usize,
    pub other_compiler_warnings: usize,
}

/// The findings of a run, one per diagnostic, merging a library's normal and test builds. All
/// are kept: one from outside the plan's scope is also a problem, so the check fails.
pub fn findings(data: &RunData, workspace: &Workspace) -> Vec<Finding> {
    let mut merged: Vec<Finding> = Vec::new();
    let mut index = BTreeMap::<String, usize>::new();
    for received in &data.findings {
        let package = workspace.members.get(&received.key.package_id).map_or_else(
            || received.key.package_id.clone(),
            |package| package.name.clone(),
        );
        let unit = UnitRef {
            name: received.target.name.clone(),
            kind: received.key.kind.clone(),
            test: received.record.test,
        };
        let caller = received
            .diagnostic
            .spans
            .iter()
            .find(|span| span.is_primary)
            .map(|span| Position {
                file: normalize_file(workspace, &span.file_name),
                start: [span.line_start, span.column_start],
                end: [span.line_end, span.column_end],
            });
        // A library's normal and test builds report the same finding; only those merge.
        let mut record = received.record.clone();
        record.test = false;
        let dedup_key = serde_json::to_string(&(
            &package,
            &received.key.target,
            &received.key.kind,
            &received.diagnostic.level,
            &received.diagnostic.message,
            caller
                .as_ref()
                .map(|position| (&position.file, position.start, position.end)),
            &record,
        ))
        .expect("serialize a merge key");
        if let Some(&existing) = index.get(&dedup_key) {
            let finding = &mut merged[existing];
            if !finding.targets.contains(&unit) {
                finding.targets.push(unit);
            }
            continue;
        }

        let paths = received
            .record
            .paths
            .iter()
            .map(|path| PathOut {
                location: path.span.as_ref().map(|span| position(workspace, span)),
                operation: Operation {
                    name: path.operation.clone(),
                    caller: path.caller.clone(),
                    location: path
                        .operation_span
                        .as_ref()
                        .map(|span| position(workspace, span)),
                },
                chain: path.chain.clone(),
            })
            .collect::<Vec<_>>();
        let (operation, chain) = paths.first().map_or_else(
            || {
                (
                    Operation {
                        name: String::new(),
                        caller: String::new(),
                        location: None,
                    },
                    Vec::new(),
                )
            },
            |path| (path.operation.clone(), path.chain.clone()),
        );
        let help = received
            .diagnostic
            .children
            .iter()
            .filter(|child| child.level == "help")
            .map(|child| child.message.clone())
            .collect();
        index.insert(dedup_key, merged.len());
        merged.push(Finding {
            rule: received.record.lint.clone(),
            level: received.diagnostic.level.clone(),
            package,
            targets: vec![unit],
            message: received.diagnostic.message.clone(),
            async_context: received.record.async_context.clone(),
            caller,
            operation,
            chain,
            paths,
            help,
            rendered: received.diagnostic.rendered.clone(),
        });
    }
    // Cargo reports units in the order they finish, so sort everything a rerun could reorder.
    for finding in &mut merged {
        finding.targets.sort();
    }
    merged.sort_by_cached_key(|finding| {
        (
            finding.package.clone(),
            finding.caller.as_ref().map(|c| (c.file.clone(), c.start)),
            finding.rule.clone(),
            finding.message.clone(),
            serde_json::to_string(finding).expect("serialize a finding"),
        )
    });
    merged
}

pub fn summary(data: &RunData, findings: &[Finding], scope: &[String]) -> Summary {
    let mut by_rule = BTreeMap::new();
    for finding in findings {
        *by_rule.entry(finding.rule.clone()).or_default() += 1;
    }
    let units = data
        .artifacts
        .iter()
        .filter(|(key, _)| scope.contains(&key.package_id))
        .collect::<Vec<_>>();
    Summary {
        findings: findings.len(),
        by_rule,
        packages: scope.len(),
        units: units.len(),
        units_from_cache: units.iter().filter(|(_, fresh)| *fresh).count(),
        other_compiler_warnings: data.other_warnings,
    }
}

/// Compiler errors, each once.
pub fn compiler_errors(data: &RunData) -> Vec<CompilerError> {
    let mut errors = Vec::new();
    for error in &data.errors {
        if !errors.contains(error) {
            errors.push(error.clone());
        }
    }
    errors
}

/// Whether any finding was promoted to an error, as `-D warnings` does.
pub fn findings_are_errors(data: &RunData) -> bool {
    data.findings
        .iter()
        .any(|finding| finding.diagnostic.level == "error")
}

fn position(workspace: &Workspace, span: &SpanRecord) -> Position {
    Position {
        file: normalize_file(workspace, &span.file),
        start: span.lo,
        end: span.hi,
    }
}

/// Rustc's paths are relative to the workspace root, where Cargo runs it.
fn normalize_file(workspace: &Workspace, file: &str) -> String {
    let path = Path::new(file);
    if path.is_absolute() {
        workspace.relative(path)
    } else {
        file.replace('\\', "/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FINDING: &str = r#"{"reason":"compiler-message","package_id":"path+file:///w#demo@0.1.0","manifest_path":"/w/Cargo.toml","target":{"kind":["lib"],"crate_types":["lib"],"name":"demo","src_path":"/w/src/lib.rs","edition":"2024","doc":true,"doctest":true,"test":true},"message":{"rendered":"warning: Async context `f` directly calls blocking function `std::thread::sleep`\n --> src/lib.rs:1:20\n  |\n  = note: blocking site: f -> std::thread::sleep\n  = note: async-vet-protocol: {}\n","$message_type":"diagnostic","children":[{"children":[],"code":null,"level":"note","message":"blocking site: f -> std::thread::sleep","rendered":null,"spans":[]},{"children":[],"code":null,"level":"note","message":"async-vet-protocol: {\"v\":1,\"kind\":\"finding\",\"crate\":\"demo\",\"test\":false,\"lint\":\"async_vet_may_block\",\"root\":\"f::{closure#0}\",\"async_context\":\"f\",\"paths\":[{\"caller\":\"f\",\"operation\":\"std::thread::sleep\",\"span\":{\"file\":\"src/lib.rs\",\"lo\":[1,20],\"hi\":[1,73]},\"operation_span\":{\"file\":\"src/lib.rs\",\"lo\":[1,20],\"hi\":[1,73]},\"chain\":[\"f\",\"std::thread::sleep\"]}]}","rendered":null,"spans":[]}],"code":{"code":"async_vet_may_block","explanation":null},"level":"warning","message":"Async context `f` directly calls blocking function `std::thread::sleep`","spans":[{"byte_end":72,"byte_start":19,"column_end":73,"column_start":20,"expansion":null,"file_name":"src/lib.rs","is_primary":true,"label":null,"line_end":1,"line_start":1,"suggested_replacement":null,"suggestion_applicability":null,"text":[]}]}}"#;
    const MARKER: &str = r#"{"reason":"compiler-message","package_id":"path+file:///w#demo@0.1.0","manifest_path":"/w/Cargo.toml","target":{"kind":["lib"],"crate_types":["lib"],"name":"demo","src_path":"/w/src/lib.rs","edition":"2024","doc":true,"doctest":true,"test":true},"message":{"rendered":"note: async-vet-protocol: {}\n","$message_type":"diagnostic","children":[],"code":null,"level":"note","message":"async-vet-protocol: {\"v\":1,\"kind\":\"unit\",\"crate\":\"demo\",\"crate_types\":[\"rlib\"],\"test\":false,\"lint_version\":\"0.3.0\",\"config\":null,\"summaries\":false,\"active\":{\"async_vet_may_block\":1,\"async_vet_may_panic\":0,\"async_vet_std_lock\":0}}","spans":[]}}"#;
    const ARTIFACT: &str = r#"{"reason":"compiler-artifact","package_id":"path+file:///w#demo@0.1.0","manifest_path":"/w/Cargo.toml","target":{"kind":["lib"],"crate_types":["lib"],"name":"demo","src_path":"/w/src/lib.rs","edition":"2024","doc":true,"doctest":true,"test":true},"profile":{"opt_level":"0","debuginfo":2,"debug_assertions":true,"overflow_checks":true,"test":false},"features":[],"filenames":["/w/target/debug/deps/libdemo.rmeta"],"executable":null,"fresh":true}"#;
    const FINISHED: &str = r#"{"reason":"build-finished","success":true}"#;

    fn workspace() -> Workspace {
        Workspace::for_tests(
            "/w",
            &[("path+file:///w#demo@0.1.0", "demo", "/w/Cargo.toml")],
        )
    }

    fn expectations<'a>(
        workspace: &'a Workspace,
        scope: &'a [String],
        configs: &'a BTreeMap<String, Option<MemberConfig>>,
    ) -> Expectations<'a> {
        Expectations {
            workspace,
            scope,
            roots: &[],
            configs,
            lint_version: "0.3.0",
        }
    }

    fn run(lines: &[&str]) -> RunData {
        let mut data = RunData::default();
        for line in lines {
            assert_eq!(data.ingest(line), None);
        }
        data
    }

    #[test]
    fn a_complete_run_has_one_marker_per_unit_and_matching_counts() {
        let workspace = workspace();
        let selected = vec!["path+file:///w#demo@0.1.0".to_string()];
        let configs = BTreeMap::from([(selected[0].clone(), None)]);
        let data = run(&[FINDING, MARKER, ARTIFACT, FINISHED]);
        assert_eq!(
            data.problems(&expectations(&workspace, &selected, &configs)),
            []
        );

        let findings = findings(&data, &workspace);
        assert_eq!(findings.len(), 1);
        let finding = &findings[0];
        assert_eq!(finding.rule, "async_vet_may_block");
        assert_eq!(finding.operation.name, "std::thread::sleep");
        assert_eq!(finding.caller.as_ref().unwrap().start, [1, 20]);
        let rendered = finding.rendered.as_deref().unwrap();
        assert!(!rendered.contains("async-vet-protocol"), "{rendered}");
        assert!(rendered.contains("blocking site"), "{rendered}");
    }

    #[test]
    fn a_missing_marker_or_a_lost_finding_makes_the_run_incomplete() {
        let workspace = workspace();
        let selected = vec!["path+file:///w#demo@0.1.0".to_string()];
        let configs = BTreeMap::from([(selected[0].clone(), None)]);

        // A fresh unit whose cached messages are gone.
        let data = run(&[ARTIFACT, FINISHED]);
        let problems = data.problems(&expectations(&workspace, &selected, &configs));
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].retryable);

        // The marker counted a finding Cargo didn't return.
        let data = run(&[MARKER, ARTIFACT, FINISHED]);
        let problems = data.problems(&expectations(&workspace, &selected, &configs));
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].message.contains("Cargo returned"),
            "{problems:?}"
        );
    }

    #[test]
    fn a_different_configuration_is_reported() {
        let workspace = workspace();
        let selected = vec!["path+file:///w#demo@0.1.0".to_string()];
        let configs = BTreeMap::from([(
            selected[0].clone(),
            Some(MemberConfig {
                path: "/w/async_vet.toml".into(),
                sha256: "00".into(),
                summaries: false,
            }),
        )]);
        let data = run(&[FINDING, MARKER, ARTIFACT, FINISHED]);
        let problems = data.problems(&expectations(&workspace, &selected, &configs));
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].message.contains("configuration"),
            "{problems:?}"
        );
    }

    #[test]
    fn a_library_test_build_needs_its_own_marker() {
        let workspace = workspace();
        let selected = vec!["path+file:///w#demo@0.1.0".to_string()];
        let configs = BTreeMap::from([(selected[0].clone(), None)]);
        let test_artifact = ARTIFACT.replace(
            r#""overflow_checks":true,"test":false"#,
            r#""overflow_checks":true,"test":true"#,
        );
        assert_ne!(test_artifact, ARTIFACT);
        // Two markers from the normal build don't stand in for the test build's.
        let data = run(&[
            FINDING,
            MARKER,
            FINDING,
            MARKER,
            ARTIFACT,
            &test_artifact,
            FINISHED,
        ]);
        let problems = data.problems(&expectations(&workspace, &selected, &configs));
        assert!(
            problems
                .iter()
                .any(|problem| problem.message.contains("test")),
            "{problems:?}"
        );

        let test_finding = FINDING.replace(r#"\"test\":false"#, r#"\"test\":true"#);
        let test_marker = MARKER.replace(r#"\"test\":false"#, r#"\"test\":true"#);
        assert_ne!(test_marker, MARKER);
        let data = run(&[
            FINDING,
            MARKER,
            &test_finding,
            &test_marker,
            ARTIFACT,
            &test_artifact,
            FINISHED,
        ]);
        assert_eq!(
            data.problems(&expectations(&workspace, &selected, &configs)),
            []
        );
        // The same finding from both builds is reported once.
        let merged = findings(&data, &workspace);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].targets.len(), 2);

        // Whichever build finishes first, the report is the same.
        let reversed = run(&[
            &test_finding,
            &test_marker,
            FINDING,
            MARKER,
            &test_artifact,
            ARTIFACT,
            FINISHED,
        ]);
        let reversed = findings(&reversed, &workspace);
        assert_eq!(
            serde_json::to_string(&merged).unwrap(),
            serde_json::to_string(&reversed).unwrap()
        );
    }

    #[test]
    fn results_for_a_unit_cargo_did_not_build_are_an_error() {
        let workspace = workspace();
        let selected = vec!["path+file:///w#demo@0.1.0".to_string()];
        let configs = BTreeMap::from([(selected[0].clone(), None)]);
        let other_marker = MARKER.replace(r#""name":"demo""#, r#""name":"other""#);
        let other_finding = FINDING.replace(r#""name":"demo""#, r#""name":"other""#);
        assert_ne!(other_marker, MARKER);
        assert_ne!(other_finding, FINDING);
        for orphan in [&other_marker, &other_finding] {
            let data = run(&[FINDING, MARKER, orphan, ARTIFACT, FINISHED]);
            let problems = data.problems(&expectations(&workspace, &selected, &configs));
            assert!(
                problems.iter().any(|problem| !problem.retryable
                    && problem.message.contains("`other`")
                    && problem.message.contains("didn't report building")),
                "{problems:?}"
            );
        }

        // A normal build analyzed as a test build, as `--cfg test` in RUSTFLAGS does.
        let test_marker = MARKER.replace(r#"\"test\":false"#, r#"\"test\":true"#);
        let data = run(&[&test_marker, ARTIFACT, FINISHED]);
        let problems = data.problems(&expectations(&workspace, &selected, &configs));
        assert!(
            problems
                .iter()
                .any(|problem| !problem.retryable && problem.message.contains("`--cfg test`")),
            "{problems:?}"
        );
    }

    #[test]
    fn results_from_outside_the_plan_are_an_error_and_still_reported() {
        let workspace = Workspace::for_tests(
            "/w",
            &[
                ("path+file:///w#demo@0.1.0", "demo", "/w/Cargo.toml"),
                ("path+file:///w#other@0.1.0", "other", "/w/other/Cargo.toml"),
            ],
        );
        let scope = vec!["path+file:///w#other@0.1.0".to_string()];
        let configs = BTreeMap::from([(scope[0].clone(), None)]);
        let other_artifact = ARTIFACT
            .replace("#demo@", "#other@")
            .replace(r#""name":"demo""#, r#""name":"other""#);
        let other_marker = MARKER
            .replace("#demo@", "#other@")
            .replace(r#""name":"demo""#, r#""name":"other""#)
            .replace(
                r#"\"async_vet_may_block\":1"#,
                r#"\"async_vet_may_block\":0"#,
            );
        // `demo` isn't in the scope, as when Cargo checks a package the selection meant to
        // leave out. Whether or not the build failed, that's an error.
        for finished in [FINISHED, r#"{"reason":"build-finished","success":false}"#] {
            let data = run(&[
                FINDING,
                MARKER,
                &other_marker,
                &other_artifact,
                ARTIFACT,
                finished,
            ]);
            let problems = data.problems(&expectations(&workspace, &scope, &configs));
            assert!(
                problems.iter().any(|problem| !problem.retryable
                    && problem.despite_failure
                    && problem.message.contains("`demo`")
                    && problem.message.contains("plan doesn't check")),
                "{problems:?}"
            );
            assert_eq!(findings(&data, &workspace).len(), 1);
        }
    }

    #[test]
    fn every_planned_root_must_be_built() {
        let workspace = workspace();
        let scope = vec!["path+file:///w#demo@0.1.0".to_string()];
        let configs = BTreeMap::from([(scope[0].clone(), None)]);
        let root = Root {
            package_id: scope[0].clone(),
            target: "demo".to_string(),
            kind: "lib".to_string(),
        };
        let bin = Root {
            target: "demo-cli".to_string(),
            kind: "bin".to_string(),
            ..root.clone()
        };
        let data = run(&[FINDING, MARKER, ARTIFACT, FINISHED]);
        let mut expected = expectations(&workspace, &scope, &configs);
        let roots = [root.clone()];
        expected.roots = &roots;
        assert_eq!(data.problems(&expected), []);

        // A binary Cargo planned and never reported, and a library planned for both builds.
        let roots = [root.clone(), root, bin];
        expected.roots = &roots;
        let problems = data.problems(&expected);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(
            problems.iter().all(|problem| !problem.retryable
                && problem.message.starts_with("Cargo planned to check"))
        );
    }

    #[test]
    fn nothing_compiled_is_an_error() {
        let workspace = workspace();
        let selected = vec!["path+file:///w#demo@0.1.0".to_string()];
        let configs = BTreeMap::from([(selected[0].clone(), None)]);
        let data = run(&[FINISHED]);
        let problems = data.problems(&expectations(&workspace, &selected, &configs));
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(!problems[0].retryable);
    }

    #[test]
    fn unselected_packages_are_not_expected() {
        let workspace = workspace();
        let selected = vec!["path+file:///w#other@0.1.0".to_string()];
        let configs = BTreeMap::new();
        // An unselected package's unit without a marker is no problem; only that nothing
        // selected was compiled is.
        let data = run(&[ARTIFACT, FINISHED]);
        let problems = data.problems(&expectations(&workspace, &selected, &configs));
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].message.starts_with("no target"), "{problems:?}");
    }

    #[test]
    fn other_lines_are_returned() {
        let mut data = RunData::default();
        assert_eq!(data.ingest("not json"), Some("not json".to_string()));
        assert_eq!(data.ingest(r#"{"reason":"build-script-executed"}"#), None);
    }
}
