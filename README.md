# async-vet-lints

`async-vet-lints` is a Dylint library that detects blocking operations reachable from async
contexts. It reports direct and transitive call chains and recognizes blocking boundaries such as
`tokio::task::spawn_blocking`.

## Scope

- Async contexts:
  - `async fn`
  - `async { ... }` blocks
  - `async || { ... }` closures
- Blocking sources:
  - `std::thread::sleep`
  - `std::fs::{read_to_string, read, write, metadata, read_dir, create_dir, create_dir_all, remove_file, remove_dir, remove_dir_all, rename, copy}`
  - `std::fs::File::{open, create}`
  - `std::fs::OpenOptions::open`
  - `std::process::Command::{spawn, status, output}`
  - `std::process::Child::{wait, wait_with_output}`
  - `std::net::TcpStream::connect`, `std::net::TcpListener::accept`
  - `std::sync::Mutex::lock`, `std::sync::RwLock::{read, write}`, `std::sync::Condvar::wait`
  - synchronous `std::io::{Read, Write, BufRead}` methods when the concrete receiver is a known
    blocking type, including files, TCP/Unix streams, process pipes, standard input/output, and I/O
    wrappers around them; in-memory receivers such as `Vec<u8>` are not flagged
- Allowed boundaries:
  - `tokio::task::spawn_blocking`
  - `tokio::task::block_in_place`

All async bodies are analyzed as definitions, including unused `async fn` items and an `async`
block whose future is constructed but not polled at that call site. The lint does not attempt
whole-program reachability or future-poll analysis.

## Requirements

The supported toolchain is pinned in `rust-toolchain.toml`:

```bash
rustup toolchain install nightly-2026-03-16 \
  --profile minimal \
  -c rustc-dev -c llvm-tools-preview -c rust-src
rustup toolchain install 1.97.0 --profile minimal
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=cc \
  cargo +1.97.0 install cargo-dylint dylint-link --version 6.3.0 --locked
```

Rust 1.97 is used to install the CLI; the lint library uses the pinned nightly toolchain.

## Configuration

Add `async_vet.toml` to the target repository root. All fields are optional:

```toml
unknown = "assume_non_blocking"
summaries = false

blocking_functions = ["my_crate::legacy::blocking_call"]
blocking_types = ["my_crate::BlockingReader"]
boundaries = ["my_runtime::spawn_blocking"]
```

- `blocking_functions`: extra blocking functions (string paths)
- `blocking_types`: receiver types used to classify potentially blocking methods
- `boundaries`: functions whose closure arguments are approved blocking regions
- `unknown`: classify unresolved calls as `"assume_non_blocking"` (default) or `"assume_blocking"`
- `summaries`: enable experimental cross-crate propagation (default: `false`)
- `summaries_dir`: summary directory (defaults to `target/async-vet/summaries` under the repo root)

A configured path matches the full path or a suffix of whole `::`-separated segments:
`my_crate::legacy::blocking_call`, `legacy::blocking_call`, and `blocking_call` all match
`my_crate::legacy::blocking_call`, but `call` does not. Paths include the crate name, both for items
of the crate being linted and for items of its dependencies. Generic arguments are ignored, so
`my_crate::Pool::get` and `my_crate::Pool::<T>::get`, as printed in diagnostics, are equivalent.

Malformed TOML, unknown keys, and invalid values are compilation errors. Edits to `async_vet.toml`
re-run the lint on the next build. After adding the file to a workspace that was already linted
without one, run `cargo clean` once.

## Usage

From the target repo root:

```bash
cargo +nightly-2026-03-16 dylint \
  --path /path/to/async-vet-lints \
  --workspace -- --all-targets
```

The lint is deny-by-default. Use report-only mode during adoption:

```bash
DYLINT_RUSTFLAGS="-W async_vet_may_block" \
  cargo +nightly-2026-03-16 dylint \
    --path /path/to/async-vet-lints \
    --workspace -- --all-targets
```

The lint can also be fetched from Git:

```bash
cargo +nightly-2026-03-16 dylint \
  --git https://github.com/sonyinteractive/async-vet-lints.git \
  --pattern . \
  --workspace -- --all-targets
```

`async_vet.toml` is always read from the target repository root.

### Handling findings

The diagnostic call chain ends at the blocking sink. Prefer an async API or move the cohesive
blocking operation behind a configured boundary. Suppress intentional cases narrowly and document
the reason. `#[allow]` and `#[expect]` apply to the async function, an enclosing item or module,
or the statement that creates an async block:

```rust
#[allow(async_vet_may_block)] // Reason this cannot block the executor in practice.
async fn reviewed_exception() {
    // ...
}
```

`std::sync::Mutex::lock` can block the executor thread while it waits for the lock. A synchronous
mutex is still appropriate for short, low-contention critical sections whose guard is dropped
before the next `.await`; see Tokio's
[shared state guide](https://tokio.rs/tokio/tutorial/shared-state). When suppressing such a
finding, document why those conditions hold. If the guard must be held across an `.await`, use
`tokio::sync::Mutex`; Clippy's `await_holding_lock` reports synchronous guards held across one.

Builds without Dylint do not know the lint and report `unknown_lints`. To keep them quiet, apply
the attribute only under Dylint and declare the `cfg` in `Cargo.toml`:

```rust
#[cfg_attr(dylint_lib = "async_vet_lints", allow(async_vet_may_block))]
```

```toml
[lints.rust]
unexpected_cfgs = { level = "warn", check-cfg = ["cfg(dylint_lib, values(any()))"] }
```

## Examples

`examples/standalone/` exercises supported blocking sources. `examples/cross-crate/` demonstrates
cross-crate propagation.

## How it works

During compilation, the lint builds a call graph, marks known blocking operations, and propagates
that status back to async callers. Diagnostics identify the affected async context and a call chain
to the blocking operation.

```mermaid
flowchart LR
    Project["Rust project"] --> Compile["Compile with async-vet"]
    Compile --> Graph["Build call graph<br/>mark async contexts and blocking operations"]
    Graph --> Propagate["Propagate may-block status<br/>back to callers"]
    Propagate --> Diagnostic["Diagnostic<br/>affected async context and call chain"]
```

## Limitations

- Dynamic dispatch, function pointers, and some generic calls may be unresolved. Configure `unknown`
  according to the required assurance level.
- Closure propagation models `Iterator::for_each`, but not all callback APIs or immediately invoked
  closures.
- Cross-crate summaries are opt-in and do not yet validate schema versions or stale data.
