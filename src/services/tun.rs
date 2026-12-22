//! System-wide TUN, provided by a sing-box process on every OS.
//! Creating the network interface needs administrator rights, the core itself does not.

use crate::core::manager;
use crate::utils::{paths, process};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

#[cfg(unix)]
fn is_admin() -> bool {
    // SAFETY: geteuid() cannot fail and touches no memory
    unsafe { libc::geteuid() == 0 }
}

#[cfg(windows)]
fn is_admin() -> bool {
    // Only succeeds in an elevated session
    Command::new("net")
        .arg("session")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Whether starting or stopping TUN would prompt for a sudo password right now.
pub fn needs_password() -> bool {
    cfg!(unix)
        && !is_admin()
        && !Command::new("sudo")
            .args(["-n", "true"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
}

/// Asks for the sudo password if needed. Must not be called while the TUI owns the terminal.
pub fn ensure_authorized() -> Result<()> {
    if is_admin() {
        return Ok(());
    }
    if cfg!(windows) {
        bail!(
            "TUN mode needs administrator rights. Start the terminal with 'Run as administrator'"
        );
    }
    if needs_password() {
        println!("TUN mode needs administrator rights to create a network interface.");
        let status = Command::new("sudo")
            .arg("-v")
            .status()
            .context("TUN mode needs root and sudo is not available")?;
        if !status.success() {
            bail!("TUN mode needs administrator rights");
        }
    }
    Ok(())
}

pub fn is_running() -> bool {
    paths::tun_pid_file().exists() && process::running(&paths::tun_pid_file()).is_some()
}

pub fn start(singbox: &Path, config: &Value) -> Result<()> {
    let config_path = paths::config_dir().join("tun_config.json");
    manager::write_config(&config_path, config)?;

    let log_path = paths::log_dir().join("tun-start.log");
    let log = std::fs::File::create(&log_path)?;
    let mut command = if is_admin() {
        Command::new(singbox)
    } else {
        let mut sudo = Command::new("sudo");
        sudo.arg("-n").arg(singbox);
        sudo
    };
    let program = command.get_program().to_owned();
    command
        .args(["--disable-color", "run", "-c"])
        .arg(&config_path)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    process::detach(&mut command);
    let mut child = command.spawn().context("Failed to start the TUN process")?;
    process::write_pid_file(
        &paths::tun_pid_file(),
        "tun",
        child.id(),
        Path::new(&program),
    )?;

    // sing-box sets up the interface and routes right after launch, or exits
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(50));
        if child.try_wait()?.is_some() {
            let _ = std::fs::remove_file(paths::tun_pid_file());
            bail!("{}", manager::failure_reason(&log_path));
        }
    }
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub fn stop() -> Result<bool> {
    if !is_running() {
        return Ok(false);
    }
    process::stop(&paths::tun_pid_file()).context("Failed to stop TUN mode")
}
