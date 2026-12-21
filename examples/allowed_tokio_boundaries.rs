#![allow(dead_code)]

async fn delegates_blocking_work() {
    let _task = tokio::task::spawn_blocking(|| std::fs::read("settings.toml"));

    let _contents = tokio::task::block_in_place(|| std::fs::read("settings.toml"));
}

// The lazy `map` runs where the iterator is consumed, inside `spawn_blocking`.
async fn reads_a_lazy_iterator_on_a_blocking_thread(paths: Vec<String>) {
    let contents = paths.into_iter().map(|path| std::fs::read(&path));
    let _task = tokio::task::spawn_blocking(move || contents.collect::<Vec<_>>());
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
