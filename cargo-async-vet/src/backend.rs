//! Runs Dylint in a child process of this binary (`cargo-async-vet __dylint <request>`), so the
//! environment Dylint and Cargo see is set on the child only.

use crate::tools::Tools;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    path::Path,
    process::{Command, ExitCode, Stdio},
};

/// The internal subcommand the parent starts.
pub const CHILD_COMMAND: &str = "__dylint";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operation {
    Check,
    /// Builds the driver if needed and lists the library's lints.
    List,
}

/// Everything the child passes to `dylint::run`. `opts::Dylint` has no serde support.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub operation: Operation,
    pub lib_path: String,
    pub manifest_path: Option<String>,
    /// Arguments for `cargo check`, after Dylint's own, including the package selection: Dylint
    /// would pass a package spec as a separate argument, which Cargo can read as a flag.
    pub cargo_args: Vec<String>,
}

impl Request {
    fn to_opts(&self) -> dylint::opts::Dylint {
        let lib_sel = dylint::opts::LibrarySelection {
            lib_paths: vec![self.lib_path.clone()],
            // The consumer's `[workspace.metadata.dylint]` libraries are not loaded, and Dylint
            // doesn't resolve the workspace, which could rewrite `Cargo.lock`.
            no_metadata: true,
            fail_on_no_libraries: true,
            manifest_path: self.manifest_path.clone(),
            ..Default::default()
        };
        let operation = match self.operation {
            Operation::Check => dylint::opts::Operation::Check(dylint::opts::Check {
                lib_sel,
                // With `--no-deps`, Dylint wouldn't load the library for members that are only
                // dependencies, though it passes them the lint-level flags: under `-D warnings`,
                // `-W async_vet_std_lock` would then fail them as an unknown lint. In protocol
                // mode the lint registers its names everywhere and analyzes only Cargo's primary
                // packages, as `--no-deps` would.
                no_deps: false,
                args: self.cargo_args.clone(),
                ..Default::default()
            }),
            Operation::List => dylint::opts::Operation::List(dylint::opts::List { lib_sel }),
        };
        dylint::opts::Dylint {
            operation,
            ..Default::default()
        }
    }
}

/// The child's entry point: `args` is the path of the request file.
pub fn child_main(args: &[OsString]) -> ExitCode {
    let result = (|| -> Result<()> {
        let path = args.first().context("missing request file")?;
        let request: Request = serde_json::from_slice(
            &std::fs::read(path)
                .with_context(|| format!("read `{}`", Path::new(path).display()))?,
        )
        .context("read request")?;
        dylint::run(&request.to_opts())
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cargo-async-vet: dylint: {error:#}");
            ExitCode::from(101)
        }
    }
}

/// A child that runs the setup probe, which builds the driver if needed. Unlike a check, it must
/// not see the consumer's compiler settings: Dylint looks for the built driver under
/// `target/debug` and passes the driver's library path in `RUSTFLAGS`.
pub fn probe_command(tools: &Tools, request_file: &Path, offline: bool) -> Result<Command> {
    let mut command = command(
        tools,
        request_file,
        &ChildEnv {
            rustflags: Vec::new(),
            offline,
        },
    )?;
    for var in [
        "CARGO_BUILD_TARGET",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_BUILD_RUSTFLAGS",
        "RUSTFLAGS",
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_TARGET_DIR",
        "RUSTC_WRAPPER",
        "CARGO_BUILD_RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
    ] {
        command.env_remove(var);
    }
    Ok(command)
}

/// The environment of a Dylint child, beyond what it inherits.
pub struct ChildEnv {
    pub rustflags: Vec<String>,
    pub offline: bool,
}

/// A child running `request`, with stdout piped to the caller. The request file must outlive the
/// child.
pub fn command(tools: &Tools, request_file: &Path, env: &ChildEnv) -> Result<Command> {
    let exe = std::env::current_exe().context("find this executable")?;
    let mut command = Command::new(exe);
    command
        .arg(CHILD_COMMAND)
        .arg(request_file)
        .stdout(Stdio::piped())
        .env("DYLINT_DRIVER_PATH", &tools.drivers)
        // Dylint's own `cargo metadata` runs before it pins the toolchain for `cargo check`.
        .env("RUSTUP_TOOLCHAIN", tools.channel)
        .env("DYLINT_RUSTFLAGS", env.rustflags.join(" "))
        // Only `setup` and a check's preparation install toolchains.
        .env("RUSTUP_AUTO_INSTALL", "0")
        // Set by an outer `cargo +stable async-vet`; it would make Dylint run that Cargo.
        .env_remove("CARGO")
        // Cargo sets it for the units of the packages it was asked to check and leaves it alone
        // for others, so an inherited value would make the lint analyze every member.
        .env_remove("CARGO_PRIMARY_PACKAGE")
        .env_remove("DYLINT_LIBS")
        .env_remove("DYLINT_LIBRARY_PATH");
    if env.offline {
        command.env("CARGO_NET_OFFLINE", "true");
    }
    Ok(command)
}
