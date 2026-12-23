//! Tells whether the connection really works, not just whether the core is running.

use crate::core::manager;
use crate::core::session::SessionInfo;
use crate::models::app_config::PingConfig;
use crate::services::{app_logger, notify, self_update, speed_test, storage, tun};
use crate::utils::{paths, process};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Sends a request through the connection. Returns the delay in ms, or `None` when a
/// request would say nothing: in direct mode, or with a raw config of unknown ports.
pub async fn check(session: &SessionInfo, ping: &PingConfig) -> Result<Option<u32>> {
    let Some(port) = session.socks_port.filter(|_| session.can_check) else {
        return Ok(None);
    };
    speed_test::http_ping(port, ping.effective_url(), ping.http_ping_timeout_secs)
        .await
        .map(Some)
        .context("The server does not answer")
}

const TICK: Duration = Duration::from_secs(3);
const CHECK_INTERVAL: Duration = Duration::from_secs(30);
/// Used while the server does not answer
const RETRY_INTERVAL: Duration = Duration::from_secs(5);
/// A single failed request is common, for example right after the computer wakes up.
const FAILURES_UNTIL_DOWN: u32 = 3;
const RESTART_DELAYS: [u64; 3] = [0, 2, 10];
/// A core that ran this long is not considered to be crashing in a loop.
const STABLE_AFTER: Duration = Duration::from_secs(60);

/// Latest result of the monitor, for programs that only want to look.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Health {
    /// `None` while the server is failing
    pub delay_ms: Option<u32>,
    /// Unix time in seconds
    pub checked_at: i64,
}

impl Health {
    pub fn load() -> Option<Self> {
        serde_json::from_slice(&std::fs::read(paths::health_file()).ok()?).ok()
    }

    fn save(delay_ms: Option<u32>) {
        let health = Self {
            delay_ms,
            checked_at: chrono::Utc::now().timestamp(),
        };
        let json = serde_json::to_vec(&health).unwrap_or_default();
        if let Err(e) = paths::write_atomic(&paths::health_file(), &json) {
            app_logger::warn("monitor", &format!("{:#}", e));
        }
    }
}

#[derive(Debug, PartialEq)]
enum Change {
    Works,
    Down,
    Back,
}

/// Turns single test results into the changes worth telling the user.
#[derive(Default)]
struct Tracker {
    up: Option<bool>,
    failures: u32,
}

impl Tracker {
    fn record(&mut self, answered: bool) -> Option<Change> {
        if answered {
            self.failures = 0;
            return match self.up.replace(true) {
                None => Some(Change::Works),
                Some(false) => Some(Change::Back),
                Some(true) => None,
            };
        }
        self.failures += 1;
        if self.failures < FAILURES_UNTIL_DOWN || self.up == Some(false) {
            return None;
        }
        self.up = Some(false);
        Some(Change::Down)
    }
}

/// Starts the monitor for the connection that was just made.
pub fn start() -> Result<()> {
    let exe = process::current_exe()?;
    let mut command = Command::new(&exe);
    command
        .arg("monitor")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    process::detach(&mut command);
    let mut child = command.spawn().context("Failed to run the monitor")?;
    process::write_pid_file(&paths::monitor_pid_file(), "monitor", child.id(), &exe)?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub fn stop() -> Result<bool> {
    let stopped = process::stop(&paths::monitor_pid_file()).context("Failed to stop the monitor");
    let _ = std::fs::remove_file(paths::health_file());
    stopped
}

pub fn is_running() -> bool {
    process::running(&paths::monitor_pid_file()).is_some()
}

/// Body of the background process. `disconnect` ends it before it stops the core, so a
/// core that is gone while this still runs has crashed.
pub async fn run() -> Result<()> {
    let session = SessionInfo::load().context("Not connected")?;
    tokio::spawn(self_update::run_automatically());
    let mut tracker = Tracker::default();
    let mut tun_up = session.tun;
    let mut next_check = Instant::now();
    let mut started = Instant::now();
    let mut crashes = 0;
    loop {
        if manager::get_running_core().is_none() {
            if started.elapsed() > STABLE_AFTER {
                crashes = 0;
            }
            if !restart(&session, &mut crashes).await {
                return Ok(());
            }
            started = Instant::now();
            next_check = started;
        }
        if tun_up && !tun::is_running() {
            tun_up = false;
            notify(
                "TUN mode stopped",
                "Traffic no longer goes through the proxy. Reconnect to turn it on again.",
            );
        }
        if Instant::now() >= next_check {
            let ping = storage::load_config().unwrap_or_default().ping;
            if let Some(result) = check(&session, &ping).await.transpose() {
                let change = tracker.record(result.is_ok());
                if tracker.failures == 0 || tracker.up == Some(false) {
                    Health::save(result.as_ref().ok().copied());
                }
                announce(&session.server, change, result);
            }
            next_check = Instant::now()
                + match tracker.failures {
                    0 => CHECK_INTERVAL,
                    _ => RETRY_INTERVAL,
                };
        }
        tokio::time::sleep(TICK).await;
    }
}

fn announce(server: &str, change: Option<Change>, result: Result<u32>) {
    let delay = result.unwrap_or_default();
    match change {
        Some(Change::Works) => notify("Connected", &format!("{} ({} ms)", server, delay)),
        Some(Change::Back) => notify(
            "Connection is back",
            &format!("{} answers again ({} ms)", server, delay),
        ),
        Some(Change::Down) => notify(
            "Connection lost",
            &format!("{} does not answer, or this computer is offline.", server),
        ),
        None => {}
    }
}

/// Returns false after giving up, with the system proxy cleared.
async fn restart(session: &SessionInfo, crashes: &mut usize) -> bool {
    let mut reason = manager::fatal_error(&paths::xray_log_file()).unwrap_or_default();
    app_logger::error("monitor", &format!("{} exited. {}", session.core, reason));
    while let Some(delay) = RESTART_DELAYS.get(*crashes) {
        *crashes += 1;
        tokio::time::sleep(Duration::from_secs(*delay)).await;
        match manager::restart_core(session) {
            Ok(()) => {
                notify(
                    "Connection restarted",
                    &format!("{} had stopped. {}", session.core, reason),
                );
                return true;
            }
            Err(e) => {
                reason = format!("{:#}", e);
                app_logger::error("monitor", &reason);
            }
        }
    }
    manager::give_up();
    let tun_hint = match tun::is_running() {
        true => " TUN mode still blocks all traffic, run: v2rayr disconnect",
        false => "",
    };
    notify(
        "Disconnected",
        &format!(
            "{}: {} keeps stopping. {}{}",
            session.server, session.core, reason, tun_hint
        ),
    );
    false
}

fn notify(title: &str, body: &str) {
    if storage::load_config().is_ok_and(|c| !c.general.notifications) {
        app_logger::info("monitor", &format!("{}: {}", title, body));
        return;
    }
    notify::send(title, body);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lasting_changes_are_announced() {
        let mut tracker = Tracker::default();
        let mut record = |answers: &[bool]| -> Vec<Option<Change>> {
            answers.iter().map(|a| tracker.record(*a)).collect()
        };
        assert_eq!(record(&[true, true]), [Some(Change::Works), None]);
        assert_eq!(record(&[false, false, true]), [None, None, None]);
        assert_eq!(
            record(&[false, false, false, false]),
            [None, None, Some(Change::Down), None]
        );
        assert_eq!(record(&[true, true]), [Some(Change::Back), None]);
    }
}
