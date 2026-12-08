#![allow(dead_code)]

struct InMemoryReader;

impl InMemoryReader {
    fn read(&self) -> &'static str {
        "already loaded"
    }

    fn lock(&self) {}
}

async fn non_blocking_lookalikes() {
    let reader = InMemoryReader;
    let _value = reader.read();
    reader.lock();
}

fn synchronous_blocking_code_is_outside_the_lint_scope() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

fn main() {}
