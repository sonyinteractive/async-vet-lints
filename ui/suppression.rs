#![allow(dead_code)]

fn blocking_helper() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

#[allow(async_vet_may_block)] // Reviewed: runs before the executor starts.
async fn allowed_direct_call() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

#[allow(async_vet_may_block)]
async fn allowed_transitive_call() {
    blocking_helper();
}

#[expect(async_vet_may_block)]
async fn expected_direct_call() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

fn allowed_async_block() {
    #[allow(async_vet_may_block)]
    let _future = async {
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
}

mod reviewed {
    #![allow(async_vet_may_block)]

    pub async fn allowed_by_the_module() {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

async fn still_reported() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

fn main() {}
