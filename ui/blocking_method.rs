#![allow(dead_code)]

async fn locks_a_standard_mutex(mutex: &std::sync::Mutex<usize>) {
    let _guard = mutex.lock();
}

fn main() {}
