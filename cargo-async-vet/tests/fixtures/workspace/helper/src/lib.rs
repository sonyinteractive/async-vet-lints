pub fn load_settings() -> String {
    std::fs::read_to_string("settings.toml").unwrap_or_default()
}

pub async fn helper_own_finding() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}
