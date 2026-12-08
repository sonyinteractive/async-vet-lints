#![allow(dead_code)]

async fn delegates_blocking_work() {
    let _task = tokio::task::spawn_blocking(|| std::fs::read("settings.toml"));

    let _contents = tokio::task::block_in_place(|| std::fs::read("settings.toml"));
}

async fn uses_async_mutex(mutex: &tokio::sync::Mutex<usize>) {
    let _guard = mutex.lock().await;
}

async fn uses_async_process(command: &mut tokio::process::Command) {
    let _output = command.output().await;
    let _status = command.status().await;
    let _child = command.spawn();
}

fn main() {}
