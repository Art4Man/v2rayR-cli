use std::path::PathBuf;

/// Returns the base config directory: ~/.config/v2rayr-cli/
pub fn config_dir() -> PathBuf {
    let dir = if let Ok(override_dir) = std::env::var("V2RAYR_CONFIG_DIR") {
        PathBuf::from(override_dir)
    } else {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("v2rayr-cli")
    };
    std::fs::create_dir_all(&dir).ok();
    dir
}

/// Returns the bin directory: ~/.config/v2rayr-cli/bin/
pub fn bin_dir() -> PathBuf {
    let dir = config_dir().join("bin");
    std::fs::create_dir_all(&dir).ok();
    dir
}

/// Returns the log directory: ~/.config/v2rayr-cli/logs/
pub fn log_dir() -> PathBuf {
    let dir = config_dir().join("logs");
    std::fs::create_dir_all(&dir).ok();
    dir
}

/// Path to the servers database file
pub fn servers_file() -> PathBuf {
    config_dir().join("servers.json")
}

/// Path to the subscriptions file
pub fn subscriptions_file() -> PathBuf {
    config_dir().join("subscriptions.json")
}

/// Path to the app config file
pub fn config_file() -> PathBuf {
    config_dir().join("config.json")
}

/// Path to the routing rulesets file
pub fn routing_file() -> PathBuf {
    config_dir().join("routing_rulesets.json")
}

/// Path to the generated xray config
pub fn generated_config_file() -> PathBuf {
    config_dir().join("generated_config.json")
}

/// Path to the xray PID file
pub fn pid_file() -> PathBuf {
    config_dir().join("xray.pid")
}

/// Path to the xray log file
pub fn xray_log_file() -> PathBuf {
    log_dir().join("xray.log")
}

/// Path to the xray-core / sing-box access log (per-connection entries)
pub fn access_log_file() -> PathBuf {
    log_dir().join("access.log")
}

/// Path to the application event log (JSON Lines)
pub fn app_log_file() -> PathBuf {
    log_dir().join("app.log")
}
