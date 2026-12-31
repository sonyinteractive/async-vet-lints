//! `cargo async-vet`: runs the async-vet Dylint library on a Cargo workspace with a pinned
//! toolchain, checks that every selected unit was analyzed, and reports with a stable exit status.

mod backend;
mod bundle;
mod check;
mod cli;
mod protocol;
mod report;
mod tools;
mod ui;
mod workspace;

use crate::{
    check::Outcome,
    cli::{CheckArgs, Cli, Command, DoctorArgs, Format, SetupArgs},
    tools::{HOST, Tools},
    ui::Ui,
    workspace::{CargoTool, Workspace},
};
use anyhow::Result;
use clap::Parser;
use std::{ffi::OsString, path::Path, process::ExitCode};

/// Must match the `dylint` pin in `Cargo.toml`.
pub const DYLINT_VERSION: &str = "6.4.0";

fn main() -> ExitCode {
    let mut args = std::env::args_os().collect::<Vec<_>>();
    // Cargo runs `cargo-async-vet async-vet <args>` for `cargo async-vet <args>`.
    if args.get(1).is_some_and(|arg| arg == "async-vet") {
        args.remove(1);
    }
    if args.get(1).is_some_and(|arg| arg == backend::CHILD_COMMAND) {
        return backend::child_main(&args[2..]);
    }

    let ui = Ui::new();
    let cli = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(error) => return argument_error(&args, error),
    };
    if cli.version {
        print!("{}", version_text());
        return ExitCode::SUCCESS;
    }
    match cli.command {
        None => run_check(&cli.check, &ui),
        Some(Command::Check(args)) => run_check(&args, &ui),
        Some(Command::Doctor(args)) => doctor(&args, &ui),
        Some(Command::Setup(args)) => setup(&args, &ui),
    }
}

fn run_check(args: &CheckArgs, ui: &Ui) -> ExitCode {
    let mut outcome = check::run(args, ui);
    if let Some(path) = &args.report_file {
        write_report_file(path, &mut outcome, Some(args.fail_on));
    }
    if let Err(error) = check::write(&outcome, args.format, Some(args.fail_on), ui) {
        ui.error(&format!("could not write the report: {error}"));
        return ExitCode::from(2);
    }
    ExitCode::from(outcome.status.exit_code())
}

/// Writes the `--report-file` before the other output, so a failure is part of the result there.
fn write_report_file(path: &Path, outcome: &mut Outcome, fail_on: Option<cli::FailOn>) {
    if let Err(error) = check::write_file(path, outcome, fail_on) {
        outcome.report_not_written(path, &error);
    }
}

/// Clap's usage errors exit with 2, as every error does here. With `--format json`, stdout still
/// gets a report, and so does a `--report-file`.
fn argument_error(args: &[OsString], error: clap::Error) -> ExitCode {
    let wants_json = requested_value(args, "--format").is_some_and(|format| format == "json");
    let report_file = requested_value(args, "--report-file");
    let code = error.exit_code();
    if (wants_json || report_file.is_some()) && code != 0 {
        let mut outcome = Outcome::error(
            "arguments",
            &anyhow::anyhow!("{}", argument_message(&error)),
        );
        let _ = error.print();
        let fail_on = requested_fail_on(args);
        if let Some(path) = report_file {
            write_report_file(Path::new(path), &mut outcome, fail_on);
        }
        if wants_json {
            let _ = check::write(&outcome, Format::Json, fail_on, &Ui::new());
        } else {
            // Clap printed its own error.
            for error in &outcome.errors[1..] {
                Ui::new().error(&error.message);
            }
        }
        return ExitCode::from(2);
    }
    let _ = error.print();
    ExitCode::from(u8::try_from(code).unwrap_or(2))
}

/// Clap's error with the argument it is about, such as "unexpected argument found: `--frob`".
fn argument_message(error: &clap::Error) -> String {
    use clap::error::{ContextKind, ContextValue};
    let context = |kind| match error.get(kind) {
        Some(ContextValue::String(value)) => Some(value.clone()),
        Some(ContextValue::Strings(values)) if !values.is_empty() => Some(values.join("`, `")),
        _ => None,
    };
    let mut message = error.kind().to_string();
    if let Some(argument) = context(ContextKind::InvalidArg) {
        message.push_str(&format!(": `{argument}`"));
    }
    if let Some(value) = context(ContextKind::InvalidValue) {
        message.push_str(&format!(" with `{value}`"));
    }
    message
}

/// The `--fail-on` policy among arguments clap couldn't parse, if one is given and valid.
fn requested_fail_on(args: &[OsString]) -> Option<cli::FailOn> {
    requested_value(args, "--fail-on")
        .and_then(|value| clap::ValueEnum::from_str(value, false).ok())
}

/// The last value of `flag` among arguments clap couldn't parse, where clap would read one: as
/// `flag=value`, or as `flag value` if the value doesn't start with `-`, and before any `--`.
fn requested_value<'a>(args: &'a [OsString], flag: &str) -> Option<&'a str> {
    let end = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    let args = &args[..end];
    let mut requested = None;
    for (index, arg) in args.iter().enumerate() {
        if arg == flag {
            requested = args
                .get(index + 1)
                .and_then(|value| value.to_str())
                .filter(|value| !value.starts_with('-'));
        } else if let Some(value) = arg
            .to_str()
            .and_then(|arg| arg.strip_prefix(flag))
            .and_then(|rest| rest.strip_prefix('='))
        {
            requested = Some(value);
        }
    }
    requested
}

fn version_text() -> String {
    format!(
        "cargo-async-vet {}\nlint {} (bundle {})\ndylint {DYLINT_VERSION}\ntoolchain {}\nhost {HOST}\n",
        env!("CARGO_PKG_VERSION"),
        bundle::LINT_VERSION,
        bundle::short_hash(),
        bundle::CHANNEL,
    )
}

fn setup(args: &SetupArgs, ui: &Ui) -> ExitCode {
    let result = (|| -> Result<()> {
        let tools = Tools::new()?;
        tools.prepare(args.offline, true, ui)?;
        ui.status(
            "Ready",
            &format!(
                "async-vet {} with `{}` in `{}`",
                bundle::LINT_VERSION,
                tools.channel,
                tools.root.display()
            ),
        );
        Ok(())
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            ui.error(&format!("{error:#}"));
            ExitCode::from(2)
        }
    }
}

/// Reports the setup and the workspace. Changes nothing, and never builds or downloads.
fn doctor(args: &DoctorArgs, ui: &Ui) -> ExitCode {
    let mut ok = true;
    let line = |label: &str, value: &str| println!("{label:>16}: {value}");
    print!("{}", version_text());
    println!();

    if !HOST.contains("linux") {
        ok = false;
        line(
            "host",
            &format!("{HOST} is not supported; Linux only for now"),
        );
    } else if HOST != "x86_64-unknown-linux-gnu" {
        line(
            "host",
            &format!("{HOST} (untested; x86_64-unknown-linux-gnu is tested)"),
        );
    }

    let tools = match Tools::new() {
        Ok(tools) => tools,
        Err(error) => {
            ui.error(&format!("{error:#}"));
            return ExitCode::from(2);
        }
    };
    line("cache", &tools.root.display().to_string());
    let status = tools.status();
    let mark = |present: bool| if present { "ok" } else { "missing" };
    line("rustup", mark(status.rustup));
    let toolchain = if !status.toolchain {
        "missing".to_string()
    } else if status.missing_components.is_empty() {
        "ok".to_string()
    } else {
        format!("missing {}", status.missing_components.join(", "))
    };
    line("toolchain", &format!("{} {toolchain}", tools.channel));
    line(
        "lint library",
        &format!("{} {}", mark(status.lint), tools.lib_path().display()),
    );
    let driver = if status.driver_current {
        "ok"
    } else if status.driver {
        "out of date"
    } else {
        "missing"
    };
    line(
        "dylint driver",
        &format!("{driver} {}", tools.driver_path().display()),
    );
    if !status.ready() {
        ok = false;
        println!();
        println!("Missing; `cargo async-vet setup` installs all of these:");
        for item in status.missing(&tools) {
            println!("  - {item}");
        }
    }
    for var in [
        "RUSTC_WORKSPACE_WRAPPER",
        "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
    ] {
        if std::env::var_os(var).is_some() {
            println!();
            println!(
                "note: `{var}` is set. Dylint replaces it with its driver during a check, so \
                 that wrapper does not run."
            );
        }
    }

    println!();
    let installed = status.toolchain;
    let cargo = CargoTool {
        toolchain: installed.then_some(tools.channel),
    };
    match Workspace::load(args.manifest_path.as_deref(), &cargo, true) {
        Ok(workspace) => {
            line("workspace", &workspace.root.display().to_string());
            line("manifest", &workspace.manifest.display().to_string());
            let nightly = installed.then(|| nightly_version(tools.channel)).flatten();
            let configs = match workspace.configs(None) {
                Ok(configs) => configs,
                Err(error) => {
                    ok = false;
                    line("config", &format!("{error:#}"));
                    Default::default()
                }
            };
            for (id, package) in &workspace.members {
                let config = match configs.get(id).cloned().flatten() {
                    Some(config) if config.summaries => format!(
                        "{} (sets `summaries`, which `cargo async-vet` rejects)",
                        workspace.relative(&config.path)
                    ),
                    Some(config) => workspace.relative(&config.path),
                    None => "built-in defaults".to_string(),
                };
                line(&package.name, &format!("config: {config}"));
                if let (Some(required), Some(nightly)) = (&package.rust_version, &nightly)
                    && version_newer(required, nightly)
                {
                    ok = false;
                    println!(
                        "{:>16}  requires Rust {required}, newer than the pinned nightly \
                         ({nightly}); it can't be checked until async-vet moves to a newer \
                         toolchain",
                        ""
                    );
                }
            }
        }
        // Running outside a project is fine; a project that Cargo can't read is not.
        Err(_) if args.manifest_path.is_none() && !in_project() => line(
            "workspace",
            "none: no `Cargo.toml` here or above; pass `--manifest-path` to check one",
        ),
        Err(error) => {
            ok = false;
            line("workspace", &format!("{error:#}"));
        }
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

/// Whether the working directory or one above it has a `Cargo.toml`, as `cargo` would look.
fn in_project() -> bool {
    std::env::current_dir()
        .is_ok_and(|dir| dir.ancestors().any(|dir| dir.join("Cargo.toml").is_file()))
}

/// `1.100.0` for the pinned nightly.
fn nightly_version(channel: &str) -> Option<String> {
    let output = std::process::Command::new("rustc")
        .env("RUSTUP_TOOLCHAIN", channel)
        .env("RUSTUP_AUTO_INSTALL", "0")
        .arg("--version")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let version = text.split_whitespace().nth(1)?;
    Some(version.split('-').next()?.to_string())
}

/// Whether `required` (`1.85` or `1.85.1`) is newer than `available` (`1.100.0`).
fn version_newer(required: &str, available: &str) -> bool {
    let parse = |version: &str| {
        version
            .split('.')
            .map(|part| part.parse::<u64>().unwrap_or(0))
            .chain(std::iter::repeat(0))
            .take(3)
            .collect::<Vec<_>>()
    };
    parse(required) > parse(available)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argument_errors_keep_what_was_given() {
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        let given = args(&[
            "cargo-async-vet",
            "--format",
            "json",
            "--fail-on",
            "any",
            "--frob",
        ]);
        assert_eq!(requested_fail_on(&given), Some(cli::FailOn::Any));
        assert_eq!(
            requested_fail_on(&args(&["cargo-async-vet", "--fail-on=never"])),
            Some(cli::FailOn::Never)
        );
        assert_eq!(
            requested_fail_on(&args(&["cargo-async-vet", "--fail-on", "all"])),
            None
        );
        assert_eq!(requested_fail_on(&args(&["cargo-async-vet"])), None);
        let report_file =
            |list: &[&str]| requested_value(&args(list), "--report-file").map(str::to_string);
        assert_eq!(
            report_file(&["cargo-async-vet", "--report-file", "--frob"]),
            None
        );
        assert_eq!(
            report_file(&["cargo-async-vet", "--", "--report-file", "r.json"]),
            None
        );
        assert_eq!(
            report_file(&["cargo-async-vet", "--report-file-x=r.json"]),
            None
        );
        assert_eq!(
            report_file(&["cargo-async-vet", "--report-file=-r.json"]).as_deref(),
            Some("-r.json")
        );

        let error = Cli::try_parse_from(&given).unwrap_err();
        assert_eq!(
            argument_message(&error),
            "unexpected argument found: `--frob`"
        );
        let error =
            Cli::try_parse_from(args(&["cargo-async-vet", "--fail-on", "all"])).unwrap_err();
        let message = argument_message(&error);
        assert!(
            message.contains("--fail-on") && message.contains("`all`"),
            "{message}"
        );
    }

    #[test]
    fn rust_versions_compare_numerically() {
        assert!(!version_newer("1.85", "1.100.0"));
        assert!(version_newer("1.101", "1.100.0"));
        assert!(!version_newer("1.100", "1.100.0"));
        assert!(version_newer("1.100.1", "1.100.0"));
    }

    #[test]
    fn the_dylint_pin_matches_cargo_toml() {
        let manifest: toml::Table =
            toml::from_str(include_str!("../Cargo.toml")).expect("parse Cargo.toml");
        assert_eq!(
            manifest["dependencies"]["dylint"].as_str(),
            Some(format!("={DYLINT_VERSION}").as_str())
        );
    }

    #[test]
    fn the_bundle_manifest_matches_the_lint_manifest() {
        // Only in a checkout: the packaged crate has no root manifest next to it.
        let Ok(root) =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.toml"))
        else {
            return;
        };
        let root: toml::Table = toml::from_str(&root).expect("parse the lint manifest");
        let bundle: toml::Table = toml::from_str(include_str!("../lint-bundle/Cargo.toml.bundle"))
            .expect("parse the bundle manifest");
        assert_eq!(root["dependencies"], bundle["dependencies"]);
        assert_eq!(root["package"]["version"], bundle["package"]["version"]);
        assert_eq!(root["package"]["edition"], bundle["package"]["edition"]);
        assert_eq!(root["lib"], bundle["lib"]);
        assert_eq!(
            bundle::LINT_VERSION,
            root["package"]["version"].as_str().unwrap()
        );
    }
}
