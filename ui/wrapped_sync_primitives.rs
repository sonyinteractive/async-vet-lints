#![allow(dead_code)]
#![warn(async_vet_std_lock)]

// Locks and receivers are found by the resolved method, not by the type written before the call, so
// primitives behind `Arc`, `LazyLock`, or `Box` are reported like direct receivers.

use std::sync::{Arc, LazyLock, Mutex, RwLock, mpsc};

static SHARED: LazyLock<Mutex<u32>> = LazyLock::new(|| Mutex::new(0));

async fn locks_an_arc_mutex(state: Arc<Mutex<u32>>) {
    let _guard = state.lock();
}

async fn reads_an_arc_rwlock(state: Arc<RwLock<u32>>) {
    let _guard = state.read();
}

async fn writes_an_arc_rwlock(state: Arc<RwLock<u32>>) {
    let _guard = state.write();
}

async fn locks_a_lazy_lock() {
    let _guard = SHARED.lock();
}

async fn locks_with_an_associated_function_call(state: &Arc<Mutex<u32>>) {
    let _guard = Mutex::lock(state);
}

async fn receives_from_a_boxed_receiver(rx: Box<mpsc::Receiver<u32>>) {
    let _value = rx.recv();
}

fn bump_shared_counter() {
    *SHARED.lock().unwrap() += 1;
}

async fn bumps_through_a_helper() {
    bump_shared_counter();
}

fn main() {}
