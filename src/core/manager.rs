use crate::core::{config_gen, process};
use crate::models::app_config::AppConfig;
use crate::models::profile::{CoreType, ProfileItem};
use crate::utils::paths;
use anyhow::{bail, Context, Result};
use std::path::PathBuf;
use std::process::Stdio;

/// Find the binary for a given core type.
pub fn find_binary(core_type: CoreType, config: &AppConfig) -> Result<PathBuf> {
    match core_type {
        CoreType::Xray => process::find_xray_binary(config.core.xray_path.as_deref()),
        CoreType::Singbox => find_singbox_binary(config.core.singbox_path.as_deref()),
        CoreType::Mihomo => {
            bail!("Mihomo core is not yet supported")
        }
    }
}

/// Find the sing-box binary: custom path → bin dir → $PATH.
fn find_singbox_binary(custom_path: Option<&str>) -> Result<PathBuf> {
    if let Some(path) = custom_path {
        let p = PathBuf::from(path);
        if p.exists() {
            return Ok(p);
        }
    }

    let bin_path = paths::bin_dir().join("sing-box");
    if bin_path.exists() {
        return Ok(bin_path);
    }

    if let Ok(output) = std::process::Command::new("which").arg("sing-box").output() {
        if output.status.success() {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !path.is_empty() {
                return Ok(PathBuf::from(path));
            }
        }
    }

    bail!("sing-box not found. Install with: v2rayr core install-singbox")
}

/// Generate the config file for the given core, returning its path.
/// Checks raw config first, then dispatches to the appropriate generator.
pub fn generate_config(
    profile: &ProfileItem,
    config: &AppConfig,
    core_type: CoreType,
) -> Result<PathBuf> {
    // Check for raw config first
    if let Some(raw) = profile.raw_config(core_type) {
        let filename = match core_type {
            CoreType::Xray => "generated_config.json",
            CoreType::Singbox => "singbox_config.json",
            CoreType::Mihomo => "mihomo_config.yaml",
        };
        let path = paths::config_dir().join(filename);
        let json = serde_json::to_string_pretty(raw)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, json).context("Failed to write raw config")?;
        return Ok(path);
    }

    match core_type {
        CoreType::Xray => config_gen::generate_and_write(profile, config),
        CoreType::Singbox => {
            let singbox_config = crate::core::singbox_config_gen::generate(profile, config)?;
            let path = paths::config_dir().join("singbox_config.json");
            let json = serde_json::to_string_pretty(&singbox_config)?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, json).context("Failed to write sing-box config")?;
            Ok(path)
        }
        CoreType::Mihomo => {
            bail!("Mihomo config generation is not yet supported")
        }
    }
}

/// Start a core process. Stops any existing core first.
/// Returns (core_type, pid).
pub fn start(
    profile: &ProfileItem,
    config: &AppConfig,
    core_type: CoreType,
) -> Result<(CoreType, u32)> {
    // Stop existing process if running
    if get_running_core().is_some() {
        stop()?;
    }

    let config_path = generate_config(profile, config, core_type)?;
    let binary = find_binary(core_type, config)?;

    std::fs::create_dir_all(paths::log_dir())?;

    // Truncate access.log for a fresh session; append to xray.log to accumulate errors
    std::fs::File::create(paths::access_log_file()).context("Failed to truncate access log")?;
    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths::xray_log_file())
        .context("Failed to open xray log file")?;
    let log_err = log_file.try_clone()?;

    let child = match core_type {
        CoreType::Xray => std::process::Command::new(&binary)
            .args(["run", "-config"])
            .arg(&config_path)
            .env("XRAY_LOCATION_ASSET", paths::bin_dir())
            .stdin(Stdio::null())
            .stdout(log_file)
            .stderr(log_err)
            .spawn()
            .context("Failed to start xray-core")?,
        CoreType::Singbox => std::process::Command::new(&binary)
            .args(["run", "-c"])
            .arg(&config_path)
            .stdin(Stdio::null())
            .stdout(log_file)
            .stderr(log_err)
            .spawn()
            .context("Failed to start sing-box")?,
        CoreType::Mihomo => {
            bail!("Mihomo core is not yet supported")
        }
    };

    let pid = child.id();

    // Write PID file with core type prefix
    let pid_content = format!("{}:{}", core_type_to_prefix(core_type), pid);
    std::fs::write(paths::pid_file(), &pid_content).context("Failed to write PID file")?;

    std::mem::forget(child);

    // Brief check that it didn't crash immediately
    std::thread::sleep(std::time::Duration::from_millis(500));
    if !is_process_alive(pid) {
        let _ = std::fs::remove_file(paths::pid_file());
        let log = std::fs::read_to_string(paths::xray_log_file()).unwrap_or_default();
        let last_lines: String = log.lines().rev().take(5).collect::<Vec<_>>().join("\n");
        bail!(
            "{} exited immediately. Last log output:\n{}",
            core_type,
            last_lines
        );
    }

    crate::services::app_logger::info(
        "core_start",
        &format!("{} started (PID {})", core_type, pid),
    );

    Ok((core_type, pid))
}

/// Stop the currently running core process.
pub fn stop() -> Result<()> {
    let pid_path = paths::pid_file();
    if !pid_path.exists() {
        bail!("No running core found (no PID file)");
    }

    let content = std::fs::read_to_string(&pid_path).context("Failed to read PID file")?;
    let (stopped_core, pid) = parse_pid_file(&content)?;

    if !is_process_alive(pid) {
        let _ = std::fs::remove_file(&pid_path);
        return Ok(());
    }

    // Verify this is actually the core process before killing (guards against PID reuse)
    if !is_process_named_core(pid, stopped_core) {
        let _ = std::fs::remove_file(&pid_path);
        bail!(
            "Stale PID file (process {} is not {}). Cleaned up.",
            pid,
            stopped_core
        );
    }

    crate::services::app_logger::info(
        "core_stop",
        &format!("{} stopped (PID {})", stopped_core, pid),
    );

    send_terminate(pid);

    // Wait up to 3 seconds
    for _ in 0..30 {
        if !is_process_alive(pid) {
            let _ = std::fs::remove_file(&pid_path);
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    send_kill(pid);
    std::thread::sleep(std::time::Duration::from_millis(100));
    let _ = std::fs::remove_file(&pid_path);

    Ok(())
}

/// Get the currently running core type and PID.
pub fn get_running_core() -> Option<(CoreType, u32)> {
    let pid_path = paths::pid_file();
    if !pid_path.exists() {
        return None;
    }

    let content = std::fs::read_to_string(&pid_path).ok()?;
    let (core_type, pid) = parse_pid_file(&content).ok()?;

    if is_process_alive(pid) && is_process_named_core(pid, core_type) {
        Some((core_type, pid))
    } else {
        let _ = std::fs::remove_file(&pid_path);
        None
    }
}

fn core_type_to_prefix(ct: CoreType) -> &'static str {
    match ct {
        CoreType::Xray => "xray",
        CoreType::Singbox => "singbox",
        CoreType::Mihomo => "mihomo",
    }
}

fn prefix_to_core_type(prefix: &str) -> CoreType {
    match prefix {
        "singbox" => CoreType::Singbox,
        "mihomo" => CoreType::Mihomo,
        _ => CoreType::Xray,
    }
}

/// Parse PID file content. Supports both "core:pid" and plain "pid" (backward compat).
fn parse_pid_file(content: &str) -> Result<(CoreType, u32)> {
    let content = content.trim();
    if let Some((prefix, pid_str)) = content.split_once(':') {
        let pid: u32 = pid_str.parse().context("Invalid PID")?;
        Ok((prefix_to_core_type(prefix), pid))
    } else {
        // Backward compatible: plain number = xray
        let pid: u32 = content.parse().context("Invalid PID")?;
        Ok((CoreType::Xray, pid))
    }
}

fn is_process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }

    #[cfg(windows)]
    {
        std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                &format!(
                    "$p=Get-Process -Id {} -ErrorAction SilentlyContinue; if ($p) {{ exit 0 }} else {{ exit 1 }}",
                    pid
                ),
            ])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

/// Check that the process with this PID actually runs the expected core binary.
/// Guards against PID reuse where an unrelated process inherits the same PID.
#[cfg(target_os = "macos")]
fn is_process_named_core(pid: u32, core_type: CoreType) -> bool {
    let expected = core_binary_name(core_type);
    let output = std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output();
    match output {
        Ok(out) => {
            let name = String::from_utf8_lossy(&out.stdout);
            let name = name.trim();
            name == expected || name.ends_with(&format!("/{}", expected))
        }
        Err(_) => true, // if ps fails, fall back to trusting kill(pid, 0)
    }
}

#[cfg(target_os = "linux")]
fn is_process_named_core(pid: u32, core_type: CoreType) -> bool {
    match std::fs::read_to_string(format!("/proc/{}/comm", pid)) {
        Ok(name) => name.trim() == core_binary_name(core_type),
        Err(_) => true, // if /proc read fails, fall back to trusting kill(pid, 0)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn is_process_named_core(_pid: u32, _core_type: CoreType) -> bool {
    true // on other platforms, trust the liveness check alone
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn core_binary_name(ct: CoreType) -> &'static str {
    match ct {
        CoreType::Xray => "xray",
        CoreType::Singbox => "sing-box",
        CoreType::Mihomo => "mihomo",
    }
}

fn send_terminate(pid: u32) {
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }

    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string()])
            .output();
    }
}

fn send_kill(pid: u32) {
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as i32, libc::SIGKILL);
    }

    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .output();
    }
}
