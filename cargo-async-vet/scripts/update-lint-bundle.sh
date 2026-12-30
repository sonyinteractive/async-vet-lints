#!/bin/sh
# Regenerates `lint-bundle/Cargo.lock` from the root lockfile. Cargo drops the entries only the
# root's dev-dependencies use and keeps every other version, so the bundle builds with the same
# dependency versions as the tested checkout.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
root=$(cd "$here/.." && pwd)
toolchain=$(sed -n 's/^channel = "\(.*\)"/\1/p' "$root/rust-toolchain.toml")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp "$here/lint-bundle/Cargo.toml.bundle" "$work/Cargo.toml"
cp "$root/Cargo.lock" "$work/Cargo.lock"
cp -r "$root/src" "$work/src"
cargo "+$toolchain" metadata --offline --format-version 1 --manifest-path "$work/Cargo.toml" >/dev/null
cp "$work/Cargo.lock" "$here/lint-bundle/Cargo.lock"
echo "updated $here/lint-bundle/Cargo.lock"
