use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// Returns the base config directory, e.g. `~/.config/v2rayr-cli` on Linux,
/// `~/Library/Application Support/v2rayr-cli` on macOS, `%APPDATA%\\v2rayr-cli` on Windows.
pub fn config_dir() -> PathBuf {
    let dir = match std::env::var_os("V2RAYR_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("v2rayr-cli"),
    };
    // Core configs and logs need absolute paths because the core may run elsewhere
    std::path::absolute(&dir).unwrap_or(dir)
}

/// Creates the config directory, readable by the current user only (it holds credentials).
pub fn init() -> Result<()> {
    let dir = config_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("Failed to create {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Replaces a file in one step, so a crash never leaves it half written.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let context = || format!("Failed to write {}", path.display());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(context)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let tmp = PathBuf::from(tmp);

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = options
        .open(&tmp)
        .and_then(|mut file| {
            file.write_all(data)?;
            file.sync_all()
        })
        .and_then(|_| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.with_context(context)
}

/// Returns the bin directory: <config>/bin
pub fn bin_dir() -> PathBuf {
    let dir = config_dir().join("bin");
    std::fs::create_dir_all(&dir).ok();
    dir
}

/// Returns the log directory: <config>/logs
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

/// Path to the PID file of the running core
pub fn pid_file() -> PathBuf {
    config_dir().join("xray.pid")
}

/// Path to the PID file of the TUN helper
pub fn tun_pid_file() -> PathBuf {
    config_dir().join("tun.pid")
}

/// Describes the running connection
pub fn session_file() -> PathBuf {
    config_dir().join("session.json")
}

/// Why the connection is not working, or was lost
pub fn problem_file() -> PathBuf {
    config_dir().join("last_problem.json")
}

/// Path to the PID file of the connection monitor
pub fn monitor_pid_file() -> PathBuf {
    config_dir().join("monitor.pid")
}

/// Modified every few seconds while something shows the state of the connection
pub fn watched_file() -> PathBuf {
    config_dir().join("watched")
}

/// Latest test result of the connection monitor
pub fn health_file() -> PathBuf {
    config_dir().join("health.json")
}

/// Traffic of every server, written by the monitor
pub fn traffic_file() -> PathBuf {
    config_dir().join("traffic.json")
}

/// Modified whenever a new release was looked for
pub fn update_check_file() -> PathBuf {
    config_dir().join("last_update_check")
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
