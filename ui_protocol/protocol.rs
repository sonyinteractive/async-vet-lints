// rustc-env:CARGO_MANIFEST_DIR={{src-base}}
// rustc-env:CARGO_PRIMARY_PACKAGE=1

// With `--cfg=async_vet_protocol="1"`, each finding carries a record, and the crate ends with a
// marker that counts the findings shown. `#[allow]` and `#[expect]` findings are not counted.

#![allow(dead_code)]

fn read_settings() -> String {
    std::fs::read_to_string("settings.toml").unwrap_or_default()
}

async fn reported() -> usize {
    read_settings().len()
}

#[allow(async_vet_may_block)]
async fn allowed() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

#[expect(async_vet_may_block)]
async fn expected() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

fn main() {}
