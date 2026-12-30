// rustc-env:CARGO_MANIFEST_DIR={{src-base}}

// In protocol mode, a crate Cargo compiles only as a dependency, without `CARGO_PRIMARY_PACKAGE`,
// is not analyzed, but the lints' names are known: under `-D warnings`, `-W async_vet_std_lock`
// is not an unknown lint, and nothing is reported.

pub async fn blocks() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

fn main() {}
