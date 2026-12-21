#![allow(dead_code)]

use std::future::Future;
use tracing::Instrument;

async fn blocking_task() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

async fn blocking_load() -> u8 {
    std::thread::sleep(std::time::Duration::from_millis(1));
    0
}

async fn worker(_input: u8) {}

trait Adapter: Future + Sized {
    fn adapt(self) -> Self {
        self
    }
}

impl<F: Future> Adapter for F {}

// The spawned futures run as separate tasks, so only `blocking_task` itself is reported.
async fn spawns_blocking_tasks(
    runtime: &tokio::runtime::Runtime,
    handle: &tokio::runtime::Handle,
    tasks: &mut tokio::task::JoinSet<()>,
) {
    let _task = tokio::spawn(blocking_task());
    let _task = tokio::task::spawn(blocking_task());
    let _task = tokio::task::spawn_local(blocking_task());
    let _task = runtime.spawn(blocking_task());
    let _task = handle.spawn(blocking_task());
    tasks.spawn(blocking_task());
    let _task = tokio::spawn(blocking_task().instrument(tracing::info_span!("blocking")));
    let _task = tokio::spawn(blocking_task().in_current_span());
}

// An adapter other than `tracing`'s might poll the future before it is spawned.
async fn spawns_through_unknown_adapter() {
    let _task = tokio::spawn(blocking_task().adapt());
}

// The awaited argument runs in the caller before the task is spawned.
async fn awaits_before_spawning() {
    let _task = tokio::spawn(worker(blocking_load().await));
}

fn main() {}
