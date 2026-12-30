use std::time::Duration;

pub async fn handle_request() {
    helper::load_settings();
}

pub async fn wait_a_bit() {
    std::thread::sleep(Duration::from_millis(1));
}

#[allow(async_vet_may_block)]
pub async fn allowed() {
    std::thread::sleep(Duration::from_millis(1));
}

#[expect(async_vet_may_block)]
pub async fn expected() {
    std::thread::sleep(Duration::from_millis(1));
}

pub fn not_async() {
    std::thread::sleep(Duration::from_millis(1));
}
