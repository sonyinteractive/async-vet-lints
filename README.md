<div align="center">

# async-vet-lints

**Find blocking calls and nested-runtime panics in async Rust, at compile time.**

[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Dylint 6.4.0](https://img.shields.io/badge/dylint-6.4.0-blueviolet.svg)](https://github.com/trailofbits/dylint)
[![Rust nightly-2026-08-20](https://img.shields.io/badge/rust-nightly--2026--08--20-orange.svg)](rust-toolchain.toml)

</div>

A blocking call in async code, such as file I/O or `std::thread::sleep`, holds the executor thread
and stalls every task scheduled on it. Calling `block_on` inside a Tokio runtime panics. Both are
easy to miss in review when the call sits in a sync helper a few calls away from the `async fn`.

`async-vet-lints` is a [Dylint](https://github.com/trailofbits/dylint) library: a set of lints
that run while your project compiles, like Clippy, without adding a dependency. It follows the call
graph from every async context and reports the async code that reaches a known blocking or
panicking call, with the chain of calls that leads there.

## Example

```rust
fn load_settings() -> String {
    std::fs::read_to_string("settings.toml").unwrap_or_default()
}

async fn handle_request() -> usize {
    load_settings().len()
}

fn export_report() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {});
}

#[tokio::main]
async fn main() {
    handle_request().await;
    export_report();
}
```

```text
warning: Async context `handle_request` transitively calls blocking function `std::fs::read_to_string`
 --> src/main.rs:6:5
  |
6 |     load_settings().len()
  |     ^^^^^^^^^^^^^^^
  |
  = note: call chain: handle_request -> load_settings -> std::fs::read_to_string
  = note: blocking site: load_settings -> std::fs::read_to_string
  = note: `#[warn(async_vet_may_block)]` on by default

warning: Async context `async block in main` transitively calls `tokio::runtime::Runtime::block_on`, which panics when it runs inside a Tokio runtime
  --> src/main.rs:17:5
   |
17 |     export_report();
   |     ^^^^^^^^^^^^^^^
   |
   = note: call chain: async block in main -> export_report -> tokio::runtime::Runtime::block_on
   = note: panic site: export_report -> tokio::runtime::Runtime::block_on
   = help: `.await` the future instead, or move this call off the async worker thread, such as into `tokio::task::spawn_blocking`
   = note: `#[warn(async_vet_may_panic)]` on by default
```

## Highlights

- **Follows call chains.** Finds known blocking calls behind sync helpers, common closures such as
  `map` or `and_then`, and awaited `async fn`s, and prints the chain.
- **Understands Tokio.** Code in `spawn_blocking` is not flagged, a future passed directly to
  `tokio::spawn` is reported as its own task, and `Handle::try_current()` checks are recognized.
- **Catches nested-runtime panics.** `block_on`, `shutdown_timeout`, and the `blocking_*` methods
  of `tokio::sync` are reported when async code reaches them, before they can panic in production.
- **Points at your code.** Findings inside `#[tokio::main]`, `#[tokio::test]`, and
  `#[tracing::instrument]` bodies land on your lines, not on the attribute.
- **Low noise by default.** `std::sync::Mutex` locks have their own opt-in lint, and in-memory
  I/O, such as writing to a `Vec<u8>`, is not flagged.
- **Fits your workflow.** `#[allow]` and `#[expect]` work as for any lint in the checked
  packages, `cargo async-vet --fail-on any` fails CI, and `async_vet.toml` adds your own sinks and
  offloading helpers.

## Lints

| Lint | Default | Reports async code that reaches |
| --- | --- | --- |
| `async_vet_may_block` | warn | a call that blocks the executor thread |
| `async_vet_may_panic` | warn | a Tokio API that panics inside a runtime |
| `async_vet_std_lock` | allow | a `std::sync::Mutex` or `RwLock` lock |

Each lint reports an async context once, at the call that starts its shortest path to a sink, and
notes one other path, or two for panics.

## Quick start

**1. Install `cargo-async-vet`.** It needs Rust 1.98, rustup, and a C linker.

```bash
rustup toolchain install 1.98.0 --profile minimal
cargo +1.98.0 install cargo-async-vet --locked
```

To install from a checkout of this repository instead, run
`cargo +1.98.0 install --locked --path cargo-async-vet` in its root directory.

**2. Run it on your project.** From your project's workspace root:

```bash
cargo async-vet --workspace --all-targets
```

The first run installs `nightly-2026-08-20` with `rustc-dev` through rustup, without changing your
default toolchain, and builds the lint and Dylint's driver into `~/.cache/async-vet`. That takes a
few minutes; later runs reuse it. Your project must build on the pinned nightly. It runs on Linux
only for now, and is tested on x86_64; see the
[known limitations](cargo-async-vet/README.md#known-limitations).

**3. Check the setup.** The example crate in this repository reports 6 warnings. Run the check
from outside the clone: inside it, the repository's Cargo configuration for developing the lint
applies, and it links with `dylint-link`.

```bash
git clone --branch v0.3.1 https://github.com/sonyinteractive/async-vet-lints
cargo async-vet --manifest-path async-vet-lints/examples/standalone/Cargo.toml --all-targets --locked
```

A run without findings is not proof that nothing blocks; see
[What it does not see](#what-it-does-not-see).

### In CI

Findings are warnings, and a check with findings still exits 0. To fail on them, and to review
locks too:

```bash
cargo async-vet setup                       # optional: prepare the toolchain in the image
cargo async-vet --workspace --all-targets --locked --fail-on any -W async_vet_std_lock
```

The exit status is 0 when the check passed, 1 when a finding fails `--fail-on any`, and 2 when
the check could not run or did not finish, so a broken setup never passes. If the project denies
warnings, with `-D warnings` in `RUSTFLAGS` or in `[lints]`, findings are compiler errors and the
check exits 2; add `--relax-warnings-policy` to keep them warnings. `--format json` writes a JSON
report to stdout, and `--report-file PATH` writes it to a file, with either format. See the
[`cargo-async-vet` README](cargo-async-vet/README.md) for every option and the report format.

#### GitHub Actions

This repository is also a GitHub Action. It builds `cargo-async-vet` from the same release, and
the lint and Dylint's driver, into `~/.cache/async-vet-action` (about 50 MB). It annotates up to 10
errors and 10 warnings, lists up to 100 findings in the job summary, and shows them all in the
step's log:

```yaml
jobs:
  async-vet:
    runs-on: ubuntu-latest
    permissions:
      contents: read
    steps:
      - uses: actions/checkout@v7
        with:
          persist-credentials: false
      - uses: sonyinteractive/async-vet-lints@v0.3.1
        with:
          fail-on: any
          warn: async_vet_std_lock
```

| Input | Default | Meaning |
| --- | --- | --- |
| `working-directory` | `.` | Where to run, relative to the repository. Cargo finds the workspace from there; it must be in the repository too. |
| `workspace`, `all-targets` | `true` | `--workspace`, `--all-targets`. |
| `features`, `all-features` | | `--features`, `--all-features`. |
| `fail-on` | `never` | `any` fails the step when there are findings. Errors and incomplete checks always fail it. |
| `warn`, `allow` | | async-vet lints for `-W` and `-A`, separated by spaces. |
| `relax-warnings-policy`, `locked` | `false` | `--relax-warnings-policy`, `--locked`. |
| `cache` | `true` | Keep the tool, the lint and the driver in `~/.cache/async-vet-action`, for later runs on the same runner or an `actions/cache` step. With `false`, they are built in the job's temporary directory. |

The outputs are `status` (`passed`, `violations`, or `error`), `findings`, the number of findings,
and `report`, the path of the JSON report. If the Action fails before the check writes a report,
for example on an invalid input, they are `error`, 0, and empty. The Action runs on x86_64 Linux
runners with rustup and `jq`, as GitHub's Ubuntu runners are. It builds the code it checks, so
don't run it on `pull_request_target`.

The Action uses no other actions. On a fresh runner, it installs the pinned nightly and takes a few
minutes to build the tool, the lint, and the driver. To reuse them in later runs, cache the
directory before the Action, if your organization allows `actions/cache`:

```yaml
      - uses: actions/cache@v6
        with:
          path: ~/.cache/async-vet-action
          key: async-vet-${{ runner.os }}-${{ runner.arch }}-v0.3.1
```

`actions/cache` saves the directory at the end of a job that succeeds, so a run that fails on
findings doesn't save it.

### With `cargo dylint`

`cargo async-vet` runs the lint through Dylint. To use Dylint directly, for example to pass other
Cargo arguments or to use cross-crate summaries, install it and the toolchain:

```bash
rustup toolchain install nightly-2026-08-20 --profile minimal \
  -c rustc-dev -c llvm-tools-preview -c rust-src
rustup toolchain install 1.98.0 --profile minimal
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=cc \
  cargo +1.98.0 install cargo-dylint dylint-link --version 6.4.0 --locked
```

Then run the library from Git:

```bash
cargo +nightly-2026-08-20 dylint \
  --git https://github.com/sonyinteractive/async-vet-lints --tag v0.3.1 --pattern . \
  --workspace
```

Or declare it once in the workspace `Cargo.toml`:

```toml
[workspace.metadata.dylint]
libraries = [
    { git = "https://github.com/sonyinteractive/async-vet-lints", tag = "v0.3.1", pattern = "." },
]
```

```bash
cargo +nightly-2026-08-20 dylint --all --workspace
```

This checks libraries and binaries. Add `-- --all-targets` to include tests, examples, and
benchmarks.

If your project denies warnings, for example with `warnings = "deny"` under `[lints.rust]`,
findings fail the build. To see them as warnings instead, prefix either command with
`DYLINT_RUSTFLAGS="--force-warn async_vet_may_block --force-warn async_vet_may_panic"`.

To use a checkout of this repository instead, replace the `--git`, `--tag`, and `--pattern`
options with `--path /path/to/async-vet-lints`, or the `git`, `tag`, and `pattern` keys with
`path`.

Deny the lints to fail CI:

```bash
DYLINT_RUSTFLAGS="-D async_vet_may_block -D async_vet_may_panic -W async_vet_std_lock" \
  cargo +nightly-2026-08-20 dylint --all --workspace -- --all-targets
```

## Fixing findings

| Finding | Fix |
| --- | --- |
| Blocking call | Use the async API, such as `tokio::fs`, `tokio::process`, `tokio::net`, or `tokio::time::sleep`, or move the work into `tokio::task::spawn_blocking`. |
| Panic | `.await` the future instead of calling `block_on`, use the async form of a `blocking_*` method, or move the call into `spawn_blocking`. Code that runs both inside and outside a runtime can call `block_on` only when `Handle::try_current()` fails. |
| `std::sync` lock | Keep it if the critical section is short and the guard is dropped before the next `.await`, as Tokio's [shared state guide](https://tokio.rs/tokio/tutorial/shared-state) recommends. Otherwise use `tokio::sync::Mutex`. |

A panic finding means the call can hit Tokio's nested-runtime panic when a runtime drives the async
context; other failures of these APIs are not modeled. The lock lint is off by default because
short locks are often fine. List a lock in `blocking_functions` to report it as blocking.

**Reviewed exceptions.** Suppress a finding narrowly and say why. `#[allow]` and `#[expect]` apply
to the async function, an enclosing item or module, or the statement that creates an async block:

```rust
#[allow(async_vet_may_block)] // Runs once at startup, before the server accepts requests.
async fn load_startup_config() {
    // ...
}
```

With `cargo async-vet`, an `#[expect]` in a workspace member that isn't checked itself, only built
for a checked package, is unfulfilled; see the
[known limitations](cargo-async-vet/README.md#known-limitations).

<details>
<summary><b>Keeping builds without Dylint quiet</b></summary>

Builds without Dylint do not know the lint and report `unknown_lints`. Apply the attribute only
under Dylint and declare the `cfg` in `Cargo.toml`:

```rust
#[cfg_attr(dylint_lib = "async_vet_lints", allow(async_vet_may_block))]
```

```toml
[lints.rust]
unexpected_cfgs = { level = "warn", check-cfg = ["cfg(dylint_lib, values(any()))"] }
```

</details>

## What it detects

| Category | Sinks |
| --- | --- |
| Blocking | `std::thread::sleep`, `std::fs`, `std::process`, `std::net`, `std::sync` waits and channels, `crossbeam_channel`, `flume`, `futures::executor::block_on`, `fs_err`, `tempfile`, and sync I/O on files, sockets, pipes, and standard streams |
| Panics | `block_on`, `shutdown_timeout`, and the `blocking_*` methods of `tokio::sync` types |
| Locks | `std::sync::Mutex::lock`, `std::sync::RwLock::{read, write}` |
| Not analyzed | closures passed to `tokio::task::spawn_blocking`, `tokio::task::block_in_place`, or a configured boundary |

<details>
<summary><b>Full list of sinks</b></summary>

- Async contexts: `async fn`, `async { ... }` blocks, and `async || { ... }` closures.
- Blocking sources:
  - `std::thread::sleep`
  - `std::fs::{read_to_string, read, write, metadata, read_dir, create_dir, create_dir_all,
    remove_file, remove_dir, remove_dir_all, rename, copy}`
  - `std::fs::File::{open, create}` and `std::fs::OpenOptions::open`
  - `std::process::Command::{spawn, status, output}` and `std::process::Child::{wait,
    wait_with_output}`
  - `std::net::TcpStream::connect` and `std::net::TcpListener::accept`
  - `std::sync::Condvar::wait`, `std::sync::Barrier::wait`, and `std::thread::JoinHandle::join`
  - `std::sync::mpsc::Receiver::{recv, recv_timeout}` and `std::sync::mpsc::SyncSender::send`
  - `crossbeam_channel` and `flume`: `Receiver::{recv, recv_timeout, recv_deadline}` and
    `Sender::{send_timeout, send_deadline}`
  - `futures::executor::block_on`
  - the `fs_err` versions of the `std::fs` functions above, and `fs_err::File`; `fs_err::tokio` is
    async and not flagged
  - `tempfile::{tempfile, tempfile_in, tempdir, tempdir_in}`, `NamedTempFile::{new, new_in,
    persist, persist_noclobber}`, `TempDir::{new, new_in, close}`, and the `Builder` methods that
    create them
  - synchronous `std::io::{Read, Write, BufRead}` methods when the concrete receiver is a known
    blocking type: files, TCP and Unix streams, process pipes, standard input and output, and I/O
    wrappers around them. In-memory receivers such as `Vec<u8>` are not flagged.
- Tokio APIs that panic inside a runtime:
  - `Runtime::block_on`, `Handle::block_on`, `LocalSet::block_on`, and `LocalRuntime::block_on`
  - `Runtime::shutdown_timeout` and `LocalRuntime::shutdown_timeout`, unless the timeout is a
    literal zero: `Duration::ZERO`, `Duration::default()`, `Duration::new(0, 0)`, or a
    `Duration::from_*` constructor called with `0` or `0.0`
  - `blocking_lock`, `blocking_read`, `blocking_write`, `blocking_send`, `blocking_recv`, and the
    other `blocking_*` methods of `tokio::sync` types
- `std::sync` locks, reported only when `async_vet_std_lock` is enabled:
  `std::sync::Mutex::lock` and `std::sync::RwLock::{read, write}`.
- Boundaries, whose closure arguments are not analyzed: `tokio::task::spawn_blocking` and
  `tokio::task::block_in_place`. The lint does not check the boundary itself; `block_in_place`,
  for example, panics on a current-thread runtime.

</details>

<details>
<summary><b>How calls are followed</b></summary>

All async bodies are analyzed as definitions, including unused `async fn` items and an `async`
block whose future is constructed but not polled at that call site. The lint does not attempt
whole-program reachability. Panic findings assume that the async context runs on a Tokio runtime.

**Async functions.** Calling an `async fn`, whether its future is awaited directly or stored and
awaited later, makes the caller inherit the function's status. A future dropped without being
polled does not, in these forms: `fetch();`, `let _ = fetch();`, `drop(fetch());`, and
`let f = fetch();` where `f` is never read. Other forms, such as `let _ = { fetch() };`, still
count.

**Spawned tasks.** A future passed directly to a Tokio spawn API (`tokio::spawn`,
`tokio::task::spawn_local`, `Handle::spawn`, `Runtime::spawn`, `JoinSet::spawn*`,
`LocalSet::spawn_local`), optionally through `tracing`'s `.instrument(span)` or
`.in_current_span()`, runs as a separate task, so only the spawned function is reported. Arguments
evaluated before spawning, including `.await` expressions, still count for the caller. So does a
future passed through any other adapter or stored in a variable before it is spawned.

**Closures.** A closure literal called where it is written, as in
`(|| std::fs::write(path, data))()`, runs in the caller. So does a closure literal passed to an
`Option`, `Result`, or `Iterator` method that calls it before returning, such as `map` or
`and_then` on an `Option`, or `for_each` or `fold` on an iterator. A closure passed to a lazy
adapter such as `Iterator::map` or `filter_map` runs in the caller when a recognized consumer, such
as `collect`, `count`, `sum`, or `for_each`, is called on the same chain of iterator methods, as in
`.map(..).collect()`, or when a `for` loop iterates over the chain.

**Generated code.** Async bodies generated by another crate's macro, such as `#[tokio::main]`,
`#[tokio::test]`, or a web framework's route attribute, are reported at the user's code inside
them, including calls of other crates' macros. A blocking call that the macro itself writes into
the body, as in a macro that expands to an `async` block, is reported at the macro's invocation. A
call from a generated body to one of the user's `async fn`s is not reported there when the
function is reported itself at the same or a stricter lint level.

**Runtime checks.** A Tokio panic API is not reported when it is called directly in a branch that
runs only when `tokio::runtime::Handle::try_current()` of the same Tokio crate failed: the `else`
of `if Handle::try_current().is_ok()` or `if let Ok(_) = Handle::try_current()`, the body of
`if Handle::try_current().is_err()`, or an `Err(_)` arm of `match Handle::try_current()`. Nothing
between the check and the call may suspend: the branch contains no `.await`, and in a `match`,
neither do its own guard and the guards of the arms before it. Functions called from the branch
are checked as usual.

</details>

## Configuration

Add `async_vet.toml` to the workspace root. All fields are optional:

```toml
unknown = "assume_non_blocking"
summaries = false

blocking_functions = ["my_crate::legacy::blocking_call"]
blocking_types = ["my_crate::BlockingReader"]
boundaries = ["my_runtime::spawn_blocking"]
```

| Field | Meaning |
| --- | --- |
| `blocking_functions` | extra blocking functions, as paths |
| `blocking_types` | receiver types whose I/O and wait methods block |
| `boundaries` | functions whose closure arguments may block, like `spawn_blocking` |
| `unknown` | how calls without a resolved target count: `"assume_non_blocking"` (default) or `"assume_blocking"` |
| `summaries` | experimental propagation across the crates of the workspace (default `false`) |
| `summaries_dir` | where summaries are written (default `target/async-vet/summaries` under the root) |

The lint looks for `async_vet.toml` from each crate's directory upward, so a member crate's own file
takes precedence over the root one. Invalid files are compilation errors.

<details>
<summary><b>Path matching, file changes, and cross-crate summaries</b></summary>

**Paths.** A configured path matches the full path or a suffix of whole `::`-separated segments:
`my_crate::legacy::blocking_call`, `legacy::blocking_call`, and `blocking_call` all match
`my_crate::legacy::blocking_call`, but `call` does not. Paths include the crate name, both for items
of the crate being linted and for items of its dependencies. Generic arguments are ignored, so
`my_crate::Pool::get` and `my_crate::Pool::<T>::get`, as printed in diagnostics, are equivalent.

**File changes.** Malformed TOML, unknown keys, and invalid values are compilation errors. Edits to
`async_vet.toml` re-run the lint on the next build. With `cargo dylint`, after adding the file to a
workspace that was already linted without one, run `cargo clean` once; `cargo async-vet` notices
added, moved, and deleted files itself.

**Summaries.** Cross-crate summaries are experimental and record one sink per function for each
lint. Files in an older summary format, such as those written by 0.1.0, are ignored. Files that an
older release wrote in the current format are still read, even if that release detected different
sinks. After an upgrade, delete the summaries directory or set a new `summaries_dir`, run
`cargo clean`, and lint the workspace again, so that every crate writes a new summary. Until then,
findings that depend on a missing summary are absent, and findings from stale files remain. Do not
share a summaries directory between lint versions. `cargo async-vet` cannot tell whether summaries
are current, so it refuses to check a crate that turns them on; use `cargo dylint` for them.

</details>

## What it does not see

- **Code outside your workspace.** Dependencies are not analyzed. A call into one is reported only
  if it is a listed sink, or, with summaries on, a workspace crate that reaches one.
- **Calls it cannot resolve.** Calls through local function pointers or closure variables count as
  non-blocking unless `unknown = "assume_blocking"`. Trait methods called through generics or `dyn`
  are not followed to their implementations.
- **Which runtime runs the code.** Blocking on a runtime dedicated to one task, or in a one-shot
  command-line tool, is still reported. Panic findings assume a Tokio runtime.
- **Other callbacks.** Functions passed by name, as in `.map(std::fs::read)`, iterators consumed in
  another statement, and stored closures are not followed.
- **A few sinks.** A plain `send` on a bounded `crossbeam_channel` or `flume` channel can block but
  is not flagged, and dropping a `Runtime` in async code is not detected.

Expect some repetition: one sink behind several nested `async fn`s is reported once for each of
them. `Stdin::lock` and `Stdout::lock` are reported as blocking, although they wait only while
another thread holds the stream.

## How it works

During compilation, the lint builds a call graph of each crate, marks known sinks, and propagates
their status back to the async contexts that reach them.

```mermaid
flowchart LR
    Project["Rust project"] --> Compile["Compile with async-vet"]
    Compile --> Graph["Build call graph<br/>mark async contexts and blocking operations"]
    Graph --> Propagate["Propagate each status<br/>back to callers"]
    Propagate --> Diagnostic["Diagnostic<br/>affected async context and call chain"]
```

## Examples and tests

`examples/standalone/` exercises the supported blocking sources, and `examples/cross-crate/`
demonstrates cross-crate summaries. The UI tests in `ui/` and `examples/*.rs` pin the expected
diagnostics for each rule.

## Contributing

Contributions are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for the development setup and
the checks to run, and [CHANGELOG.md](CHANGELOG.md) for changes between releases.

## License

Licensed under the [Apache License 2.0](LICENSE).
