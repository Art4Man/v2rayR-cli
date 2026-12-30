//! System-wide TUN, provided by a sing-box process on every OS.
//! Creating the network interface needs administrator rights, the core itself does not.

use crate::core::manager;
use crate::utils::{paths, process};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::net::{Ipv4Addr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// This computer's own address in the tunnel
pub const ADDRESS: Ipv4Addr = Ipv4Addr::new(172, 18, 0, 1);
/// sing-box sets up the interface and routes right after launch, or exits
const START_TIME: Duration = Duration::from_millis(1500);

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
    authorize("TUN mode needs administrator rights")
}

pub fn authorize(reason: &str) -> Result<()> {
    if is_admin() {
        return Ok(());
    }
    if cfg!(windows) {
        bail!("{}. Start the terminal with 'Run as administrator'", reason);
    }
    if needs_password() {
        println!("{}.", reason);
        let status = Command::new("sudo")
            .arg("-v")
            .status()
            .with_context(|| format!("{}, but sudo is not available", reason))?;
        if !status.success() {
            bail!("{}", reason);
        }
    }
    Ok(())
}

pub fn is_running() -> bool {
    paths::tun_pid_file().exists() && process::running(&paths::tun_pid_file()).is_some()
}

/// A TUN process that was just launched.
pub struct Launch {
    at: Instant,
    log: PathBuf,
    /// Its other end is gone when the process is
    alive: Receiver<()>,
}

/// Returns once programs use the tunnel. The core must not start before: in the moment when the
/// tunnel opens, sing-box does not see yet which program sends something. It would take the
/// core's connection to the server for one of the others, and hand it back to the core.
pub fn start(singbox: &Path, config: &Value) -> Result<Launch> {
    let config_path = paths::config_dir().join("tun_config.json");
    manager::write_config(&config_path, config)?;

    let log = paths::log_dir().join("tun-start.log");
    std::fs::create_dir_all(paths::log_dir())?;
    let output = std::fs::File::create(&log)?;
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
        .stdout(output.try_clone()?)
        .stderr(output);
    process::detach(&mut command);
    let mut child = command.spawn().context("Failed to start the TUN process")?;
    process::write_pid_file(
        &paths::tun_pid_file(),
        "tun",
        child.id(),
        Path::new(&program),
    )?;

    let (end, alive) = channel();
    std::thread::spawn(move || {
        let _ = child.wait();
        drop(end);
    });
    let launch = Launch {
        at: Instant::now(),
        log,
        alive,
    };
    while !is_open() && launch.at.elapsed() < START_TIME {
        launch.watch(Duration::from_millis(10))?;
    }
    // Then sing-box sees programs after 5 ms, on a busy computer after 30 ms
    launch.watch(Duration::from_millis(50))?;
    Ok(launch)
}

impl Launch {
    /// Fails when the process ends within `time`.
    fn watch(&self, time: Duration) -> Result<()> {
        if self.alive.recv_timeout(time) == Err(RecvTimeoutError::Timeout) {
            return Ok(());
        }
        let _ = std::fs::remove_file(paths::tun_pid_file());
        bail!("{}", manager::failure_reason(&self.log))
    }

    /// Fails when TUN does not stay.
    pub fn finish(self) -> Result<()> {
        self.watch(START_TIME.saturating_sub(self.at.elapsed()))
    }
}

/// Whether the system sends what programs send into the tunnel.
fn is_open() -> bool {
    let route = || {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        // Sends nothing, but picks the address to send from
        socket.connect("192.0.2.1:9")?;
        socket.local_addr()
    };
    route().is_ok_and(|from| from.ip() == ADDRESS)
}

pub fn stop() -> Result<bool> {
    if !is_running() {
        return Ok(false);
    }
    process::stop(&paths::tun_pid_file()).context("Failed to stop TUN mode")
}
