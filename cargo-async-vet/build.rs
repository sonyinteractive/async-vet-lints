//! Embeds the lint source from `lint-bundle/` so the frontend can build the lint it was tested
//! with. `lint-bundle/src` and `lint-bundle/rust-toolchain.toml` link to the lint's own files, so
//! a checkout, `cargo install --git` and the packaged crate all embed the same bytes.

use sha2::{Digest, Sha256};
use std::{
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

fn main() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("set by Cargo"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("set by Cargo"));
    let bundle = manifest_dir.join("lint-bundle");

    let toolchain_file = bundle.join("rust-toolchain.toml");
    // Not `Cargo.toml`: Cargo leaves a directory with one out of the package.
    let manifest = bundle.join("Cargo.toml.bundle");
    let channel = toml_string(&toolchain_file, "channel");
    let lint_version = toml_string(&manifest, "version");

    // The lint is built with only the components its build needs; the repository's own
    // `rust-toolchain.toml` also lists development tools.
    let toolchain_toml = format!(
        "[toolchain]\nchannel = \"{channel}\"\nprofile = \"minimal\"\n\
         components = [\"rustc-dev\", \"llvm-tools-preview\"]\n"
    );
    let generated_toolchain = out_dir.join("rust-toolchain.toml");
    fs::write(&generated_toolchain, &toolchain_toml).expect("write rust-toolchain.toml");

    let mut files = vec![
        ("Cargo.toml".to_string(), manifest.clone()),
        ("Cargo.lock".to_string(), bundle.join("Cargo.lock")),
        ("rust-toolchain.toml".to_string(), generated_toolchain),
    ];
    let src = bundle.join("src");
    let mut sources = fs::read_dir(&src)
        .unwrap_or_else(|error| panic!("read `{}`: {error}", src.display()))
        .map(|entry| entry.expect("read directory entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .collect::<Vec<_>>();
    sources.sort();
    for path in sources {
        let name = path.file_name().expect("file name").to_string_lossy();
        files.push((format!("src/{name}"), path));
    }

    let mut hasher = Sha256::new();
    let mut entries = String::new();
    for (name, path) in &files {
        let bytes =
            fs::read(path).unwrap_or_else(|error| panic!("read `{}`: {error}", path.display()));
        hasher.update((name.len() as u64).to_le_bytes());
        hasher.update(name.as_bytes());
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
        let path = path.canonicalize().expect("canonicalize bundle file");
        writeln!(entries, "    ({name:?}, include_bytes!({path:?})),").unwrap();
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let hash = hasher
        .finalize()
        .iter()
        .fold(String::new(), |mut out, byte| {
            write!(out, "{byte:02x}").unwrap();
            out
        });

    let generated = format!(
        "/// The lint's files, relative to its package root.\n\
         pub const FILES: &[(&str, &[u8])] = &[\n{entries}];\n\
         /// SHA-256 of the file names and contents.\n\
         pub const HASH: &str = {hash:?};\n\
         pub const LINT_VERSION: &str = {lint_version:?};\n\
         /// The nightly the lint is built with, such as `nightly-2026-08-20`.\n\
         pub const CHANNEL: &str = {channel:?};\n"
    );
    fs::write(out_dir.join("bundle.rs"), generated).expect("write bundle.rs");
    fs::copy(src.join("protocol.rs"), out_dir.join("protocol.rs")).expect("copy protocol.rs");

    println!("cargo:rerun-if-changed=lint-bundle");
    println!("cargo:rerun-if-changed={}", src.display());
    println!(
        "cargo:rustc-env=ASYNC_VET_HOST={}",
        env::var("TARGET").expect("set by Cargo")
    );
}

/// The first `key = "value"` in a small TOML file. Both files are ours, with simple top-level
/// tables, so a full parser isn't needed here.
fn toml_string(path: &Path, key: &str) -> String {
    let text = fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("read `{}`: {error}", path.display()));
    text.lines()
        .find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == key).then(|| value.trim().trim_matches('"').to_string())
        })
        .unwrap_or_else(|| panic!("no `{key}` in `{}`", path.display()))
}
