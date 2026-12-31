# cargo-async-vet

Runs the [async-vet lints](https://github.com/sonyinteractive/async-vet-lints) on a Cargo
workspace: blocking calls, `std::sync` locks and Tokio runtime panics reachable from async code.
One install, no `cargo-dylint`, a stable exit status, and an optional JSON report.

```bash
rustup toolchain install 1.98.0 --profile minimal
cargo +1.98.0 install cargo-async-vet --locked
cargo async-vet --workspace --all-targets
```

`cargo-async-vet` needs Rust 1.98 to install, rustup, and a C linker (`cc`). It runs on Linux
only for now, and is tested on x86_64; see the [known limitations](#known-limitations). An install
with `--git` or from a checkout needs Git to make symbolic links, as it does on Linux.

## First run

The lints are compiler plugins, so they run with a pinned nightly. On the first check,
`cargo async-vet`:

1. installs `nightly-2026-08-20` with `rustc-dev` and `llvm-tools-preview` through rustup, about
   1.5 GB, without changing your default toolchain;
2. builds the lint from the source bundled in this package, with its own lockfile;
3. builds Dylint's driver for that toolchain.

This takes a few minutes and needs crates.io. Later runs reuse it. The lint and the driver go to
`~/.cache/async-vet`, or `$ASYNC_VET_HOME`, and the toolchain to rustup's directory.
`cargo async-vet setup` does the same ahead of time, for example in a CI image. Your project must
build on the pinned nightly.

The check's build output goes to `dylint/` in Cargo's target directory, shared with manual
`cargo dylint` runs.
`Cargo.lock` changes only as it would in `cargo check`; pass `--locked` to forbid that.

## Use

```bash
cargo async-vet                           # the current package, or the default members
cargo async-vet --workspace --all-targets
cargo async-vet -p server --features tls
cargo async-vet --workspace --fail-on any # exit 1 on any finding
cargo async-vet --workspace --format json > async-vet.json
cargo async-vet --workspace --report-file async-vet.json # the usual output, and the report
cargo async-vet doctor                    # what is installed, and the workspace's configs
```

| Option | Meaning |
| --- | --- |
| `--workspace`, `-p SPEC`, `--exclude SPEC`, `--manifest-path PATH` | Package selection, read by Cargo. Only workspace members can be checked. |
| `--lib`, `--bins`, `--bin NAME`, `--tests`, `--all-targets`, ... | Target selection, read by Cargo. |
| `--features`, `--all-features`, `--no-default-features` | Feature selection, read by Cargo. |
| `--fail-on never\|any` | `never` (default) reports findings and exits 0; `any` exits 1 if there is one. |
| `--format human\|json` | `json` writes one object to stdout and everything else to stderr. |
| `--report-file PATH` | Also write the JSON report to `PATH`, whatever the format. The diagnostics still go to stderr. If the file can't be written, the check fails with an error of kind `report`. |
| `-W LINT`, `-A LINT` | Warn on or allow one of the async-vet lints, such as `-W async_vet_std_lock`. |
| `--relax-warnings-policy` | Undo a command-line `-D warnings` (from `RUSTFLAGS` or `[lints]`) for this check, so findings stay warnings. |
| `--locked`, `--frozen`, `--offline` | As in Cargo. With `--offline` or `--frozen`, the toolchain and Dylint's driver aren't installed; the lint can still be built from Cargo's local cache. Anything else missing is an error. Rustup older than 1.28.1 can still download a toolchain; see the [known limitations](#known-limitations). |

Cargo decides what the selection means, and the packages whose targets it checks are the ones
analyzed. A member built only because a checked package depends on it, as a library-only member is
for `--workspace --bins`, isn't analyzed.

Other Cargo and rustc arguments are rejected, because they could change what is analyzed or how the
results are read. Use `cargo dylint` for those.

To fail on findings, use `--fail-on any`, not `-D`: a denied finding stops its crate's
compilation, so the crates that depend on it aren't checked and the result is an error. The same
happens when the project's own lint settings deny warnings, as `-D warnings` in `RUSTFLAGS` or
`warnings = "deny"` in `[lints]` do; `--relax-warnings-policy` undoes those for the check.

## CI

On GitHub, use the
[GitHub Action](https://github.com/sonyinteractive/async-vet-lints#github-actions), which
does what follows and annotates the findings.

Elsewhere, cache `$ASYNC_VET_HOME`: about 45 MB, the lint and Dylint's driver. The nightly is
installed through rustup on each run unless the image has it; `cargo async-vet setup` in the image
build installs everything ahead of time. The cache is valid for one image: the driver links to the
toolchain under `$RUSTUP_HOME`. A GitLab job, in an image with rustup and a C linker:

```yaml
async-vet:
  variables:
    ASYNC_VET_HOME: $CI_PROJECT_DIR/.async-vet/home
  cache:
    key: async-vet-0.3.1-image1 # change the last part with the image
    paths: [.async-vet/]
  script:
    - |
      if [ ! -x .async-vet/bin/cargo-async-vet ]; then
        rustup toolchain install 1.98.0 --profile minimal
        cargo +1.98.0 install --locked --root .async-vet cargo-async-vet --version '=0.3.1'
      fi
    - export PATH="$CI_PROJECT_DIR/.async-vet/bin:$PATH"
    - cargo async-vet --workspace --all-targets --locked --report-file async-vet.json
  artifacts:
    when: always
    paths: [async-vet.json]
```

The lint is built with its own lockfile, and a `[patch]` in your Cargo configuration that changes
one of its dependencies is an error. To install from a Git mirror instead, use
`--git <url> --rev <commit>`, and change the cache key with the commit; for a private server, set
`CARGO_NET_GIT_FETCH_WITH_CLI=true` so Cargo uses Git's credentials.

## Exit status

| Exit | Status | Meaning |
| --- | --- | --- |
| 0 | `passed` | The check completed and the policy passed. Findings may remain under `--fail-on never`. |
| 1 | `violations` | The check completed and a finding violates `--fail-on any`. |
| 2 | `error` | Bad arguments or configuration, a setup problem, a build error, an incomplete check, or a report that couldn't be written. |

A check that did not run, or did not finish, never passes. The lint marks every compilation unit it
analyzed, and `cargo async-vet` matches those marks against the units Cargo planned and built,
including results Cargo replays from its cache. If marks are missing from a build that otherwise
succeeded, it checks the workspace's crates once more, bypassing their cached results, and exits
2 if one is still missing. A build error exits 2, whatever findings were received.

Cross-crate summaries (`summaries = true` in `async_vet.toml`) are rejected with exit 2: they are
files Cargo doesn't track, so a check can't show they were current. Use `cargo dylint` for them.

## JSON

`--format json` writes this object to stdout, and `--report-file` to a file. A first run of
`cargo async-vet --all-targets --fail-on any --format json` on the
[example crate](https://github.com/sonyinteractive/async-vet-lints/tree/main/examples/standalone),
with only the first of its six findings:

```json
{
  "schema_version": 1,
  "status": "violations",
  "complete": true,
  "fail_on": "any",
  "tool": {"cargo_async_vet": "0.3.1", "lint": "0.3.1", "bundle": "…", "dylint": "6.4.0", "toolchain": "nightly-2026-08-20"},
  "summary": {"findings": 6, "by_rule": {"async_vet_may_block": 6}, "packages": 1, "units": 2, "units_from_cache": 0, "other_compiler_warnings": 0},
  "findings": [
    {
      "rule": "async_vet_may_block",
      "level": "warning",
      "package": "async-vet-demo-project",
      "targets": [{"name": "async_vet_demo_project", "kind": "lib", "test": false}, {"name": "async_vet_demo_project", "kind": "lib", "test": true}],
      "message": "Async context `async_context_violation_direct` transitively calls blocking function `std::fs::read_to_string`",
      "async_context": "async_context_violation_direct",
      "caller": {"file": "src/lib.rs", "start": [149, 5], "end": [149, 37]},
      "operation": {
        "name": "std::fs::read_to_string",
        "caller": "blocking_calls_fully_qualified",
        "location": {"file": "src/lib.rs", "start": [9, 13], "end": [9, 72]}
      },
      "chain": ["async_context_violation_direct", "blocking_calls_fully_qualified", "std::fs::read_to_string"],
      "paths": [
        {"location": {"file": "src/lib.rs", "start": [149, 5], "end": [149, 37]}, "operation": {"name": "std::fs::read_to_string", "caller": "blocking_calls_fully_qualified", "location": {"file": "src/lib.rs", "start": [9, 13], "end": [9, 72]}}, "chain": ["async_context_violation_direct", "blocking_calls_fully_qualified", "std::fs::read_to_string"]},
        {"location": {"file": "src/lib.rs", "start": [149, 5], "end": [149, 37]}, "operation": {"name": "std::fs::read", "caller": "blocking_calls_fully_qualified", "location": {"file": "src/lib.rs", "start": [10, 13], "end": [10, 62]}}, "chain": ["async_context_violation_direct", "blocking_calls_fully_qualified", "std::fs::read"]}
      ],
      "help": []
    }
  ],
  "errors": [],
  "notes": []
}
```

- Paths are relative to the workspace root and use `/`. Lines and columns count from 1, and `end`
  is exclusive.
- `caller` is where the path leaves the async context. `operation.location` is the call of the
  operation, or `null` when it is in another crate or macro.
- `paths` lists every path the diagnostic shows, the first one included.
- A finding a library's normal and test builds both report appears once, with both in `targets`.
- `errors` explains `status: "error"`, with a `kind`: `arguments`, `setup`, `compiler`, `cargo`,
  `dylint`, `incomplete`, or `report`, when the `--report-file` couldn't be written. A `cargo`
  error is Cargo rejecting the selection, with its message, or Cargo failing without a compiler
  error, such as in a build script; that is described only in Cargo's output on stderr.
- `fail_on` is `null` when the arguments couldn't be read.

## Known limitations

- **Linux only.** On other systems, `doctor` reports that the host isn't supported, but `setup`
  and checks don't stop early and may fail later, while building.
- **`build.target` in the global Cargo configuration breaks setup**, even when it names the host:
  Cargo puts Dylint's driver where Dylint 6.4.0 doesn't look for it, and setup fails with
  `Could not copy …/target/debug/dylint_driver-…`. Remove the setting from
  `$CARGO_HOME/config.toml` (`~/.cargo/config.toml` by default), run `cargo async-vet setup`, and
  restore it. Checks work with it as long as the driver doesn't need to be built again.
- **Rustup older than 1.28.1 can download a toolchain** with `--offline`, `--frozen`, `doctor`,
  and `setup --offline`: it ignores `RUSTUP_AUTO_INSTALL=0`, so a query in a project whose
  `rust-toolchain.toml` names a missing toolchain installs it. Use rustup 1.28.1 or later to
  avoid downloads; check with `rustup --version` outside such a project, since the query itself
  can start the download.
- **`#[expect]` in a member that isn't checked.** A workspace member that is built only because a
  checked package depends on it isn't analyzed, such as a member library that `server` uses in
  `cargo async-vet -p server`. An `#[expect(async_vet_may_block)]` there is unfulfilled, and if
  the project denies warnings, the check exits 2. Check that member too, for example with
  `--workspace --all-targets`, or use `#[allow]` in it. `--relax-warnings-policy` helps when
  `-D warnings` comes from the command line or `[lints]`.

## License

Apache-2.0.
