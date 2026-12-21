#[allow(dead_code)]
pub fn blocking_helper() {
    let _ = std::fs::read_to_string("/tmp/async_vet_demo_missing_file");
}

#[allow(dead_code)]
pub async fn blocking_async_helper() {
    blocking_helper();
}

