#![allow(dead_code)]

fn blocking_leaf() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

fn middle_layer() {
    blocking_leaf();
}

async fn transitive_call() {
    middle_layer();
}

fn main() {}
