//! The pinned nightly, the lint library built from the bundle, and Dylint's driver, kept in a
//! cache of their own so nothing changes the user's default toolchain or other Dylint setups.

use crate::{
    backend::{self, Operation, Request},
    bundle, protocol,
    ui::Ui,
};
use anyhow::{Context, Result, bail};
use std::{
    env,
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub const HOST: &str = env!("ASYNC_VET_HOST");

/// Components the lint and the driver are built with.
const COMPONENTS: [&str; 2] = ["rustc-dev", "llvm-tools-preview"];

pub struct Tools {
    /// `$ASYNC_VET_HOME/<frontend version>`.
    pub root: PathBuf,
    /// `nightly-2026-08-20`.
    pub channel: &'static str,
    /// `nightly-2026-08-20-x86_64-unknown-linux-gnu`, as Dylint names it.
    pub toolchain: String,
    /// Dylint's `DYLINT_DRIVER_PATH`.
    pub drivers: PathBuf,
}

/// What is installed. Reading it never changes anything.
#[derive(Debug)]
pub struct Status {
    pub rustup: bool,
    pub toolchain: bool,
    pub missing_components: Vec<&'static str>,
    pub lint: bool,
    /// Whether the driver file exists.
    pub driver: bool,
    /// Whether it runs and is recent enough that Dylint won't rebuild it.
    pub driver_current: bool,
}

impl Status {
    pub fn ready(&self) -> bool {
        self.rustup
            && self.toolchain
            && self.missing_components.is_empty()
            && self.lint
            && self.driver_current
    }

    /// Each missing item and how to install it.
    pub fn missing(&self, tools: &Tools) -> Vec<String> {
        let mut missing = Vec::new();
        if !self.rustup {
            missing.push(
                "rustup, which installs the pinned toolchain: see https://rustup.rs".to_string(),
            );
            return missing;
        }
        if !self.toolchain || !self.missing_components.is_empty() {
            missing.push(format!(
                "toolchain `{}` with `{}`: `{}`",
                tools.channel,
                COMPONENTS.join("`, `"),
                tools.install_command().join(" ")
            ));
        }
        if !self.lint {
            missing.push(
                "the async-vet lint library, built from the bundled source: `cargo async-vet setup`"
                    .to_string(),
            );
        }
        if !self.driver {
            missing.push("the Dylint driver: `cargo async-vet setup`".to_string());
        } else if !self.driver_current {
            missing.push("an up-to-date Dylint driver: `cargo async-vet setup`".to_string());
        }
        missing
    }
}

impl Tools {
    pub fn new() -> Result<Self> {
        let home = match env::var_os("ASYNC_VET_HOME") {
            Some(home) => PathBuf::from(home),
            None => match env::var_os("XDG_CACHE_HOME") {
                Some(cache) => PathBuf::from(cache).join("async-vet"),
                None => env::home_dir()
                    .context("can't find the home directory; set ASYNC_VET_HOME")?
                    .join(".cache/async-vet"),
            },
        };
        let home = std::path::absolute(&home)?;
        let root = home.join(env!("CARGO_PKG_VERSION"));
        Ok(Self {
            drivers: root.join("drivers"),
            root,
            channel: bundle::CHANNEL,
            toolchain: format!("{}-{HOST}", bundle::CHANNEL),
        })
    }

    fn lint_dir(&self) -> PathBuf {
        self.root.join("lint").join(bundle::short_hash())
    }

    /// The library Dylint loads. Its name tells Dylint the toolchain.
    pub fn lib_path(&self) -> PathBuf {
        self.root
            .join("lib")
            .join(bundle::short_hash())
            .join(format!("libasync_vet_lints@{}.so", self.toolchain))
    }

    pub fn driver_path(&self) -> PathBuf {
        self.drivers.join(&self.toolchain).join("dylint-driver")
    }

    /// Whether the driver exists and Dylint would accept it, so a check won't rebuild it.
    pub fn driver_current(&self) -> bool {
        driver_is_current(&self.driver_path(), self.channel)
    }

    /// Holds the driver in place for a check. Dylint rebuilds a driver it finds missing or
    /// outdated, with the check's Cargo settings, so only the probe may replace it, under the
    /// exclusive lock. Returns the lock, held until dropped.
    pub fn use_driver(&self) -> Result<File> {
        let lock = self.lock("driver", true)?;
        if !self.driver_current() {
            bail!(
                "the Dylint driver at `{}` is missing or outdated; run `cargo async-vet setup`",
                self.driver_path().display()
            );
        }
        Ok(lock)
    }

    pub fn install_command(&self) -> Vec<String> {
        let mut command = vec![
            "rustup".to_string(),
            "toolchain".to_string(),
            "install".to_string(),
            self.channel.to_string(),
            "--profile".to_string(),
            "minimal".to_string(),
        ];
        for component in COMPONENTS {
            command.extend(["--component".to_string(), component.to_string()]);
        }
        command.push("--no-self-update".to_string());
        command
    }

    pub fn status(&self) -> Status {
        let rustup = rustup()
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        let toolchain = rustup
            && rustup_lines(&["toolchain", "list"])
                .iter()
                .any(|line| line.split_whitespace().next() == Some(self.toolchain.as_str()));
        let missing_components = if toolchain {
            let installed = rustup_lines(&[
                "component",
                "list",
                "--installed",
                "--toolchain",
                self.channel,
            ]);
            COMPONENTS
                .into_iter()
                .filter(|component| {
                    let name = component.trim_end_matches("-preview");
                    !installed.iter().any(|line| line.starts_with(name))
                })
                .collect()
        } else {
            COMPONENTS.to_vec()
        };
        Status {
            rustup,
            toolchain,
            missing_components,
            lint: self.lib_path().is_file(),
            driver: self.driver_path().is_file(),
            driver_current: toolchain && self.driver_current(),
        }
    }

    /// Installs or builds whatever is missing, then runs the setup probe, all under one lock.
    /// With `offline`, nothing is downloaded: a missing item is an error. `verify` runs the probe
    /// even when everything is present.
    pub fn prepare(&self, offline: bool, verify: bool, ui: &Ui) -> Result<()> {
        let status = self.status();
        if !verify && status.ready() {
            return Ok(());
        }
        if !status.rustup {
            bail!("rustup is required to install the pinned toolchain: see https://rustup.rs");
        }
        let toolchain_ready = status.toolchain && status.missing_components.is_empty();
        // Offline, the lint can still be built from Cargo's local cache, but the toolchain can't
        // be installed, and the driver is built from crates.io: fail before Dylint tries.
        if offline && (!toolchain_ready || !status.driver_current) {
            let missing = status
                .missing(self)
                .into_iter()
                .filter(|item| !item.starts_with("the async-vet lint"))
                .collect::<Vec<_>>();
            bail!(
                "setup is incomplete and `--offline` forbids downloading. Missing:\n  - {}",
                missing.join("\n  - ")
            );
        }

        fs::create_dir_all(&self.root)
            .with_context(|| format!("create `{}`", self.root.display()))?;
        let _lock = self.lock("setup", false)?;
        // Another process may have finished while this one waited for the lock.
        let status = self.status();
        if !verify && status.ready() {
            return Ok(());
        }

        if !status.toolchain || !status.missing_components.is_empty() {
            ui.status(
                "Installing",
                &format!(
                    "toolchain `{}` (about 1.5 GB with `rustc-dev`); your default toolchain is not changed",
                    self.channel
                ),
            );
            let command = self.install_command();
            run(
                Command::new(&command[0]).args(&command[1..]),
                "install the pinned toolchain",
            )?;
        }
        if !status.lint {
            self.build_lint(offline, ui)?;
        }
        self.probe(offline, ui)
    }

    /// Builds the driver if needed and checks that the library registers the async-vet lints.
    /// This shows the setup works, not that any crate was checked. A check runs with the
    /// consumer's compiler settings, which a driver build must not see, so it starts only with a
    /// driver Dylint accepts and holds it with `use_driver`. Dylint 6.4.0 would still rebuild it
    /// if its `-V` failed during the check or the file were deleted; it has no option to fail
    /// instead.
    fn probe(&self, offline: bool, ui: &Ui) -> Result<()> {
        ui.status("Preparing", "the Dylint driver (built once per toolchain)");
        fs::create_dir_all(&self.drivers)
            .with_context(|| format!("create `{}`", self.drivers.display()))?;
        let request = Request {
            operation: Operation::List,
            lib_path: self.lib_path().to_string_lossy().into_owned(),
            manifest_path: None,
            cargo_args: Vec::new(),
        };
        let request_file = self.root.join(format!("probe-{}.json", std::process::id()));
        fs::write(&request_file, serde_json::to_vec(&request)?)?;
        // Dylint resolves the driver's dependencies without a lockfile of its own. An inherited
        // `resolver.lockfile-path` would make that write another project's `Cargo.lock`.
        let lock_dir = self.root.join("driver-lock");
        let _ = fs::remove_dir_all(&lock_dir);
        fs::create_dir_all(&lock_dir)
            .with_context(|| format!("create `{}`", lock_dir.display()))?;
        // Waits for running checks, which hold the driver shared.
        let driver_lock = self.lock("driver", false)?;
        let output = backend::probe_command(self, &request_file, offline)?
            .current_dir(&self.root)
            .env("CARGO_RESOLVER_LOCKFILE_PATH", lock_dir.join("Cargo.lock"))
            .stderr(Stdio::inherit())
            .output();
        drop(driver_lock);
        let _ = fs::remove_file(&request_file);
        let _ = fs::remove_dir_all(&lock_dir);
        let output = output.context("start Dylint")?;
        let listed = String::from_utf8_lossy(&output.stdout);
        let missing = protocol::LINT_NAMES
            .iter()
            .filter(|lint| !listed.contains(*lint))
            .collect::<Vec<_>>();
        if !output.status.success() || !missing.is_empty() || !self.driver_current() {
            bail!(
                "the setup check failed: Dylint did not list {missing:?} from `{}`; see the \
                 messages above",
                self.lib_path().display(),
            );
        }
        Ok(())
    }

    /// Extracts the bundled source and builds the lint with its own lockfile.
    pub fn build_lint(&self, offline: bool, ui: &Ui) -> Result<()> {
        ui.status(
            "Building",
            &format!(
                "async-vet lint {} (bundle {}) with `{}`",
                bundle::LINT_VERSION,
                bundle::short_hash(),
                self.channel
            ),
        );
        let lint_dir = self.lint_dir();
        let src = lint_dir.join("src");
        let staging = lint_dir.join(format!("src.tmp-{}", std::process::id()));
        if staging.exists() {
            fs::remove_dir_all(&staging)?;
        }
        for (name, bytes) in bundle::FILES {
            let path = staging.join(name);
            fs::create_dir_all(path.parent().expect("bundle paths have a parent"))?;
            fs::write(&path, bytes).with_context(|| format!("write `{}`", path.display()))?;
        }
        if src.exists() {
            fs::remove_dir_all(&src)?;
        }
        fs::rename(&staging, &src)?;

        let manifest = src.join("Cargo.toml");
        let lockfile = src.join("Cargo.lock");
        let target_dir = lint_dir.join("target");
        let cargo = |subcommand: &str| {
            let mut command = Command::new("cargo");
            command
                // Cargo reads `.cargo/config.toml` from the working directory upward, so a cache
                // inside a project, as in a CI cache, would pick up its `[patch]` and `[build]`
                // settings.
                .current_dir(env::temp_dir())
                .arg(subcommand)
                .arg("--manifest-path")
                .arg(&manifest)
                .env("RUSTUP_TOOLCHAIN", self.channel)
                .env("RUSTUP_AUTO_INSTALL", "0")
                // Overrides an inherited `resolver.lockfile-path`, which would make the
                // resolution below write another project's `Cargo.lock`.
                .env("CARGO_RESOLVER_LOCKFILE_PATH", &lockfile);
            for var in [
                "CARGO",
                "RUSTC",
                "RUSTC_WRAPPER",
                "RUSTC_WORKSPACE_WRAPPER",
                "RUSTFLAGS",
                "CARGO_ENCODED_RUSTFLAGS",
                "CARGO_BUILD_RUSTFLAGS",
                "CARGO_BUILD_TARGET",
                "CARGO_TARGET_DIR",
                "CARGO_BUILD_TARGET_DIR",
            ] {
                command.env_remove(var);
            }
            if offline {
                command.arg("--offline");
            }
            command
        };

        // `$CARGO_HOME/config.toml` still applies, for registry mirrors. A `[patch]` in it, as when
        // a CI job's `CARGO_HOME` is the project's `.cargo`, goes into the lockfile even when
        // unused, which `--locked` rejects. So resolve first, then require the bundled versions.
        // `fetch` for the host only, as the build needs: offline, other platforms' crates may be
        // missing from Cargo's cache.
        let status = cargo("fetch")
            .args(["--target", HOST])
            .stdout(Stdio::null())
            .status()
            .context("start `cargo fetch`")?;
        if !status.success() {
            bail!("failed to resolve the async-vet lint's dependencies: {status}");
        }
        same_packages_as_bundle(&lockfile)?;

        run(
            cargo("build")
                .args(["--release", "--locked", "--target", HOST, "--target-dir"])
                .arg(&target_dir)
                // `dylint-link` would only rename the output, which is done below.
                .env(format!("CARGO_TARGET_{}_LINKER", env_triple(HOST)), "cc"),
            "build the async-vet lint",
        )?;

        let built = target_dir
            .join(HOST)
            .join("release")
            .join("libasync_vet_lints.so");
        let lib = self.lib_path();
        let lib_dir = lib.parent().expect("library path has a parent");
        fs::create_dir_all(lib_dir)?;
        let staging = lib_dir.join(format!(".tmp-{}", std::process::id()));
        fs::copy(&built, &staging).with_context(|| format!("copy `{}`", built.display()))?;
        fs::rename(&staging, &lib)?;
        // The build is never reused: a new bundle builds in a new directory. Removing it keeps the
        // cache small, as CI caches need.
        let _ = fs::remove_dir_all(&lint_dir);
        Ok(())
    }

    /// A lock on `name` in the cache, held until the file is dropped.
    pub fn lock(&self, name: &str, shared: bool) -> Result<File> {
        let dir = self.root.join("locks");
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{name}.lock"));
        let file = File::create(&path).with_context(|| format!("create `{}`", path.display()))?;
        if shared {
            file.lock_shared()
        } else {
            file.lock()
        }
        .with_context(|| format!("lock `{}`", path.display()))?;
        Ok(file)
    }
}

/// Whether Dylint would use `driver` as it is, decided as Dylint does: it rebuilds one whose `-V`
/// fails, or whose last word isn't SemVer or is older than its own version.
fn driver_is_current(driver: &Path, channel: &str) -> bool {
    let Ok(output) = Command::new(driver)
        .arg("-V")
        .env("RUSTUP_TOOLCHAIN", channel)
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    let ours = semver::Version::parse(crate::DYLINT_VERSION).expect("our Dylint version");
    output.status.success()
        && std::str::from_utf8(&output.stdout)
            .ok()
            .and_then(|text| text.trim_end().rsplit_once(' '))
            .and_then(|(_, theirs)| semver::Version::parse(theirs).ok())
            .is_some_and(|theirs| theirs >= ours)
}

/// `x86_64-unknown-linux-gnu` as in `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER`.
fn env_triple(triple: &str) -> String {
    triple.to_uppercase().replace(['-', '.'], "_")
}

/// `rustup` for a query. Without `RUSTUP_AUTO_INSTALL=0`, rustup installs a missing toolchain
/// that the working directory's `rust-toolchain.toml` names, even for `rustup --version`.
fn rustup() -> Command {
    let mut command = Command::new("rustup");
    command
        .env_remove("RUSTUP_TOOLCHAIN")
        .env("RUSTUP_AUTO_INSTALL", "0");
    command
}

fn rustup_lines(args: &[&str]) -> Vec<String> {
    rustup()
        .args(args)
        .stderr(Stdio::null())
        .output()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Fails unless `lockfile` locks the packages of the bundled lockfile, unchanged.
fn same_packages_as_bundle(lockfile: &Path) -> Result<()> {
    let packages = |text: &str| -> Result<Vec<toml::Value>> {
        let table: toml::Table = toml::from_str(text)?;
        Ok(table
            .get("package")
            .and_then(toml::Value::as_array)
            .cloned()
            .unwrap_or_default())
    };
    let (_, bundled) = bundle::FILES
        .iter()
        .find(|(name, _)| *name == "Cargo.lock")
        .expect("the bundle has a lockfile");
    let bundled = packages(std::str::from_utf8(bundled)?)?;
    let resolved = packages(
        &fs::read_to_string(lockfile).with_context(|| format!("read `{}`", lockfile.display()))?,
    )
    .with_context(|| format!("parse `{}`", lockfile.display()))?;
    if resolved == bundled {
        return Ok(());
    }
    let describe = |list: &[toml::Value]| {
        list.iter()
            .map(|package| {
                let field = |key: &str| package.get(key).and_then(toml::Value::as_str);
                format!(
                    "{} {} from {}",
                    field("name").unwrap_or("?"),
                    field("version").unwrap_or("?"),
                    field("source").unwrap_or("a local path")
                )
            })
            .collect::<std::collections::BTreeSet<_>>()
    };
    let changed = describe(&resolved)
        .difference(&describe(&bundled))
        .cloned()
        .collect::<Vec<_>>();
    bail!(
        "Cargo's configuration changes the async-vet lint's dependencies, such as with a `[patch]` \
         in `$CARGO_HOME/config.toml`: {}. The lint builds only with the versions it was tested \
         with",
        if changed.is_empty() {
            "the locked packages differ".to_string()
        } else {
            changed.join(", ")
        }
    )
}

/// Runs `command` with its output on our stderr, so `--format json` keeps stdout clean.
fn run(command: &mut Command, what: &str) -> Result<()> {
    let status = command
        .stdout(Stdio::from(std::io::stderr()))
        .status()
        .with_context(|| format!("start `{:?}`", command.get_program()))?;
    if !status.success() {
        bail!("failed to {what}: {status}");
    }
    Ok(())
}

pub fn same_path(lhs: &Path, rhs: &Path) -> bool {
    match (lhs.canonicalize(), rhs.canonicalize()) {
        (Ok(lhs), Ok(rhs)) => lhs == rhs,
        _ => lhs == rhs,
    }
}
