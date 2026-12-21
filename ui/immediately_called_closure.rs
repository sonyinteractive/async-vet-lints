#![allow(dead_code)]

// A closure called where it is written runs in the caller, like a block.

async fn reads_in_a_called_closure() {
    let _contents = (|| std::fs::read_to_string("settings.toml"))();
}

fn write_atomically() -> std::io::Result<()> {
    (|| -> std::io::Result<()> {
        std::fs::write("state.tmp", b"{}")?;
        std::fs::rename("state.tmp", "state.json")
    })()
}

async fn saves_through_a_helper() {
    let _ = write_atomically();
}

// `Option`, `Result`, and `Iterator` methods call the closure in the caller.
async fn reads_in_option_map(path: Option<&str>) {
    let _contents = path.map(|path| std::fs::read_to_string(path));
}

async fn opens_in_result_and_then(path: std::io::Result<String>) {
    let _file = path.and_then(|path| std::fs::File::open(path));
}

// A lazy adapter calls the closure when the iterator is consumed where it is written.
async fn reads_in_filter_map(paths: &[&str]) {
    let _contents: Vec<Vec<u8>> = paths
        .iter()
        .filter_map(|path| std::fs::read(path).ok())
        .collect();
}

async fn reads_in_a_for_loop(paths: &[&str]) {
    for _contents in paths.iter().map(|path| std::fs::read(path)) {}
}

async fn reads_through_enumerate(paths: &[&str]) {
    let _count = paths
        .iter()
        .map(|path| std::fs::read(path))
        .enumerate()
        .count();
}

// The iterator may be consumed elsewhere, such as in `spawn_blocking`.
async fn builds_a_lazy_iterator(paths: &[&str]) {
    let _contents = paths.iter().map(|path| std::fs::read(path));
}

fn keep<F: FnOnce()>(callback: F) -> Box<dyn FnOnce()>
where
    F: 'static,
{
    Box::new(callback)
}

// Another function may store the closure instead of calling it.
async fn passes_a_closure_to_another_function() {
    let _callback = keep(|| {
        let _ = std::fs::remove_file("state.json");
    });
}

// A closure that is only built does not run here.
async fn builds_a_closure_without_calling_it() {
    let _read = || std::fs::read_to_string("settings.toml");
}

// Calling an async closure only builds its future. Its body is an async context of its own.
async fn calls_an_async_closure() {
    let _future = (async || std::thread::sleep(std::time::Duration::from_millis(1)))();
}

fn main() {}
