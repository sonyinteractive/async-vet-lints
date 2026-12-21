#![allow(dead_code)]

use std::io::Write;

// `fs_err` wraps `std::fs` to add paths to its errors, and blocks the same way.
async fn reads_through_fs_err() {
    let _ = fs_err::read_to_string("settings.toml");
}

async fn writes_to_an_fs_err_file(file: &mut fs_err::File) {
    let _ = file.write_all(b"{}");
}

// Its `tokio` module is async.
async fn reads_through_fs_err_tokio() {
    let _ = fs_err::tokio::read_to_string("settings.toml").await;
}

async fn persists_a_temp_file() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let _ = file.persist("state.json");
}

fn main() {}
