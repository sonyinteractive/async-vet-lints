# Contributing to async-vet-lints

## Contributor License Agreement

Before we can accept a pull request, you must sign the
[Sony Interactive Entertainment Contributor License Agreement](https://github.com/sonyinteractive/sie-ospo-cla).

## Development setup

Follow the [toolchain and Dylint setup](README.md#requirements), then run these checks from the
repository root.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --lib --locked
cargo build --release --locked
```

## Reporting issues

Search [existing issues](https://github.com/sonyinteractive/async-vet-lints/issues) before opening
one. For lint behavior, include a minimal Rust example, any relevant `async_vet.toml` settings,
the Rust and Dylint versions, and the diagnostics you expected and received.

## Submitting changes

Fork the repository and open a pull request against `main`. Describe the change and how you
tested it, and link any related issues. Add or update a test fixture when changing lint behavior.

## License

By contributing, you agree that your contributions will be licensed under the
[Apache License 2.0](LICENSE).
