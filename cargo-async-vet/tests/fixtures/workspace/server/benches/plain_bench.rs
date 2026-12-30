// `harness = false`, as Criterion benches are.
fn main() {
    let _ = bench_finding();
}

async fn bench_finding() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}
