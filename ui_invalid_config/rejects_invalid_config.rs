// rustc-env:CARGO_MANIFEST_DIR={{src-base}}
// forbid-output:Async context

#![allow(dead_code)]

async fn reads_a_file() {
    let _contents = std::fs::read_to_string("settings.toml");
}

fn main() {}
