#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::{Handle, Runtime};
use tokio::sync::{Mutex, RwLock, Semaphore, broadcast, mpsc, oneshot};

fn enter_current_runtime() {
    Handle::current().block_on(async {});
}

async fn calls_handle_block_on() {
    enter_current_runtime();
}

fn run_on(runtime: &Runtime) {
    runtime.block_on(async {});
}

async fn calls_runtime_block_on(runtime: &Runtime) {
    run_on(runtime);
}

async fn calls_local_set_block_on(runtime: &Runtime, set: &tokio::task::LocalSet) {
    set.block_on(runtime, async {});
}

// Four distinct sinks: three are shown and the rest is counted.
async fn uses_blocking_sync_methods(mutex: &Mutex<u8>, lock: &RwLock<u8>, permits: &Semaphore) {
    let _guard = mutex.blocking_lock();
    let _read = lock.blocking_read();
    let _write = lock.blocking_write();
    let _permit = permits.blocking_acquire();
}

async fn uses_an_owned_lock(mutex: Arc<Mutex<u8>>) {
    let _guard = mutex.blocking_lock_owned();
}

async fn uses_blocking_channels(
    tx: &mpsc::Sender<u8>,
    rx: &mut mpsc::Receiver<u8>,
    unbounded: &mut mpsc::UnboundedReceiver<u8>,
) {
    let _ = tx.blocking_send(1);
    let _ = rx.blocking_recv();
    let _ = unbounded.blocking_recv();
}

async fn uses_blocking_receivers(
    once: oneshot::Receiver<u8>,
    events: &mut broadcast::Receiver<u8>,
) {
    let _ = once.blocking_recv();
    let _ = events.blocking_recv();
}

fn shut_down(runtime: Runtime) {
    runtime.shutdown_timeout(Duration::from_secs(1));
}

async fn waits_for_runtime_shutdown(runtime: Runtime) {
    shut_down(runtime);
}

// A zero timeout returns before Tokio checks the context, and a background shutdown never waits.
async fn shuts_down_without_waiting(
    first: Runtime,
    second: Runtime,
    third: Runtime,
    fourth: Runtime,
) {
    first.shutdown_timeout(Duration::ZERO);
    second.shutdown_timeout(Duration::from_secs(0));
    third.shutdown_background();
    Runtime::shutdown_timeout(fourth, Duration::from_secs_f64(0.0));
}

mod time {
    pub struct Duration;

    impl Duration {
        pub const ZERO: std::time::Duration = std::time::Duration::from_secs(1);
    }
}

// Only the standard library's `Duration::ZERO` is zero.
async fn shuts_down_with_a_local_zero(runtime: Runtime) {
    runtime.shutdown_timeout(time::Duration::ZERO);
}

async fn panics_when_polled(mutex: &Mutex<u8>) {
    let _guard = mutex.blocking_lock();
}

// The future is built but never polled.
async fn builds_a_future_without_polling_it(mutex: &Mutex<u8>) {
    let _future = panics_when_polled(mutex);
}

// A direct blocking call does not hide a panic further down.
async fn blocks_and_panics() {
    std::thread::sleep(Duration::from_millis(1));
    enter_current_runtime();
}

async fn work() {}

// `block_on` panics only inside a runtime, and each of these calls it only without one.
async fn blocks_on_only_without_a_runtime(runtime: &Runtime) {
    if Handle::try_current().is_ok() {
        work().await
    } else {
        runtime.block_on(work())
    }
}

async fn blocks_on_when_try_current_fails(runtime: &Runtime) {
    if Handle::try_current().is_err() {
        runtime.block_on(work());
    }
    if !Handle::try_current().is_ok() {
        runtime.block_on(work());
    }
}

async fn blocks_on_in_the_else_of_if_let(runtime: &Runtime) {
    if let Ok(handle) = Handle::try_current() {
        handle.spawn(work());
    } else {
        runtime.block_on(work());
    }
}

// An `.await` in an async block runs on the runtime that polls the block, not here.
async fn blocks_on_an_async_block_without_a_runtime(runtime: &Runtime) {
    if Handle::try_current().is_err() {
        runtime.block_on(async { work().await });
    }
}

async fn blocks_on_in_the_err_arm(runtime: &Runtime) {
    match Handle::try_current() {
        Ok(_) => work().await,
        Err(_) => runtime.block_on(work()),
    }
    match Handle::try_current() {
        Ok(_) => {}
        _ => runtime.block_on(work()),
    }
}

// The branch where a runtime was found.
async fn blocks_on_with_a_runtime(runtime: &Runtime) {
    if Handle::try_current().is_ok() {
        runtime.block_on(work());
    }
}

// After the branches join, a runtime may be present.
async fn blocks_on_after_the_check(runtime: &Runtime) {
    if Handle::try_current().is_err() {
        work().await;
    }
    runtime.block_on(work());
}

// An `.await` can resume the future on a runtime, so a branch that awaits is not exempt.
async fn blocks_on_after_an_await(runtime: &Runtime) {
    if Handle::try_current().is_err() {
        work().await;
        runtime.block_on(work());
    }
}

async fn blocks_on_after_an_await_in_its_argument(runtime: &Runtime) {
    if Handle::try_current().is_err() {
        runtime.block_on({
            work().await;
            work()
        });
    }
}

async fn blocks_on_after_an_await_in_the_guard(runtime: &Runtime) {
    match Handle::try_current() {
        Err(_)
            if {
                work().await;
                true
            } =>
        {
            runtime.block_on(work())
        }
        _ => {}
    }
}

// A guard that awaits and fails falls through to the next arm.
async fn blocks_on_after_a_guard_falls_through(runtime: &Runtime) {
    match Handle::try_current() {
        Err(_)
            if {
                work().await;
                false
            } => {}
        Err(_) => runtime.block_on(work()),
        _ => {}
    }
}

async fn blocks_on_again_after_an_await(runtime: &Runtime) {
    if Handle::try_current().is_err() {
        loop {
            runtime.block_on(work());
            work().await;
        }
    }
}

// The check covers only this function's own calls, not the functions it calls.
async fn blocks_on_through_a_helper(runtime: &Runtime) {
    if Handle::try_current().is_err() {
        run_on(runtime);
    }
}

// The async block runs on `runtime`, where `Handle::block_on` panics.
async fn blocks_on_inside_the_runtime_it_starts(runtime: &Runtime) {
    if Handle::try_current().is_err() {
        runtime.block_on(async {
            Handle::current().block_on(work());
        });
    }
}

mod not_tokio {
    pub struct Handle;

    impl Handle {
        pub fn try_current() -> Result<(), ()> {
            Ok(())
        }
    }
}

// Only Tokio's `try_current` tells whether a runtime is present.
async fn blocks_on_after_another_check(runtime: &Runtime) {
    if not_tokio::Handle::try_current().is_err() {
        runtime.block_on(work());
    }
}

mod agents {
    pub fn run() {
        tokio::runtime::Handle::current().block_on(async {});
    }
}

mod doctor {
    pub fn run() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {});
    }
}

// Each command panics on its own path, so both are shown.
#[tokio::main]
async fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("agents") => agents::run(),
        Some("doctor") => doctor::run(),
        _ => {}
    }
}
