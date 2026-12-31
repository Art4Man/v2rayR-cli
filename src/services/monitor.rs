//! Tells whether the connection really works, not just whether the core is running.

use crate::core::manager;
use crate::core::session::SessionInfo;
use crate::models::app_config::PingConfig;
use crate::models::profile::{ConfigType, ProfileItem};
use crate::services::{
    app_logger, conn_log, core_updater, kill_switch, notify, self_update, speed_test, storage,
    subscription, traffic, tun,
};
use crate::utils::{paths, process};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, UdpSocket};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

/// Sends a request through the connection. Returns the delay in ms, or `None` when a
/// request would say nothing: in direct mode, or with a raw config of unknown ports.
pub async fn check(session: &SessionInfo, ping: &PingConfig) -> Result<Option<u32>> {
    if session.waits_for_tun() {
        // The core still reaches a server nearby, but programs do not get to the core
        bail!("TUN mode stopped");
    }
    let Some(port) = session.socks_port.filter(|_| session.can_check) else {
        return Ok(None);
    };
    speed_test::http_ping(port, ping.effective_url(), ping.http_ping_timeout_secs)
        .await
        .map(Some)
        .context("The server does not answer")
}

const TICK: Duration = Duration::from_secs(3);
/// Between the checks that decide whether a server is down
const PAUSE: Duration = Duration::from_secs(1);
/// While sites are being opened or somebody looks at the state
const CHECK_INTERVAL: Duration = Duration::from_secs(30);
/// While nothing uses the connection, because every check costs the user about 10 KB
const IDLE_INTERVAL: Duration = Duration::from_secs(120);
/// Used while the server does not answer
const RETRY_INTERVAL: Duration = Duration::from_secs(5);
/// Longest wait for the old server before it is replaced
const RECHECK: u64 = 3;
/// A single failed request is common, for example right after the computer wakes up.
const FAILURES_UNTIL_DOWN: u32 = 4;
/// A server that refuses connections fails at once, so counting alone is not enough.
const FAILING_UNTIL_DOWN: Duration = Duration::from_secs(15);
/// Percent of the timeout that each check gets until then
const PATIENCE: [u64; 4] = [50, 50, 80, 100];
/// Seconds before each attempt. Only the kill switch goes on after the last one.
const RESTART_DELAYS: [u64; 3] = [0, 2, 10];
/// A core that ran this long is not considered to be crashing in a loop.
const STABLE_AFTER: Duration = Duration::from_secs(60);
/// Servers tested at once when looking for a replacement
const CANDIDATES: usize = 30;
/// Pause between two searches, doubled up to the maximum while nothing answers.
const SEARCH_PAUSE: Duration = Duration::from_secs(10);
const MAX_SEARCH_PAUSE: Duration = Duration::from_secs(300);

/// Latest result of the monitor, for programs that only want to look.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Health {
    /// `None` while the server is failing
    pub delay_ms: Option<u32>,
    /// Unix time in seconds
    pub checked_at: i64,
    /// Not the server's fault: this computer has no network
    #[serde(default)]
    pub offline: bool,
}

/// What a connection is doing, in the words that people and scripts get to see.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Connected,
    NoTraffic,
    Offline,
    Restarting,
    Disconnected,
}

/// What stopped and is being started again.
pub fn restarting(is_core_running: bool, session: Option<&SessionInfo>) -> Option<&'static str> {
    let waits_for_tun = || session.is_some_and(|s| s.waits_for_tun()) && tun::is_running();
    match is_core_running {
        false => is_running().then_some("the core stopped"),
        true => waits_for_tun().then_some("TUN mode stopped"),
    }
}

impl State {
    /// `answers` is the last test result, `None` when there is none.
    pub fn new(running: bool, restarting: bool, answers: Option<bool>, offline: bool) -> Self {
        match (running, answers) {
            _ if restarting => Self::Restarting,
            (false, _) => Self::Disconnected,
            (true, Some(false)) if offline => Self::Offline,
            (true, Some(false)) => Self::NoTraffic,
            (true, _) => Self::Connected,
        }
    }
}

/// Whether this computer has no way out at all. Asks the system only, nothing is sent.
pub fn is_offline() -> bool {
    let routed = |bind: &str, target: &str| {
        UdpSocket::bind(bind).is_ok_and(|socket| socket.connect(target).is_ok())
    };
    !routed("0.0.0.0:0", "1.1.1.1:53") && !routed("[::]:0", "[2606:4700:4700::1111]:53")
}

/// The address this computer uses for the internet. Asks the system only, like `is_offline`.
fn local_address() -> Option<IpAddr> {
    let address = |bind: &str, target: &str| {
        let socket = UdpSocket::bind(bind).ok()?;
        socket.connect(target).ok()?;
        Some(socket.local_addr().ok()?.ip())
    };
    address("0.0.0.0:0", "1.1.1.1:53").or_else(|| address("[::]:0", "[2606:4700:4700::1111]:53"))
}

/// Called every few seconds by whatever shows the state, so that the state is fresh.
pub fn mark_watched() {
    let _ = std::fs::write(paths::watched_file(), "");
}

/// Changes with every connection the core accepts, also with those of the checks.
fn last_visit() -> Option<SystemTime> {
    std::fs::metadata(paths::access_log_file())
        .and_then(|m| m.modified())
        .ok()
}

/// The latest trouble with the connection. Kept after it ended, and gone once one works.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    pub code: String,
    pub message: String,
    /// Unix time in seconds
    pub at: i64,
}

impl Problem {
    pub fn load() -> Option<Self> {
        serde_json::from_slice(&std::fs::read(paths::problem_file()).ok()?).ok()
    }

    pub fn save(code: &str, message: &str) {
        let problem = Self {
            code: code.to_string(),
            message: message.to_string(),
            at: chrono::Utc::now().timestamp(),
        };
        let json = serde_json::to_vec(&problem).unwrap_or_default();
        if let Err(e) = paths::write_atomic(&paths::problem_file(), &json) {
            app_logger::warn("monitor", &format!("{:#}", e));
        }
    }

    pub fn clear() {
        let _ = std::fs::remove_file(paths::problem_file());
    }
}

impl Health {
    pub fn load() -> Option<Self> {
        serde_json::from_slice(&std::fs::read(paths::health_file()).ok()?).ok()
    }

    fn save(delay_ms: Option<u32>) {
        let health = Self {
            delay_ms,
            checked_at: chrono::Utc::now().timestamp(),
            offline: delay_ms.is_none() && is_offline(),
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
    failing_since: Option<Instant>,
}

impl Tracker {
    fn timeout_secs(&self, configured: u64) -> u64 {
        let step = (self.failures as usize).min(PATIENCE.len() - 1);
        (configured * PATIENCE[step]).div_ceil(100)
    }

    fn record(&mut self, answered: bool, now: Instant) -> Option<Change> {
        if answered {
            self.failures = 0;
            self.failing_since = None;
            return match self.up.replace(true) {
                None => Some(Change::Works),
                Some(false) => Some(Change::Back),
                Some(true) => None,
            };
        }
        self.failures += 1;
        let since = *self.failing_since.get_or_insert(now);
        let lasting = self.failures >= FAILURES_UNTIL_DOWN && now - since >= FAILING_UNTIL_DOWN;
        if !lasting || self.up == Some(false) {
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
    // Leaving the loop also ends the test cores it may have started
    tokio::select! {
        result = watch() => result,
        _ = process::stop_requested() => {
            // The core still runs at this point
            traffic::save().await;
            std::process::exit(0)
        }
    }
}

async fn watch() -> Result<()> {
    let mut session = SessionInfo::load().context("Not connected")?;
    tokio::spawn(self_update::run_automatically());
    tokio::spawn(subscription::run_automatically());
    tokio::spawn(core_updater::update_geo_automatically());
    tokio::spawn(traffic::save_automatically());
    let mut tracker = Tracker::default();
    let mut tunnel = Tunnel::default();
    let mut next_check = Instant::now();
    let mut last_check = next_check;
    let mut visit = last_visit();
    let mut address = local_address();
    let mut last_tick = SystemTime::now();
    let mut started = Instant::now();
    let mut crashes = 0;
    let mut search = Search::default();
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
        if tunnel.is_closed(&session) {
            // That says nothing about the server
            tracker.failures = 0;
            tracker.failing_since = None;
            next_check = Instant::now();
            last_tick = SystemTime::now();
            tokio::time::sleep(TICK).await;
            continue;
        }
        // The clock for intervals stands still during sleep on some systems, this one does not
        let slept = last_tick.elapsed().is_ok_and(|e| e > TICK * 4);
        let moved = std::mem::replace(&mut address, local_address()) != address;
        // Without the log of sites nobody knows whether the connection is used
        let used = !session.config.logging.network_log_enabled
            || last_visit() != visit
            || !core_updater::is_older(&paths::watched_file(), TICK * 3);
        if slept {
            // What failed before says nothing about now, and Wi-Fi may need a moment
            tracker.failures = 0;
            tracker.failing_since = None;
        }
        let due = used && tracker.failures == 0 && last_check.elapsed() >= CHECK_INTERVAL;
        if Instant::now() >= next_check || slept || moved || due {
            conn_log::trim();
            let mut ping = storage::load_config().unwrap_or_default().ping;
            ping.http_ping_timeout_secs = tracker.timeout_secs(ping.http_ping_timeout_secs);
            if let Some(result) = check(&session, &ping).await.transpose() {
                let change = tracker.record(result.is_ok(), Instant::now());
                // Whether a new connection works at all should be known within seconds
                let first = tracker.up.is_none() && tracker.failures > 1;
                if tracker.failures == 0 || tracker.up == Some(false) || first {
                    Health::save(result.as_ref().ok().copied());
                }
                announce(&session, change, result);
            }
            if tracker.up == Some(false) && !is_offline() {
                match search.replace(&session).await {
                    Ok(Some((new, delay))) => {
                        notify(
                            "Switched server",
                            &format!(
                                "{} does not answer. Now connected to {} ({} ms)",
                                session.server, new.server, delay
                            ),
                        );
                        Health::save(Some(delay));
                        Problem::clear();
                        session = new;
                        started = Instant::now();
                        tracker = Tracker {
                            up: Some(true),
                            ..Tracker::default()
                        };
                    }
                    Ok(None) => {}
                    Err(e) => app_logger::error("monitor", &format!("{:#}", e)),
                }
            } else {
                search = Search::default();
            }
            next_check = Instant::now()
                + match tracker.failures {
                    0 => IDLE_INTERVAL,
                    _ if tracker.up != Some(false) => Duration::ZERO,
                    _ => RETRY_INTERVAL,
                };
            last_check = Instant::now();
            visit = last_visit();
        }
        let deciding = tracker.failures > 0 && tracker.up != Some(false);
        last_tick = SystemTime::now();
        tokio::time::sleep(if deciding { PAUSE } else { TICK }).await;
    }
}

/// Tells what becomes of TUN.
#[derive(Default)]
struct Tunnel {
    /// How often in a row it was not there
    misses: u32,
    told: Option<&'static str>,
    /// When its guard may be started again, and why that failed
    retry: Option<Instant>,
    error: String,
}

impl Tunnel {
    /// Returns whether the kill switch blocks everything right now, also the core.
    fn is_closed(&mut self, session: &SessionInfo) -> bool {
        if !session.tun {
            return false;
        }
        let is_early = self.retry.is_some_and(|at| Instant::now() < at);
        if session.has_kill_switch() && !tun::is_running() && !is_early {
            // Somebody ended the guard, which would start TUN again otherwise
            if !tun::needs_password() {
                let error = manager::restart_tun(session).err();
                let error = error.map_or(String::new(), |e| format!("{:#}", e));
                if !error.is_empty() && error != self.error {
                    app_logger::error("monitor", &error);
                }
                self.error = error;
            }
            self.retry = Some(Instant::now() + RETRY_INTERVAL);
        }
        let is_running = tun::is_running();
        let is_closed = session.waits_for_tun();
        // On macOS TUN goes on without its guard, and the block around it stays
        if !is_closed && (is_running || kill_switch::is_on()) {
            if self.told.take().is_some() {
                Problem::clear();
                notify("TUN mode is back", "Programs can use the internet again.");
            }
            self.misses = 0;
            if is_running {
                self.retry = None;
            }
            return false;
        }
        self.misses += 1;
        let (code, consequence) = match (is_running, is_closed && kill_switch::is_on()) {
            // The guard starts it again, mostly before anybody notices
            (true, _) if self.misses < 2 => return is_closed,
            (true, _) => ("tun_restarting", session.blocked()),
            (false, true) => (
                "tun_stopped",
                "The kill switch blocks the internet until you connect again",
            ),
            (false, false) => (
                "tun_stopped",
                "Traffic no longer goes through the proxy. Reconnect to turn it on again",
            ),
        };
        if self.told.replace(code) != Some(code) {
            Problem::save(code, "TUN mode stopped");
            notify("TUN mode stopped", &format!("{}.", consequence));
            if is_closed {
                Health::save(None);
            }
        }
        is_closed
    }
}

/// Looks for a server that works, a few at a time, while the current one does not.
#[derive(Default)]
struct Search {
    tested: usize,
    pause: Duration,
    next: Option<Instant>,
}

impl Search {
    async fn replace(&mut self, session: &SessionInfo) -> Result<Option<(SessionInfo, u32)>> {
        let too_early = self.next.is_some_and(|next| Instant::now() < next);
        let config = storage::load_config()?;
        if too_early || !config.general.auto_switch {
            return Ok(None);
        }
        let mut servers = candidates(storage::load_servers()?, &session.server_id);
        if servers.is_empty() {
            return Ok(None);
        }
        let start = self.tested % servers.len();
        servers.rotate_left(start);
        servers.truncate(CANDIDATES);
        self.tested = start + servers.len();

        if session.tun {
            // Those of a subscription update since the connection was made, for example
            tun::add_servers(&manager::server_names()?)?;
        }
        let results = speed_test::real_delays(&servers, &session.config, true).await?;
        self.pause = (self.pause * 2).clamp(SEARCH_PAUSE, MAX_SEARCH_PAUSE);
        self.next = Some(Instant::now() + self.pause);

        let Some((delay, index)) = speed_test::fastest(&results) else {
            return Ok(None);
        };
        // The whole network may have been down and is back now
        let mut ping = config.ping;
        ping.http_ping_timeout_secs = ping.http_ping_timeout_secs.min(RECHECK);
        if check(session, &ping).await.is_ok() {
            return Ok(None);
        }
        let new = manager::switch_server(session, &servers[index])
            .with_context(|| format!("Failed to switch to '{}'", servers[index].label()))?;
        Ok(Some((new, delay)))
    }
}

/// Servers of the same subscription first, then those that were fastest in the last test.
fn candidates(mut servers: Vec<ProfileItem>, current: &str) -> Vec<ProfileItem> {
    let subscription = servers
        .iter()
        .find(|s| s.id == current)
        .and_then(|s| s.subscription_id.clone());
    servers.retain(|s| s.id != current && s.config_type != ConfigType::Group);
    servers.sort_by_key(|s| {
        let other = s.subscription_id != subscription;
        (other, s.latency.is_none(), s.latency)
    });
    servers
}

fn announce(session: &SessionInfo, change: Option<Change>, result: Result<u32>) {
    let server = &session.server;
    let answer = result.ok();
    let delay = answer.unwrap_or_default();
    if change.is_some() && (answer.is_some() || !is_offline()) {
        if let Err(e) = storage::save_health(&session.server_id, answer) {
            app_logger::warn("monitor", &format!("{:#}", e));
        }
    }
    match change {
        Some(Change::Works | Change::Back) => Problem::clear(),
        Some(Change::Down) if is_offline() => {
            Problem::save("offline", "This computer has no internet")
        }
        Some(Change::Down) => Problem::save("no_answer", "The server does not answer"),
        None => {}
    }
    match change {
        Some(Change::Works) => notify("Connected", &format!("{} ({} ms)", server, delay)),
        Some(Change::Back) => notify(
            "Connection is back",
            &format!("{} answers again ({} ms)", server, delay),
        ),
        Some(Change::Down) if is_offline() => notify(
            "No internet",
            "This computer is offline. The connection waits for it.",
        ),
        Some(Change::Down) => notify("Connection lost", &format!("{} does not answer.", server)),
        None => {}
    }
}

/// Returns false after giving up, with the system proxy cleared. With the kill switch it goes
/// on for ever, and programs stay blocked meanwhile.
async fn restart(session: &SessionInfo, crashes: &mut usize) -> bool {
    let mut reason = manager::fatal_error(&paths::xray_log_file()).unwrap_or_default();
    app_logger::error("monitor", &format!("{} exited. {}", session.core, reason));
    let before = *crashes;
    while *crashes < RESTART_DELAYS.len() || session.has_kill_switch() {
        // From here on it takes so long that people want to know why nothing works
        let is_blocked = session.has_kill_switch() && *crashes >= 2;
        if is_blocked {
            let text = format!("{} keeps stopping. {}", session.core, reason);
            Problem::save("core_restarting", &text);
            if *crashes == 2 {
                notify("Not connected", &format!("{}. {}", session.blocked(), text));
            }
        }
        let delay = RESTART_DELAYS[(*crashes).min(RESTART_DELAYS.len() - 1)];
        *crashes += 1;
        tokio::time::sleep(Duration::from_secs(delay)).await;
        match manager::restart_core(session) {
            Ok(()) => {
                if is_blocked {
                    Problem::clear();
                }
                // A core that starts and stops again would tell that every time
                if before < RESTART_DELAYS.len() || *crashes > before + 1 {
                    notify(
                        "Connection restarted",
                        &format!("{} had stopped. {}", session.core, reason),
                    );
                }
                return true;
            }
            Err(e) => {
                let latest = format!("{:#}", e);
                if latest != reason {
                    app_logger::error("monitor", &latest);
                }
                reason = latest;
            }
        }
    }
    manager::give_up();
    Problem::save(
        "core_stopped",
        &format!("{} keeps stopping. {}", session.core, reason),
    );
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

pub fn notify(title: &str, body: &str) {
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
    fn replacements_come_from_the_same_subscription_first() {
        let server = |id: &str, sub: Option<&str>, latency| {
            let mut s = ProfileItem::new(ConfigType::VLESS, "h".into(), 1);
            s.id = id.into();
            s.subscription_id = sub.map(str::to_string);
            s.latency = latency;
            s
        };
        let mut group = server("group", Some("a"), None);
        group.config_type = ConfigType::Group;
        let servers = vec![
            server("other", Some("b"), Some(1)),
            server("untested", Some("a"), None),
            server("current", Some("a"), Some(1)),
            server("slow", Some("a"), Some(300)),
            group,
            server("fast", Some("a"), Some(20)),
        ];
        let order: Vec<String> = candidates(servers, "current")
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(order, ["fast", "slow", "untested", "other"]);
    }

    #[test]
    fn only_lasting_changes_are_announced() {
        let mut tracker = Tracker::default();
        let mut now = Instant::now();
        let mut record = |seconds: u64, answers: &[bool]| -> Vec<Option<Change>> {
            let mut record = |answered: &bool| {
                now += Duration::from_secs(seconds);
                tracker.record(*answered, now)
            };
            answers.iter().map(&mut record).collect()
        };
        assert_eq!(record(5, &[true, true]), [Some(Change::Works), None]);
        assert_eq!(
            record(5, &[false, false, false, true]),
            [None, None, None, None]
        );
        assert_eq!(
            record(5, &[false, false, false, false, false]),
            [None, None, None, Some(Change::Down), None]
        );
        assert_eq!(record(5, &[true, true]), [Some(Change::Back), None]);
        // Refused at once: the time counts, not the number
        assert_eq!(record(1, &[false; 15]), [const { None::<Change> }; 15]);
        assert_eq!(record(1, &[false]), [Some(Change::Down)]);
    }
}
