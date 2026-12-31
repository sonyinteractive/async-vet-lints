# Contributing to async-vet-lints

## Contributor License Agreement

Before we can accept a pull request, you must sign the
[Sony Interactive Entertainment Contributor License Agreement](https://github.com/sonyinteractive/sie-ospo-cla).

## Development setup

Install the toolchains and Dylint as in [With `cargo dylint`](README.md#with-cargo-dylint), then
run these checks from the repository root. `rust-toolchain.toml` selects the pinned nightly.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --release --locked
```

Then lint the example crates. `examples/standalone` should report 6 warnings, and
`examples/cross-crate` should report its two calls into `async_vet_demo_crate_a`.

```sh
(cd examples/standalone && cargo dylint --path ../.. -- --all-targets --locked)
(cd examples/cross-crate && cargo dylint --path ../.. --workspace -- --locked)
```

`cargo-async-vet/` is a separate workspace built with Rust 1.98, which its own
`rust-toolchain.toml` selects. Run its checks from that directory. The ignored tests run
`cargo async-vet` end to end on copies of a fixture workspace; they need the pinned nightly and
take a few minutes.

```sh
cd cargo-async-vet
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo test --locked -- --ignored
cargo package --locked --allow-dirty
```

`cargo-async-vet` builds the lint from a copy of its sources, `lint-bundle/`, with its own
manifest and lockfile. When the lint's dependencies, version, or edition change, update
`cargo-async-vet/lint-bundle/Cargo.toml.bundle` to match the root `Cargo.toml`; the
`cargo-async-vet` tests check that they agree. Then regenerate the bundle's lockfile from the
repository root with `cargo-async-vet/scripts/update-lint-bundle.sh`.

The GitHub Action is `action.yml` with `action/`. CI runs it on copies of the example crate and
of the projects in `.github/action-tests/`, placed outside the checkout as a consumer's would be,
and checks its outputs. `.github/action-tests/report.sh` tests its annotations and job summary.

CI runs these checks on every pull request.

## Reporting issues

Search [existing issues](https://github.com/sonyinteractive/async-vet-lints/issues) before opening
one. For lint behavior, include a minimal Rust example, any relevant `async_vet.toml` settings,
the Rust and Dylint versions, and the diagnostics you expected and received.

## Submitting changes

Fork the repository and open a pull request against `main`. Describe the change and how you
tested it, and link any related issues. Add or update a test fixture when changing lint behavior,
and describe user-visible changes in [CHANGELOG.md](CHANGELOG.md).

## License

By contributing, you agree that your contributions will be licensed under the
[Apache License 2.0](LICENSE).
