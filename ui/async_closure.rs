#![allow(dead_code)]

fn defines_a_blocking_async_closure() {
    let _operation = async || {
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
}

fn main() {}
