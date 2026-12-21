#![allow(dead_code)]

use std::future::Future;

async fn blocking_async() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

async fn awaits_blocking_async() {
    blocking_async().await;
}

async fn awaits_two_levels() {
    awaits_blocking_async().await;
}

async fn awaits_stored_future() {
    let future = blocking_async();
    future.await;
}

fn returns_blocking_future() -> impl Future<Output = ()> {
    blocking_async()
}

async fn awaits_returned_future() {
    returns_blocking_future().await;
}

struct Worker;

impl Worker {
    async fn blocking_method(&self) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

async fn awaits_blocking_method(worker: &Worker) {
    worker.blocking_method().await;
}

async fn non_blocking_async() {}

async fn awaits_non_blocking_async() {
    non_blocking_async().await;
}

// Only Tokio's task spawners run a future as a separate task, not a lookalike.
mod tokio {
    pub fn spawn<F: std::future::Future>(_future: F) {}
}

async fn passes_future_to_local_tokio_spawn() {
    tokio::spawn(blocking_async());
}

async fn passes_async_block_awaiting_blocking_async() {
    tokio::spawn(async {
        blocking_async().await;
    });
}

fn main() {}
