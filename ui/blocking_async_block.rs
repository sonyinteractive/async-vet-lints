#![allow(dead_code)]

fn defines_a_blocking_async_body() {
    // Async bodies are analyzed as definitions even if this particular future is not polled,
    // just as an unused `async fn` is still analyzed.
    let _future = async {
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
}

fn main() {}
