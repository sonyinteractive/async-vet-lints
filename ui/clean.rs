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

// `async_vet_std_lock` is allowed by default.
async fn locks_a_standard_mutex(mutex: &std::sync::Mutex<usize>) {
    let _guard = mutex.lock();
}

fn synchronous_blocking_code_is_outside_the_lint_scope() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

fn main() {}
