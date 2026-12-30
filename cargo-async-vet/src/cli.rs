//! Command-line arguments and their validation.

use crate::protocol::LINT_NAMES;
use anyhow::{Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

const AFTER_HELP: &str = "\
`cargo async-vet` with no subcommand runs `check`.

Other Cargo or rustc arguments are not accepted, because they could change what is analyzed or how
results are read. Run the lint through `cargo dylint` for those; see the README.

To fail on findings, use `--fail-on any` rather than denying the lints: a denied finding stops its
unit, so the units that depend on it aren't checked and the result is an error.

Exit status: 0 when the check completed and the policy passed, 1 when findings violate
`--fail-on any`, 2 for errors and incomplete checks.";

#[derive(Debug, Parser)]
#[command(
    name = "cargo-async-vet",
    bin_name = "cargo async-vet",
    about = "Find blocking calls, `std::sync` locks and runtime panics reachable from async code",
    after_help = AFTER_HELP,
    args_conflicts_with_subcommands = true,
    disable_version_flag = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    #[command(flatten)]
    pub check: CheckArgs,

    /// Print the versions of the frontend, the lint, Dylint and the nightly toolchain.
    #[arg(short = 'V', long, global = true)]
    pub version: bool,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Check the selected packages. This is the default.
    Check(Box<CheckArgs>),
    /// Report the setup and the workspace without changing anything.
    Doctor(DoctorArgs),
    /// Install the toolchain and build the lint and the Dylint driver ahead of a check.
    Setup(SetupArgs),
}

#[derive(Debug, Clone, Default, Args)]
pub struct CheckArgs {
    #[command(flatten)]
    pub selection: Selection,

    /// Output format. `json` writes one object to stdout and everything else to stderr.
    #[arg(long, value_enum, default_value_t, help_heading = "Report")]
    pub format: Format,

    /// Which findings fail the check.
    #[arg(long, value_enum, default_value_t, help_heading = "Report")]
    pub fail_on: FailOn,

    /// Also write the JSON report to this file, whatever the format.
    #[arg(long, value_name = "PATH", help_heading = "Report")]
    pub report_file: Option<PathBuf>,

    /// Set an async-vet lint to warn.
    #[arg(
        short = 'W',
        long = "warn",
        value_name = "LINT",
        help_heading = "Lint levels"
    )]
    pub warn: Vec<String>,

    /// Set an async-vet lint to allow.
    #[arg(
        short = 'A',
        long = "allow",
        value_name = "LINT",
        help_heading = "Lint levels"
    )]
    pub allow: Vec<String>,

    /// Undo a command-line `-D warnings` (from `RUSTFLAGS` or Cargo's `[lints]`) for this check
    /// only, so findings stay warnings. Explicit denies and source attributes still apply.
    #[arg(long, help_heading = "Lint levels")]
    pub relax_warnings_policy: bool,

    #[command(flatten)]
    pub network: Network,
}

#[derive(Debug, Clone, Default, Args)]
pub struct Selection {
    /// Check every workspace member.
    #[arg(long, help_heading = "Package selection", conflicts_with = "packages")]
    pub workspace: bool,

    /// Check only these workspace members.
    #[arg(
        short = 'p',
        long = "package",
        value_name = "SPEC",
        help_heading = "Package selection"
    )]
    pub packages: Vec<String>,

    /// Leave these members out of `--workspace`.
    #[arg(
        long,
        value_name = "SPEC",
        requires = "workspace",
        help_heading = "Package selection"
    )]
    pub exclude: Vec<String>,

    /// Path to `Cargo.toml`.
    #[arg(long, value_name = "PATH", help_heading = "Package selection")]
    pub manifest_path: Option<PathBuf>,

    /// Check the library.
    #[arg(long, help_heading = "Target selection")]
    pub lib: bool,

    /// Check all binaries.
    #[arg(long, help_heading = "Target selection")]
    pub bins: bool,

    /// Check this binary.
    #[arg(long = "bin", value_name = "NAME", help_heading = "Target selection")]
    pub bin: Vec<String>,

    /// Check all examples.
    #[arg(long, help_heading = "Target selection")]
    pub examples: bool,

    /// Check this example.
    #[arg(
        long = "example",
        value_name = "NAME",
        help_heading = "Target selection"
    )]
    pub example: Vec<String>,

    /// Check all tests.
    #[arg(long, help_heading = "Target selection")]
    pub tests: bool,

    /// Check this test.
    #[arg(long = "test", value_name = "NAME", help_heading = "Target selection")]
    pub test: Vec<String>,

    /// Check all benchmarks.
    #[arg(long, help_heading = "Target selection")]
    pub benches: bool,

    /// Check this benchmark.
    #[arg(long = "bench", value_name = "NAME", help_heading = "Target selection")]
    pub bench: Vec<String>,

    /// Check all targets.
    #[arg(long, help_heading = "Target selection")]
    pub all_targets: bool,

    /// Features to enable, separated by spaces or commas.
    #[arg(
        short = 'F',
        long,
        value_name = "FEATURES",
        help_heading = "Feature selection"
    )]
    pub features: Vec<String>,

    /// Enable all features.
    #[arg(long, help_heading = "Feature selection")]
    pub all_features: bool,

    /// Don't enable the default features.
    #[arg(long, help_heading = "Feature selection")]
    pub no_default_features: bool,
}

#[derive(Debug, Clone, Default, Args)]
pub struct Network {
    /// Require `Cargo.lock` to be up to date.
    #[arg(long, help_heading = "Manifest and network")]
    pub locked: bool,

    /// Require `Cargo.lock` to be up to date and don't access the network.
    #[arg(long, help_heading = "Manifest and network")]
    pub frozen: bool,

    /// Don't access the network. The toolchain and the Dylint driver aren't installed; the lint
    /// library can still be built from Cargo's local cache. Anything else missing is an error.
    #[arg(long, help_heading = "Manifest and network")]
    pub offline: bool,
}

impl Network {
    /// Whether provisioning and Cargo must stay off the network.
    pub fn no_network(&self) -> bool {
        self.offline || self.frozen
    }

    pub fn cargo_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if self.locked {
            args.push("--locked".to_string());
        }
        if self.frozen {
            args.push("--frozen".to_string());
        }
        if self.offline {
            args.push("--offline".to_string());
        }
        args
    }
}

#[derive(Debug, Clone, Default, Args)]
pub struct DoctorArgs {
    /// Path to `Cargo.toml`.
    #[arg(long, value_name = "PATH")]
    pub manifest_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Default, Args)]
pub struct SetupArgs {
    /// Don't access the network: verify the installation and build only from local caches.
    #[arg(long)]
    pub offline: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum Format {
    #[default]
    Human,
    Json,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailOn {
    /// Report findings; fail only on errors.
    #[default]
    Never,
    /// Fail on any finding.
    Any,
}

impl FailOn {
    pub fn as_str(self) -> &'static str {
        match self {
            FailOn::Never => "never",
            FailOn::Any => "any",
        }
    }
}

impl CheckArgs {
    /// Checks what clap can't, before anything runs.
    pub fn validate(&self) -> Result<()> {
        let mut seen = Vec::new();
        for (flag, lints) in [("-W", &self.warn), ("-A", &self.allow)] {
            for lint in lints {
                if !LINT_NAMES.contains(&lint.as_str()) {
                    bail!(
                        "`{flag} {lint}` names no async-vet lint; expected one of: {}. Set other \
                         lints in the workspace's `[lints]` table",
                        LINT_NAMES.join(", ")
                    );
                }
                if seen.contains(lint) {
                    bail!("`{lint}` is given more than one level");
                }
                seen.push(lint.clone());
            }
        }
        Ok(())
    }

    /// Package, target and feature arguments for `cargo check`, as Cargo reads them: Cargo, not
    /// this program, decides what they select. A value is attached to its flag, so one that
    /// starts with `-` stays a value.
    pub fn cargo_selection_args(&self) -> Vec<String> {
        let s = &self.selection;
        let mut args = Vec::new();
        let flags = [
            (s.workspace, "--workspace"),
            (s.lib, "--lib"),
            (s.bins, "--bins"),
            (s.examples, "--examples"),
            (s.tests, "--tests"),
            (s.benches, "--benches"),
            (s.all_targets, "--all-targets"),
            (s.all_features, "--all-features"),
            (s.no_default_features, "--no-default-features"),
        ];
        for (set, flag) in flags {
            if set {
                args.push(flag.to_string());
            }
        }
        for (flag, values) in [
            ("--package", &s.packages),
            ("--exclude", &s.exclude),
            ("--bin", &s.bin),
            ("--example", &s.example),
            ("--test", &s.test),
            ("--bench", &s.bench),
            ("--features", &s.features),
        ] {
            for value in values {
                args.push(format!("{flag}={value}"));
            }
        }
        args
    }

    /// Lint-level flags for `DYLINT_RUSTFLAGS`, each a single whitespace-free argument.
    pub fn level_flags(&self) -> Vec<String> {
        let mut flags = Vec::new();
        for (flag, lints) in [("--warn", &self.warn), ("--allow", &self.allow)] {
            for lint in lints {
                flags.push(format!("{flag}={lint}"));
            }
        }
        if self.relax_warnings_policy {
            flags.push("--warn=warnings".to_string());
        }
        flags
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("cargo-async-vet").chain(args.iter().copied()))
    }

    #[test]
    fn check_is_the_default_command() {
        let cli = parse(&["--workspace", "--fail-on", "any"]).unwrap();
        assert!(cli.command.is_none());
        assert!(cli.check.selection.workspace);
        assert_eq!(cli.check.fail_on, FailOn::Any);
    }

    #[test]
    fn check_subcommand_takes_the_same_arguments() {
        let cli = parse(&["check", "-p", "server", "--all-targets", "--format", "json"]).unwrap();
        let Some(Command::Check(args)) = cli.command else {
            panic!("expected check");
        };
        assert_eq!(args.selection.packages, ["server"]);
        assert_eq!(args.format, Format::Json);
        assert_eq!(
            args.cargo_selection_args(),
            ["--all-targets", "--package=server"]
        );
    }

    #[test]
    fn other_cargo_arguments_are_rejected() {
        assert!(parse(&["--target-dir", "x"]).is_err());
        assert!(parse(&["--message-format", "json"]).is_err());
        assert!(parse(&["--", "-Zunstable-options"]).is_err());
        assert!(parse(&["--workspace", "-p", "x"]).is_err());
        assert!(parse(&["--exclude", "x"]).is_err());
    }

    #[test]
    fn lint_levels_name_async_vet_lints_once() {
        let cli = parse(&["-W", "async_vet_std_lock", "-A", "async_vet_may_block"]).unwrap();
        cli.check.validate().unwrap();
        assert_eq!(
            cli.check.level_flags(),
            ["--warn=async_vet_std_lock", "--allow=async_vet_may_block"]
        );

        let cli = parse(&["-W", "warnings"]).unwrap();
        assert!(cli.check.validate().is_err());
        // Denying would fail the unit and leave its dependents unchecked; `--fail-on any` fails.
        assert!(parse(&["-D", "async_vet_may_block"]).is_err());
        let cli = parse(&["-W", "async_vet_std_lock", "-A", "async_vet_std_lock"]).unwrap();
        assert!(cli.check.validate().is_err());
    }

    #[test]
    fn selection_arguments_keep_their_values() {
        let cli = parse(&[
            "--workspace",
            "--exclude",
            "xtask",
            "--features",
            "tls metrics",
            "--bin",
            "my server",
            "--locked",
        ])
        .unwrap();
        assert_eq!(
            cli.check.cargo_selection_args(),
            [
                "--workspace",
                "--exclude=xtask",
                "--bin=my server",
                "--features=tls metrics"
            ]
        );
        assert_eq!(cli.check.network.cargo_args(), ["--locked"]);

        // A value that looks like a flag stays a value, so Cargo can't read it as `--release`.
        let cli = parse(&["-p", "server", "--bin=--release", "--package=--frozen"]).unwrap();
        assert_eq!(
            cli.check.cargo_selection_args(),
            ["--package=server", "--package=--frozen", "--bin=--release"]
        );
    }

    #[test]
    fn relaxing_the_policy_appends_warn_warnings() {
        let cli = parse(&["--relax-warnings-policy"]).unwrap();
        assert_eq!(cli.check.level_flags(), ["--warn=warnings"]);
    }
}
