#![allow(dead_code)]
#![warn(async_vet_std_lock)]

async fn locks_a_standard_mutex(mutex: &std::sync::Mutex<usize>) {
    let _guard = mutex.lock();
}

fn main() {}
