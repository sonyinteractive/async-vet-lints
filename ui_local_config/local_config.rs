// rustc-env:CARGO_MANIFEST_DIR={{src-base}}

#![allow(dead_code)]

mod legacy {
    pub fn qualified_call() {}
    pub fn unqualified_call() {}
    pub fn flush() {}
    pub fn autoflush() {}
}

struct Port;

impl Port {
    fn read(&self) -> u8 {
        0
    }
}

async fn uses_crate_qualified_function() {
    legacy::qualified_call();
}

async fn uses_module_qualified_function() {
    legacy::unqualified_call();
}

async fn uses_last_segment_function() {
    legacy::flush();
}

async fn ignores_partial_segment_match() {
    legacy::autoflush();
}

async fn uses_crate_qualified_type(port: &Port) -> u8 {
    port.read()
}

async fn uses_a_lock_configured_as_blocking(mutex: &std::sync::Mutex<u8>) {
    let _guard = mutex.lock();
}

fn main() {}
