#[allow(dead_code)]
pub async fn async_calls_other_crate() {
    async_vet_demo_crate_a::blocking_helper();
}

