#![allow(dead_code)]

use std::io::Write;

async fn writes_to_memory() {
    let mut bytes = Vec::new();
    bytes.write_all(b"already buffered").unwrap();
}

fn main() {}
