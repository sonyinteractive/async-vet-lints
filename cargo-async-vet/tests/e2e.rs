//! The binary on copies of `tests/fixtures/workspace`. Most tests run real checks, which need rustup
//! and install the pinned nightly on first use (about 1.5 GB), so they are ignored by default:
//! `cargo test -- --ignored`. `ASYNC_VET_HOME` chooses the cache they share.
//!
//! In the fixture, `server` depends on `helper`; `helper`, `macros` and every `server` target have
//! a finding, and `clean` has none.

use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/workspace");

/// A copy of the fixture, removed when dropped.
struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("create a temporary directory");
        copy_dir(Path::new(FIXTURE), dir.path());
        Self { dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cargo-async-vet"));
        command
            .arg("async-vet")
            .current_dir(self.path())
            // Set by the `cargo test` that runs this; a check never sees it from Cargo.
            .env_remove("CARGO_PRIMARY_PACKAGE")
            .env_remove("RUSTFLAGS");
        command
    }

    /// Runs a check with a JSON report and returns its exit code and report.
    fn check(&self, args: &[&str], env: &[(&str, &str)]) -> (i32, Value) {
        let output = self
            .command()
            .args(["--format", "json"])
            .args(args)
            .envs(env.iter().copied())
            .output()
            .expect("run cargo-async-vet");
        report(&output)
    }
}

fn report(output: &Output) -> (i32, Value) {
    let report = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "no JSON report ({error}); stderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output.status.code().expect("an exit code"), report)
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            if entry.file_name() != "target" {
                copy_dir(&entry.path(), &target);
            }
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// The packages with findings, sorted and deduplicated.
fn packages_with_findings(report: &Value) -> Vec<String> {
    let mut packages = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["package"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    packages.sort();
    packages.dedup();
    packages
}

fn error_messages(report: &Value) -> String {
    report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| format!("{}: {}", error["kind"], error["message"]))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn json_argument_errors_keep_the_policy_and_name_the_argument() {
    let fixture = Fixture::new();
    let output = fixture
        .command()
        .args(["--format", "json", "--fail-on", "any", "--frob"])
        .output()
        .unwrap();
    let (code, report) = report(&output);
    assert_eq!(code, 2);
    assert_eq!(report["fail_on"], "any");
    assert_eq!(report["errors"][0]["kind"], "arguments");
    assert!(
        report["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("`--frob`"),
        "{report}"
    );
}

#[test]
fn a_report_file_gets_the_report_when_the_arguments_are_wrong() {
    let fixture = Fixture::new();
    let file = fixture.path().join("report.json");
    let output = fixture
        .command()
        .args(["--fail-on", "any", "--frob", "--report-file"])
        .arg(&file)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let written: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(written["fail_on"], "any");
    assert_eq!(written["errors"][0]["kind"], "arguments");

    // A file that can't be written is an error too, in the report on stdout or stderr.
    let missing = fixture.path().join("missing/report.json");
    let output = fixture
        .command()
        .args(["--format", "json", "--frob", "--report-file"])
        .arg(&missing)
        .output()
        .unwrap();
    let (code, report) = report(&output);
    assert_eq!(code, 2);
    assert_eq!(report["errors"][1]["kind"], "report", "{report}");
    let output = fixture
        .command()
        .args(["--frob", "--report-file"])
        .arg(&missing)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("could not write the report to"), "{stderr}");
    let output = fixture
        .command()
        .args(["-W", "async_vet_nonexistent", "--report-file"])
        .arg(&missing)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("names no async-vet lint"), "{stderr}");
    assert!(stderr.contains("could not write the report to"), "{stderr}");
}

#[test]
fn doctor_fails_for_a_manifest_cargo_cannot_read() {
    let fixture = Fixture::new();
    fs::write(fixture.path().join("Cargo.toml"), "[workspace\n").unwrap();
    let output = fixture.command().arg("doctor").output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(2), "{stdout}");
    assert!(stdout.contains("`cargo metadata` failed"), "{stdout}");
}

#[test]
#[ignore = "needs the pinned nightly"]
fn target_filters_analyze_only_the_packages_cargo_checks() {
    let fixture = Fixture::new();
    // `helper` is compiled for `server`'s binaries, but no target of it is checked.
    let (code, report) = fixture.check(&["--workspace", "--bins"], &[]);
    assert_eq!(code, 0, "{}", error_messages(&report));
    assert_eq!(report["complete"], true);
    assert_eq!(packages_with_findings(&report), ["server"]);

    // Then the same member is checked itself, with the units Cargo built before.
    let (code, report) = fixture.check(&["--workspace"], &[]);
    assert_eq!(code, 0, "{}", error_messages(&report));
    assert_eq!(
        packages_with_findings(&report),
        ["helper", "macros", "server"]
    );

    // Run again unchanged, every unit comes from Cargo's cache, with the same findings.
    let (code, again) = fixture.check(&["--workspace"], &[]);
    assert_eq!(code, 0, "{}", error_messages(&again));
    assert_eq!(again["findings"], report["findings"]);
    assert_eq!(
        again["summary"]["units_from_cache"],
        again["summary"]["units"]
    );
}

#[test]
#[ignore = "needs the pinned nightly"]
fn cargo_decides_what_an_exclusion_matches() {
    // Cargo reads `hel*@0.1.0` as a name pattern that matches nothing, and checks `helper`.
    let fixture = Fixture::new();
    let args = [
        "--workspace",
        "--exclude=server",
        "--exclude=macros",
        "--exclude=hel*@0.1.0",
        "--fail-on=any",
    ];
    let (code, report) = fixture.check(&args, &[]);
    assert_eq!(code, 1, "{}", error_messages(&report));
    assert_eq!(packages_with_findings(&report), ["helper"]);

    // `helper@0.1.0` doesn't match a prerelease of it.
    let manifest = fixture.path().join("helper/Cargo.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        text.replace("version = \"0.1.0\"", "version = \"0.1.0-alpha.2\""),
    )
    .unwrap();
    let args = [
        "--workspace",
        "--exclude=server",
        "--exclude=macros",
        "--exclude=helper@0.1.0",
        "--fail-on=any",
    ];
    let (code, report) = fixture.check(&args, &[]);
    assert_eq!(code, 1, "{}", error_messages(&report));
    assert_eq!(packages_with_findings(&report), ["helper"]);
}

#[test]
#[ignore = "needs the pinned nightly"]
fn lint_levels_reach_dependencies_without_failing_them() {
    let fixture = Fixture::new();
    let strict = [("RUSTFLAGS", "-D warnings")];
    let args = ["-p", "server", "-W", "async_vet_std_lock"];
    let (code, report) =
        fixture.check(&[&args[..], &["--relax-warnings-policy"]].concat(), &strict);
    assert_eq!(code, 0, "{}", error_messages(&report));
    assert_eq!(packages_with_findings(&report), ["server"]);

    // Without relaxing, the findings are errors, but `helper` knows the lint's name.
    let (code, report) = fixture.check(&args, &strict);
    assert_eq!(code, 2);
    let errors = error_messages(&report);
    assert!(errors.contains("findings that are errors"), "{errors}");
    assert!(!errors.contains("unknown lint"), "{errors}");
}

#[test]
#[ignore = "needs the pinned nightly"]
fn a_value_that_looks_like_a_flag_stays_a_value() {
    let fixture = Fixture::new();
    let (code, report) = fixture.check(&["-p", "server", "--bin=--release"], &[]);
    assert_eq!(code, 2);
    let errors = error_messages(&report);
    assert!(
        errors.contains("no bin target named `--release`"),
        "{errors}"
    );
}

#[test]
#[ignore = "needs the pinned nightly"]
fn a_report_file_comes_with_the_human_report() {
    let fixture = Fixture::new();
    let file = fixture.path().join("report.json");
    let output = fixture
        .command()
        .args(["-p", "helper", "--fail-on", "any", "--report-file"])
        .arg(&file)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(output.stdout.is_empty());
    assert!(stderr.contains("warning: Async context"), "{stderr}");
    let report: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(report["status"], "violations");
    assert_eq!(packages_with_findings(&report), ["helper"]);

    // A file that can't be written fails a check that passed or found violations, and the
    // findings are still reported.
    let directory = fixture.path().to_str().unwrap();
    for (package, findings) in [("clean", 0), ("helper", 1)] {
        let (code, report) = fixture.check(
            &[
                "-p",
                package,
                "--fail-on",
                "any",
                "--report-file",
                directory,
            ],
            &[],
        );
        assert_eq!(code, 2, "{report}");
        assert_eq!(report["status"], "error");
        assert_eq!(report["complete"], true);
        assert_eq!(report["errors"][0]["kind"], "report", "{report}");
        assert_eq!(report["findings"].as_array().unwrap().len(), findings);
    }

    // Compiler errors are shown in full, which the report alone doesn't do.
    fs::write(
        fixture.path().join("clean/src/lib.rs"),
        "pub fn broken() -> u32 {\n    \"text\"\n}\n",
    )
    .unwrap();
    let output = fixture
        .command()
        .args(["-p", "clean", "--report-file"])
        .arg(&file)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("error[E0308]"), "{stderr}");
    assert!(stderr.contains("clean/src/lib.rs:2:5"), "{stderr}");
    let report: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(report["status"], "error");
    assert!(
        error_messages(&report).contains("mismatched types"),
        "{report}"
    );
}

#[test]
#[ignore = "needs the pinned nightly"]
fn an_unknown_package_is_a_cargo_error() {
    let fixture = Fixture::new();
    let (code, report) = fixture.check(&["-p", "nonexistent"], &[]);
    assert_eq!(code, 2);
    assert_eq!(report["errors"][0]["kind"], "cargo", "{report}");
}

/// Builds everything in a new cache, so it takes minutes.
#[test]
#[ignore = "needs the pinned nightly and builds the lint and the driver"]
fn setup_leaves_a_redirected_lockfile_alone() {
    let fixture = Fixture::new();
    let home = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let lockfile: PathBuf = elsewhere.path().join("Cargo.lock");
    let lockfile_str = lockfile.to_str().unwrap();
    let env = [
        ("ASYNC_VET_HOME", home.path().to_str().unwrap()),
        // As `resolver.lockfile-path` in `$CARGO_HOME/config.toml` does too.
        ("CARGO_RESOLVER_LOCKFILE_PATH", lockfile_str),
    ];
    let status = Command::new("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(fixture.path())
        .env("RUSTUP_TOOLCHAIN", "nightly-2026-08-20")
        .env("CARGO_RESOLVER_LOCKFILE_PATH", lockfile_str)
        .status()
        .unwrap();
    assert!(status.success());
    let before = fs::read(&lockfile).unwrap();

    let status = fixture.command().arg("setup").envs(env).status().unwrap();
    assert!(status.success());
    assert_eq!(fs::read(&lockfile).unwrap(), before);

    let (code, report) = fixture.check(&["--workspace", "--locked"], &env);
    assert_eq!(code, 0, "{}", error_messages(&report));
    assert_eq!(fs::read(&lockfile).unwrap(), before);

    // A driver Dylint would rebuild, for a version that isn't SemVer, is rebuilt by the check's
    // preparation, not by Dylint during the check.
    let drivers = home.path().join(env!("CARGO_PKG_VERSION")).join("drivers");
    let driver = fs::read_dir(&drivers)
        .unwrap()
        .map(|entry| entry.unwrap().path().join("dylint-driver"))
        .find(|path| path.is_file())
        .expect("a driver");
    fs::write(&driver, "#!/bin/sh\necho 'nightly-2026-08-20 06.4.0'\n").unwrap();
    let mut permissions = fs::metadata(&driver).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    fs::set_permissions(&driver, permissions).unwrap();
    let (code, report) = fixture.check(&["--workspace", "--locked"], &env);
    assert_eq!(code, 0, "{}", error_messages(&report));
    assert_eq!(fs::read(&lockfile).unwrap(), before);
    assert!(
        fs::metadata(&driver).unwrap().len() > 1_000_000,
        "the driver was rebuilt"
    );
}
