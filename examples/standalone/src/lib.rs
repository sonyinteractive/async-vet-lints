//! Standalone demo crate for async-vet-lints.
//!
//! This crate intentionally contains blocking std calls and async contexts that reach them, to
//! validate that the lint detects all supported categories (direct and transitive) and that it is
//! robust to `use` imports.

#[allow(dead_code)]
pub fn blocking_calls_fully_qualified() {
    let _ = std::fs::read_to_string("/tmp/async_vet_demo_missing_file");
    let _ = std::fs::read("/tmp/async_vet_demo_missing_file");
    let _ = std::fs::write("/tmp/async_vet_demo_missing_file", b"demo");
    std::thread::sleep(std::time::Duration::from_millis(1));

    let m = std::sync::Mutex::new(0_u32);
    let _guard = m.lock().expect("mutex lock failed");

    let _ = std::process::Command::new("true").status();
}

#[allow(dead_code)]
pub fn blocking_calls_with_use_module() {
    use std::fs;
    let _ = fs::read_to_string("/tmp/async_vet_demo_missing_file");
    let _ = fs::read("/tmp/async_vet_demo_missing_file");
    let _ = fs::write("/tmp/async_vet_demo_missing_file", b"demo");
}

#[allow(dead_code)]
pub fn blocking_calls_with_use_item() {
    use std::fs::read_to_string;
    let _ = read_to_string("/tmp/async_vet_demo_missing_file");
}

#[allow(dead_code)]
pub fn blocking_fs_functions() {
    use std::fs;
    let _ = fs::read_to_string("/tmp/async_vet_demo_missing_file");
    let _ = fs::read("/tmp/async_vet_demo_missing_file");
    let _ = fs::write("/tmp/async_vet_demo_missing_file", b"demo");
    let _ = fs::metadata("/tmp/async_vet_demo_missing_file");
    let _ = fs::read_dir("/tmp");
    let _ = fs::create_dir("/tmp/async_vet_demo_dir");
    let _ = fs::create_dir_all("/tmp/async_vet_demo_dir/sub");
    let _ = fs::remove_file("/tmp/async_vet_demo_missing_file");
    let _ = fs::remove_dir("/tmp/async_vet_demo_dir");
    let _ = fs::remove_dir_all("/tmp/async_vet_demo_dir");
    let _ = fs::rename("/tmp/async_vet_demo_a", "/tmp/async_vet_demo_b");
    let _ = fs::copy("/tmp/async_vet_demo_a", "/tmp/async_vet_demo_b");
}

#[allow(dead_code)]
pub fn blocking_fs_file_open_options() {
    let _ = std::fs::File::open("/tmp/async_vet_demo_missing_file");
    let _ = std::fs::File::create("/tmp/async_vet_demo_file");
    let _ = std::fs::OpenOptions::new()
        .read(true)
        .open("/tmp/async_vet_demo_missing_file");
}

#[allow(dead_code)]
pub fn blocking_thread_sleep() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

#[allow(dead_code)]
pub fn blocking_sync_primitives() {
    let m = std::sync::Mutex::new(0_u32);
    let _g = m.lock().unwrap();

    let rw = std::sync::RwLock::new(0_u32);
    let _r = rw.read().unwrap();
    drop(_r);
    let _w = rw.write().unwrap();

    let pair = (std::sync::Mutex::new(false), std::sync::Condvar::new());
    let (lock, cvar) = (&pair.0, &pair.1);
    let guard = lock.lock().unwrap();
    let _unused = cvar.wait(guard).unwrap();
}

#[allow(dead_code)]
pub fn blocking_process_command_and_wait() {
    let _ = std::process::Command::new("true").spawn();
    let _ = std::process::Command::new("true").status();
    let _ = std::process::Command::new("true").output();

    let mut child = std::process::Command::new("true").spawn().unwrap();
    let _ = child.wait();

    let child2 = std::process::Command::new("true").spawn().unwrap();
    let _ = child2.wait_with_output();
}

#[allow(dead_code)]
pub fn blocking_std_net_connect_accept() {
    let _ = std::net::TcpStream::connect("127.0.0.1:9");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _ = listener.accept();
}

#[allow(dead_code)]
pub fn blocking_std_io_methods_on_file() {
    use std::io::{Read, Write};
    let mut f = std::fs::File::open("/tmp/async_vet_demo_missing_file").unwrap_or_else(|_| {
        std::fs::File::create("/tmp/async_vet_demo_file_for_io").unwrap()
    });

    let mut buf = Vec::new();
    let _ = f.read_to_end(&mut buf);
    let _ = f.write_all(b"demo");
    let _ = f.flush();
}

/// Same as `blocking_std_io_methods_on_file`, but avoids `std::fs::File::open/create` so the demo
/// can prove we detect the blocking `std::io::*` methods themselves.
#[allow(dead_code)]
pub fn blocking_std_io_methods_without_std_fs_open() {
    use std::io::{Read, Write};
    let mut f = tempfile::tempfile().unwrap();

    let mut buf = Vec::new();
    let _ = f.read_to_end(&mut buf);
    let _ = f.write_all(b"demo");
    let _ = f.flush();
}

#[allow(dead_code)]
pub fn blocking_std_io_bufread_methods() {
    use std::io::{BufRead, BufReader};
    let f = std::fs::File::open("/tmp/async_vet_demo_missing_file").unwrap_or_else(|_| {
        std::fs::File::create("/tmp/async_vet_demo_file_for_io").unwrap()
    });
    let mut r = BufReader::new(f);
    let mut line = String::new();
    let _ = r.read_line(&mut line);
}

#[allow(dead_code)]
pub fn blocking_std_io_bufread_methods_without_std_fs_open() {
    use std::io::{BufRead, BufReader};
    let f = tempfile::tempfile().unwrap();
    let mut r = BufReader::new(f);
    let mut line = String::new();
    let _ = r.read_line(&mut line);
}

#[allow(dead_code)]
pub async fn async_context_violation_direct() {
    blocking_calls_fully_qualified();
}

#[allow(dead_code)]
pub fn transitive_blocking_leaf() {
    blocking_calls_with_use_module();
}

#[allow(dead_code)]
pub fn transitive_middle_2() {
    transitive_blocking_leaf();
}

#[allow(dead_code)]
pub fn transitive_middle_1() {
    transitive_middle_2();
}

#[allow(dead_code)]
pub async fn async_context_violation_transitive() {
    transitive_blocking_leaf();
}

#[allow(dead_code)]
pub async fn async_context_violation_transitive_deep() {
    transitive_middle_1();
}

#[allow(dead_code)]
pub async fn async_context_violation_all_categories() {
    blocking_fs_functions();
    blocking_fs_file_open_options();
    blocking_thread_sleep();
    blocking_sync_primitives();
    blocking_process_command_and_wait();
    blocking_std_net_connect_accept();
    blocking_std_io_methods_on_file();
    blocking_std_io_bufread_methods();
}

#[allow(dead_code)]
pub async fn async_context_violation_io_methods() {
    blocking_std_io_methods_without_std_fs_open();
}

#[allow(dead_code)]
pub async fn async_context_violation_bufread_methods() {
    blocking_std_io_bufread_methods_without_std_fs_open();
}

#[allow(dead_code)]
pub async fn allowed_in_spawn_blocking() {
    let _jh = tokio::task::spawn_blocking(|| {
        blocking_calls_with_use_item();
    });
}

