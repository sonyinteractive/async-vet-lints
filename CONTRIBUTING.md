# Contributing to async-vet-lints

## Contributor License Agreement

Before we can accept a pull request, you must sign the
[Sony Interactive Entertainment Contributor License Agreement](https://github.com/sonyinteractive/sie-ospo-cla).

## Development setup

Install the toolchain and Dylint as in step 1 of the [quick start](README.md#quick-start), then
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

Maintainers run the same checks before merging a pull request.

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
