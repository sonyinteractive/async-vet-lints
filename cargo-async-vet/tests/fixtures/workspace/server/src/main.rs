fn main() {
    let _ = server::handle_request();
}

#[allow(dead_code)]
async fn from_main() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}
