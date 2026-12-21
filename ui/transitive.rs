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

async fn blocking_async_leaf() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

// Awaiting `blocking_async_leaf` is one call from the sink and `middle_layer` is two, so the await
// is reported first.
async fn fewer_calls_through_an_async_fn() {
    middle_layer();
    blocking_async_leaf().await;
}

fn main() {}
