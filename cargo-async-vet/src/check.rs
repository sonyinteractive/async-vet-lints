//! `cargo async-vet check`: run the lint, verify the run, report, and choose the exit status.

use crate::{
    backend::{self, ChildEnv, Operation, Request},
    bundle,
    cli::{CheckArgs, FailOn, Format},
    protocol,
    report::{self, ErrorOut, Expectations, Finding, Problem, RunData, Status, Summary},
    tools::Tools,
    ui::Ui,
    workspace::{CargoTool, Workspace},
};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
};

/// The report, before it is written.
pub struct Outcome {
    pub status: Status,
    pub complete: bool,
    pub findings: Vec<Finding>,
    pub summary: Summary,
    pub errors: Vec<ErrorOut>,
    /// Compiler errors, rendered for human output.
    pub compiler_errors: Vec<report::CompilerError>,
    pub notes: Vec<String>,
}

impl Outcome {
    /// An error before or outside the check.
    pub fn error(kind: &'static str, error: &anyhow::Error) -> Self {
        Self {
            status: Status::Error,
            complete: false,
            findings: Vec::new(),
            summary: Summary::default(),
            errors: vec![ErrorOut {
                kind,
                message: format!("{error:#}"),
            }],
            compiler_errors: Vec::new(),
            notes: Vec::new(),
        }
    }

    /// The `--report-file` couldn't be written: the results stand, but the check fails.
    pub fn report_not_written(&mut self, path: &Path, error: &std::io::Error) {
        self.status = Status::Error;
        self.errors.push(ErrorOut {
            kind: "report",
            message: format!(
                "could not write the report to `{}`: {error}",
                path.display()
            ),
        });
    }
}

pub fn run(args: &CheckArgs, ui: &Ui) -> Outcome {
    match check(args, ui) {
        Ok(outcome) => outcome,
        Err(error) => Outcome::error("setup", &error),
    }
}

fn check(args: &CheckArgs, ui: &Ui) -> Result<Outcome> {
    args.validate()?;
    let offline = args.network.no_network();
    let tools = Tools::new()?;
    tools.prepare(offline, false, ui)?;

    let cargo = CargoTool {
        toolchain: Some(tools.channel),
    };
    // Until the check ends, so `setup` can't replace the driver under it.
    let _driver = tools.use_driver()?;
    let workspace = Workspace::load(args.selection.manifest_path.as_deref(), &cargo, offline)?;
    let mut cargo_args = args.cargo_selection_args();
    cargo_args.extend(args.network.cargo_args());
    let plan = match workspace.plan(&cargo, &cargo_args, &tools.driver_path()) {
        Ok(plan) => plan,
        Err(error) => return Ok(Outcome::error("cargo", &error)),
    };
    let scope = &plan.scope;
    let configs = workspace.configs(Some(scope))?;
    let digest = workspace.config_digest(&configs);
    let with_summaries = scope
        .iter()
        .filter(|id| {
            configs
                .get(*id)
                .cloned()
                .flatten()
                .is_some_and(|config| config.summaries)
        })
        .map(|id| workspace.members[id].name.as_str())
        .collect::<Vec<_>>();
    if !with_summaries.is_empty() {
        bail!("{}", report::summaries_message(&with_summaries));
    }

    let format = if args.format == Format::Human && ui.color() {
        "--message-format=json-diagnostic-rendered-ansi"
    } else {
        "--message-format=json"
    };
    // Independent packages are still checked after one fails.
    cargo_args.extend(["--keep-going".to_string(), format.to_string()]);
    let request = Request {
        operation: Operation::Check,
        lib_path: tools.lib_path().to_string_lossy().into_owned(),
        manifest_path: Some(workspace.manifest.to_string_lossy().into_owned()),
        cargo_args,
    };
    let mut rustflags = vec![
        format!(
            "--cfg={}=\"{}\"",
            protocol::PROTOCOL_CFG,
            protocol::PROTOCOL_VERSION
        ),
        format!("--cfg=async_vet_config=\"{digest}\""),
        format!(
            "--cfg=async_vet_scope=\"{}\"",
            Workspace::scope_digest(scope)
        ),
    ];
    rustflags.extend(args.level_flags());

    let expected = Expectations {
        workspace: &workspace,
        scope,
        roots: &plan.roots,
        configs: &configs,
        lint_version: bundle::LINT_VERSION,
    };
    let (mut data, mut child_ok) = run_dylint(&tools, &request, &rustflags, offline)?;
    let mut problems = data.problems(&expected);
    let mut notes = Vec::new();
    if data.build_success() == Some(true)
        && !problems.is_empty()
        && problems.iter().all(|problem| problem.retryable)
    {
        // Cargo replays stored messages for units it considers fresh. A changed cfg makes the
        // driver run again on every member, without deleting anything a manual run uses.
        ui.warn(&format!(
            "the results of {} unit(s) were incomplete; checking again without Cargo's cached \
             results",
            problems.len()
        ));
        rustflags.push(format!("--cfg=async_vet_retry=\"{}\"", nonce()));
        (data, child_ok) = run_dylint(&tools, &request, &rustflags, offline)?;
        problems = data.problems(&expected);
        notes.push("the check ran twice because cached results were incomplete".to_string());
    }

    // A configuration edited during the run may not be what was analyzed.
    if workspace.configs(Some(scope))? != configs {
        problems.push(Problem {
            message: "an `async_vet.toml` changed during the check; run it again".to_string(),
            retryable: false,
            despite_failure: true,
        });
    }

    let findings = report::findings(&data, &workspace);
    let summary = report::summary(&data, &findings, scope);
    let compiler_errors = report::compiler_errors(&data);
    let mut errors = Vec::new();
    match data.build_success() {
        Some(true) if !child_ok => errors.push(ErrorOut {
            kind: "dylint",
            message: "Dylint failed after Cargo finished; see the messages above".to_string(),
        }),
        Some(true) => {}
        Some(false) => {
            errors.push(if !compiler_errors.is_empty() {
                ErrorOut {
                    kind: "compiler",
                    message: format!(
                        "the selected packages did not compile with `{}`; units that depend on \
                         a failed one were not checked",
                        bundle::CHANNEL
                    ),
                }
            } else if report::findings_are_errors(&data) {
                ErrorOut {
                    kind: "compiler",
                    message: "findings that are errors stopped the build; units that depend on \
                              a failed one were not checked"
                        .to_string(),
                }
            } else {
                // Such as a build script that failed when it ran; Cargo reports that only on
                // stderr.
                ErrorOut {
                    kind: "cargo",
                    message: "Cargo failed without a compiler error, such as in a build script; \
                              see Cargo's output on stderr. Units that depend on the failed one \
                              were not checked"
                        .to_string(),
                }
            });
            for error in &compiler_errors {
                errors.push(ErrorOut {
                    kind: "compiler",
                    message: error.message.clone(),
                });
            }
            if report::findings_are_errors(&data) {
                notes.push(
                    "some findings are errors because of a `deny` level, such as `-D warnings` \
                     in RUSTFLAGS or `warnings = \"deny\"` in `[lints]`. Pass \
                     `--relax-warnings-policy` to keep them as warnings in this check, and use \
                     `--fail-on any` to fail on them"
                        .to_string(),
                );
            }
        }
        None => errors.push(ErrorOut {
            kind: "dylint",
            message: "Dylint stopped before Cargo finished; see the messages above".to_string(),
        }),
    }
    // Compiler failures explain themselves; incomplete units after one are expected.
    for problem in &problems {
        if data.build_success() == Some(true) || problem.despite_failure {
            errors.push(ErrorOut {
                kind: "incomplete",
                message: problem.message.clone(),
            });
        }
    }
    if args.relax_warnings_policy {
        notes.push(
            "`--relax-warnings-policy` undid command-line `-D warnings`; explicit denies and \
             source attributes such as `#![deny(warnings)]` still apply"
                .to_string(),
        );
    }

    let complete = errors.is_empty();
    let status = if !complete {
        Status::Error
    } else if args.fail_on == FailOn::Any && !findings.is_empty() {
        Status::Violations
    } else {
        Status::Passed
    };
    Ok(Outcome {
        status,
        complete,
        findings,
        summary,
        errors,
        compiler_errors,
        notes,
    })
}

/// Runs a Dylint child and reads Cargo's messages from it.
fn run_dylint(
    tools: &Tools,
    request: &Request,
    rustflags: &[String],
    offline: bool,
) -> Result<(RunData, bool)> {
    let request_file = tools
        .root
        .join(format!("request-{}.json", std::process::id()));
    std::fs::write(&request_file, serde_json::to_vec(request)?)
        .with_context(|| format!("write `{}`", request_file.display()))?;
    let env = ChildEnv {
        rustflags: rustflags.to_vec(),
        offline,
    };
    let result = (|| -> Result<(RunData, bool)> {
        let mut child = backend::command(tools, &request_file, &env)?
            .spawn()
            .context("start Dylint")?;
        let stdout = child.stdout.take().expect("stdout is piped");
        let mut data = RunData::default();
        for line in BufReader::new(stdout).lines() {
            let line = line.context("read Cargo's output")?;
            if let Some(other) = data.ingest(&line) {
                eprintln!("{other}");
            }
        }
        let status = child.wait().context("wait for Dylint")?;
        Ok((data, status.success()))
    })();
    let _ = std::fs::remove_file(&request_file);
    result
}

fn nonce() -> String {
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{:x}{:x}", time.as_nanos(), std::process::id())
}

#[derive(Serialize)]
struct JsonReport<'a> {
    schema_version: u32,
    status: Status,
    complete: bool,
    /// `None` when the arguments couldn't be read.
    fail_on: Option<&'static str>,
    tool: Tool,
    summary: &'a Summary,
    findings: &'a [Finding],
    errors: &'a [ErrorOut],
    notes: &'a [String],
}

#[derive(Serialize)]
struct Tool {
    cargo_async_vet: &'static str,
    lint: &'static str,
    bundle: &'static str,
    dylint: &'static str,
    toolchain: &'static str,
}

/// Fails only when the JSON report couldn't be written; human output goes to stderr as the run's
/// other messages do.
pub fn write(
    outcome: &Outcome,
    format: Format,
    fail_on: Option<FailOn>,
    ui: &Ui,
) -> std::io::Result<()> {
    match format {
        Format::Json => {
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(&json(outcome, fail_on)?)?;
            stdout.flush()
        }
        Format::Human => {
            write_human(outcome, fail_on.unwrap_or_default(), ui);
            Ok(())
        }
    }
}

/// Writes the JSON report to `path`, for `--report-file`.
pub fn write_file(path: &Path, outcome: &Outcome, fail_on: Option<FailOn>) -> std::io::Result<()> {
    std::fs::write(path, json(outcome, fail_on)?)
}

fn json(outcome: &Outcome, fail_on: Option<FailOn>) -> std::io::Result<Vec<u8>> {
    let report = JsonReport {
        schema_version: 1,
        status: outcome.status,
        complete: outcome.complete,
        fail_on: fail_on.map(FailOn::as_str),
        tool: Tool {
            cargo_async_vet: env!("CARGO_PKG_VERSION"),
            lint: bundle::LINT_VERSION,
            bundle: bundle::short_hash(),
            dylint: crate::DYLINT_VERSION,
            toolchain: bundle::CHANNEL,
        },
        summary: &outcome.summary,
        findings: &outcome.findings,
        errors: &outcome.errors,
        notes: &outcome.notes,
    };
    let mut bytes = serde_json::to_vec_pretty(&report)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn write_human(outcome: &Outcome, fail_on: FailOn, ui: &Ui) {
    let mut stderr = std::io::stderr().lock();
    for finding in &outcome.findings {
        if let Some(rendered) = &finding.rendered {
            let _ = write!(stderr, "{rendered}");
            if !rendered.ends_with("\n\n") {
                let _ = writeln!(stderr);
            }
        }
    }
    for error in &outcome.compiler_errors {
        let _ = write!(stderr, "{}", error.rendered);
        if !error.rendered.ends_with("\n\n") {
            let _ = writeln!(stderr);
        }
    }
    drop(stderr);

    // Compiler errors were just shown in full.
    for error in &outcome.errors {
        let shown = error.kind == "compiler"
            && outcome
                .compiler_errors
                .iter()
                .any(|compiler| compiler.message == error.message);
        if !shown {
            ui.error(&error.message);
        }
    }
    for note in &outcome.notes {
        ui.note(note);
    }
    let summary = &outcome.summary;
    if summary.other_compiler_warnings > 0 {
        ui.note(&format!(
            "{} other compiler warning(s) are not shown; `cargo check` shows them",
            summary.other_compiler_warnings
        ));
    }
    if summary.units > 0 || outcome.complete {
        let rules = summary
            .by_rule
            .iter()
            .map(|(rule, count)| format!("{rule}: {count}"))
            .collect::<Vec<_>>()
            .join(", ");
        let findings = match summary.findings {
            0 => "no findings".to_string(),
            1 => format!("1 finding ({rules})"),
            n => format!("{n} findings ({rules})"),
        };
        let cached = if summary.units_from_cache > 0 {
            format!(", {} from cache", summary.units_from_cache)
        } else {
            String::new()
        };
        ui.status(
            "Analyzed",
            &format!(
                "{} unit(s) in {} package(s){cached}: {findings}",
                summary.units, summary.packages
            ),
        );
    }
    let result = match outcome.status {
        Status::Passed => format!("passed (`--fail-on {}`)", fail_on.as_str()),
        Status::Violations => format!("failed: findings violate `--fail-on {}`", fail_on.as_str()),
        Status::Error if outcome.complete => "error".to_string(),
        Status::Error => {
            "error: the check is incomplete, so its findings can't be trusted".to_string()
        }
    };
    ui.status("Result", &result);
}
