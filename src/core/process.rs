use crate::utils::paths;
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// Find the xray-core binary.
pub fn find_xray_binary(custom_path: Option<&str>) -> Result<PathBuf> {
    // 1. Check custom path from config
    if let Some(path) = custom_path {
        let p = PathBuf::from(path);
        if p.exists() {
            return Ok(p);
        }
    }

    // 2. Check our bin directory
    let bin_path = paths::bin_dir().join("xray");
    if bin_path.exists() {
        return Ok(bin_path);
    }

    // 3. Check $PATH
    if let Ok(output) = std::process::Command::new("which").arg("xray").output() {
        if output.status.success() {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !path.is_empty() {
                return Ok(PathBuf::from(path));
            }
        }
    }

    bail!("Xray-core not found. Install with: v2rayr core install")
}

/// Check if xray-core is currently running by reading PID file.
pub fn get_running_pid() -> Option<u32> {
    let pid_path = paths::pid_file();
    if !pid_path.exists() {
        return None;
    }

    let pid_str = std::fs::read_to_string(&pid_path).ok()?;
    let pid: u32 = pid_str.trim().parse().ok()?;

    if is_xray_process(pid) {
        Some(pid)
    } else {
        // Stale PID file or PID reused by another process, clean up
        let _ = std::fs::remove_file(&pid_path);
        None
    }
}

/// Start xray-core as a background process (CLI mode).
pub fn start_background(config_path: &Path, xray_bin: &Path) -> Result<u32> {
    if let Some(pid) = get_running_pid() {
        bail!("Xray-core is already running (PID: {})", pid);
    }

    // Ensure log directory exists
    std::fs::create_dir_all(paths::log_dir())?;

    let log_file =
        std::fs::File::create(paths::xray_log_file()).context("Failed to create xray log file")?;
    let log_err = log_file.try_clone()?;

    let child = std::process::Command::new(xray_bin)
        .args(["run", "-config"])
        .arg(config_path)
        .env("XRAY_LOCATION_ASSET", paths::bin_dir())
        .stdin(Stdio::null())
        .stdout(log_file)
        .stderr(log_err)
        .spawn()
        .context("Failed to start xray-core")?;

    let pid = child.id();

    // Write PID file
    std::fs::write(paths::pid_file(), pid.to_string()).context("Failed to write PID file")?;

    // Detach - let xray run after CLI exits
    std::mem::forget(child);

    // Brief check that it didn't crash immediately
    std::thread::sleep(std::time::Duration::from_millis(500));
    if !is_process_alive(pid) {
        let _ = std::fs::remove_file(paths::pid_file());
        let log = std::fs::read_to_string(paths::xray_log_file()).unwrap_or_default();
        let last_lines: String = log.lines().rev().take(5).collect::<Vec<_>>().join("\n");
        bail!(
            "Xray-core exited immediately. Last log output:\n{}",
            last_lines
        );
    }

    Ok(pid)
}

/// Stop the background xray-core process.
pub fn stop_background() -> Result<()> {
    let pid_path = paths::pid_file();
    if !pid_path.exists() {
        bail!("No running xray-core found (no PID file)");
    }

    let pid_str = std::fs::read_to_string(&pid_path).context("Failed to read PID file")?;
    let pid: u32 = pid_str.trim().parse().context("Invalid PID")?;

    // Verify this is actually xray before killing
    if !is_xray_process(pid as u32) {
        let _ = std::fs::remove_file(&pid_path);
        bail!(
            "Stale PID file (process {} is not xray-core). Cleaned up.",
            pid
        );
    }

    // Send SIGTERM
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

/// Check if a process with the given PID is alive.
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

/// Check if a process with the given PID is alive AND is an xray process.
/// Guards against PID reuse where a different process inherits the same PID.
fn is_xray_process(pid: u32) -> bool {
    if !is_process_alive(pid) {
        return false;
    }
    is_process_named_xray(pid)
}

#[cfg(target_os = "macos")]
fn is_process_named_xray(pid: u32) -> bool {
    let output = std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output();
    match output {
        Ok(out) => {
            let name = String::from_utf8_lossy(&out.stdout);
            let name = name.trim();
            name == "xray" || name.ends_with("/xray")
        }
        Err(_) => true, // if ps fails, fall back to trusting kill(pid, 0)
    }
}

#[cfg(target_os = "linux")]
fn is_process_named_xray(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{}/comm", pid)) {
        Ok(name) => name.trim() == "xray",
        Err(_) => true, // if /proc read fails, fall back to trusting kill(pid, 0)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn is_process_named_xray(_pid: u32) -> bool {
    true // on other platforms, trust kill(pid, 0)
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

/// Get status info about the running xray-core.
pub struct ProcessStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub config_path: Option<PathBuf>,
}

pub fn get_status() -> ProcessStatus {
    let pid = get_running_pid();
    let config_path = if paths::generated_config_file().exists() {
        Some(paths::generated_config_file())
    } else {
        None
    };

    ProcessStatus {
        running: pid.is_some(),
        pid,
        config_path,
    }
}
