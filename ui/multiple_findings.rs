#![allow(dead_code)]

async fn first_finding_uses_the_earliest_site() {
    let _contents = std::fs::read("first.toml");
    std::thread::sleep(std::time::Duration::from_millis(1));
}

fn blocking_helper() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

async fn second_finding_is_transitive() {
    blocking_helper();
}

async fn third_finding() {
    let _metadata = std::fs::metadata("third.toml");
}

fn deep_blocking_leaf() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

fn longer_path() {
    deep_blocking_leaf();
}

fn shorter_path() {
    let _contents = std::fs::read("short.toml");
}

async fn fourth_finding_uses_the_shortest_chain() {
    longer_path();
    shorter_path();
}

fn main() {}
