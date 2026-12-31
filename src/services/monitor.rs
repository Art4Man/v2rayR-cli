//! Tells whether the connection really works, not just whether the core is running.

use crate::core::manager;
use crate::core::session::SessionInfo;
use crate::models::app_config::PingConfig;
use crate::models::profile::{ConfigType, ProfileItem};
use crate::services::{
    app_logger, conn_log, core_updater, fallback, notify, self_update, speed_test, storage,
    subscription, traffic, tun,
};
use crate::utils::{paths, process, text::ordinal};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, UdpSocket};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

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
const RESTART_DELAYS: [u64; 3] = [0, 2, 10];
/// A core that ran this long is not considered to be crashing in a loop.
const STABLE_AFTER: Duration = Duration::from_secs(60);
/// Servers tested at once when looking for a replacement
const CANDIDATES: usize = 30;
/// Pause between two searches, doubled up to the maximum while nothing answers.
const SEARCH_PAUSE: Duration = Duration::from_secs(10);
const MAX_SEARCH_PAUSE: Duration = Duration::from_secs(300);
/// The same for the few servers that the user chose
const MAX_FALLBACK_PAUSE: Duration = Duration::from_secs(60);
/// Code of the problem once all servers that the user chose were tested
pub const NONE_ANSWERS: &str = "none_answers";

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

impl State {
    /// `answers` is the last test result, `None` when there is none.
    pub fn new(running: bool, answers: Option<bool>, offline: bool) -> Self {
        match (running, answers) {
            (false, _) if is_running() => Self::Restarting,
            (false, _) => Self::Disconnected,
            (true, Some(false)) if offline => Self::Offline,
            (true, Some(false)) => Self::NoTraffic,
            (true, _) => Self::Connected,
        }
    }
}

/// Whether this computer has no way out at all.
pub fn is_offline() -> bool {
    local_address().is_none()
}

/// Whether this computer has a way out over IPv6.
pub fn has_ipv6() -> bool {
    address_for("[::]:0", "[2606:4700:4700::1111]:53").is_some()
}

/// The address this computer uses for the internet.
fn local_address() -> Option<IpAddr> {
    address_for("0.0.0.0:0", "1.1.1.1:53")
        .or_else(|| address_for("[::]:0", "[2606:4700:4700::1111]:53"))
}

/// The own address for this target. Asks the system only, nothing is sent.
fn address_for(bind: &str, target: &str) -> Option<IpAddr> {
    let socket = UdpSocket::bind(bind).ok()?;
    socket.connect(target).ok()?;
    Some(socket.local_addr().ok()?.ip())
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
    /// For a server that has just answered in a test.
    fn working() -> Self {
        Self {
            up: Some(true),
            ..Self::default()
        }
    }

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
    let mut tun_up = session.tun;
    let mut next_check = Instant::now();
    let mut last_check = next_check;
    let mut visit = last_visit();
    let mut address = local_address();
    let mut last_tick = SystemTime::now();
    let mut started = Instant::now();
    let mut crashes = Crashes::default();
    let mut search = Search::default();
    loop {
        if manager::get_running_core().is_none() {
            if started.elapsed() > STABLE_AFTER {
                crashes = Crashes::default();
            }
            if let Err(reason) = restart(&session, &mut crashes.restarts).await {
                // It may only stop with this server
                crashes.servers.push(session.server_id.clone());
                let rescue = search.rescue(&session, &mut crashes.servers).await;
                let rescue = rescue.unwrap_or_else(|e| {
                    app_logger::error("monitor", &format!("{:#}", e));
                    None
                });
                let Some((new, found)) = rescue else {
                    give_up(&session, &reason);
                    return Ok(());
                };
                let trouble = format!("{} keeps stopping with {}", session.core, session.server);
                announce_switch(&trouble, &found);
                session = new;
                crashes.restarts = 0;
                tracker = Tracker::working();
            }
            started = Instant::now();
            next_check = started;
        }
        if tun_up && !tun::is_running() {
            tun_up = false;
            Problem::save("tun_stopped", "TUN mode stopped");
            notify(
                "TUN mode stopped",
                "Traffic no longer goes through the proxy. Reconnect to turn it on again.",
            );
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
            let mut was_replaced = false;
            if tracker.failures == 0 || is_offline() {
                search = Search::default();
            } else if tracker.up == Some(false) {
                match search.replace(&session).await {
                    Ok(Some((new, found))) => {
                        announce_switch(&format!("{} does not answer", session.server), &found);
                        session = new;
                        started = Instant::now();
                        tracker = Tracker::working();
                        was_replaced = true;
                    }
                    Ok(None) => {}
                    Err(e) => app_logger::error("monitor", &format!("{:#}", e)),
                }
            }
            next_check = Instant::now()
                + match tracker.failures {
                    // Only a test has said so far that the new server works
                    _ if was_replaced => Duration::ZERO,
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

/// What is remembered while a core stops again and again, until one has run for a while.
#[derive(Default)]
struct Crashes {
    /// With the current server
    restarts: usize,
    /// Servers that were left because of it, or they would take turns forever
    servers: Vec<String>,
}

/// Time between two rounds of tests, doubled up to a maximum until the connection works.
#[derive(Default)]
struct Pause {
    length: Duration,
    end: Option<Instant>,
}

impl Pause {
    fn is_over(&self) -> bool {
        self.end.is_none_or(|end| Instant::now() >= end)
    }

    fn begin(&mut self, longest: Duration) {
        self.length = (self.length * 2).clamp(SEARCH_PAUSE, longest);
        self.end = Some(Instant::now() + self.length);
    }
}

/// A server that answered in a test.
struct Found {
    server: ProfileItem,
    delay: u32,
    /// Among the servers that the user chose
    place: Option<usize>,
}

/// Looks for a server that works while the current one does not: first one of those the user
/// chose, in their order, then the fastest of all others, a few at a time.
#[derive(Default)]
struct Search {
    chosen: Pause,
    any: Pause,
    tested: usize,
    /// Servers that answered in a test, but were no help as the connection. They come after
    /// all others, because a second try often ends like the first one
    tried: Vec<String>,
}

impl Search {
    async fn replace(&mut self, session: &SessionInfo) -> Result<Option<(SessionInfo, Found)>> {
        let config = storage::load_config()?;
        let mut found = None;
        if self.chosen.is_over() {
            found = self.find_chosen(session, &[]).await?;
        }
        // One that was no help before may be so again
        let is_new = |found: &Found| self.last_try(&found.server).is_none();
        let has_new = found.as_ref().is_some_and(is_new);
        if !has_new && config.general.auto_switch && self.any.is_over() {
            found = self.find_any(session).await?.or(found);
        }
        let Some(found) = found else {
            return Ok(None);
        };
        // The whole network may have been down and is back now
        let mut ping = config.ping;
        ping.http_ping_timeout_secs = ping.http_ping_timeout_secs.min(RECHECK);
        if check(session, &ping).await.is_ok() {
            return Ok(None);
        }
        self.switch(session, found)
    }

    /// One of the chosen servers in place of one that the core cannot run with. `unfit` are
    /// all that it cannot run with, and there may be more of them afterwards.
    async fn rescue(
        &mut self,
        session: &SessionInfo,
        unfit: &mut Vec<String>,
    ) -> Result<Option<(SessionInfo, Found)>> {
        while let Some(found) = self.find_chosen(session, unfit).await? {
            let id = found.server.id.clone();
            match self.switch(session, found) {
                Ok(None) => {}
                Ok(new) => return Ok(new),
                Err(e) => {
                    app_logger::error("monitor", &format!("{:#}", e));
                    unfit.push(id);
                }
            }
        }
        Ok(None)
    }

    /// When a server was last tried, for an order that begins with those that never were.
    fn last_try(&self, server: &ProfileItem) -> Option<usize> {
        self.tried.iter().rposition(|id| *id == server.id)
    }

    /// The first one that works of those that the user chose.
    async fn find_chosen(
        &mut self,
        session: &SessionInfo,
        without: &[String],
    ) -> Result<Option<Found>> {
        let mut others = others(session)?;
        others.retain(|(_, server)| !without.contains(&server.id));
        if others.is_empty() {
            return Ok(None);
        }
        others.sort_by_key(|(_, server)| self.last_try(server));
        let servers: Vec<&ProfileItem> = others.iter().map(|(_, server)| server).collect();
        let first = fallback::first_working(&servers, &session.config).await;
        self.chosen.begin(MAX_FALLBACK_PAUSE);
        let Some((index, delay)) = first? else {
            Problem::save(
                NONE_ANSWERS,
                "None of your servers answers. Trying them again",
            );
            return Ok(None);
        };
        let (place, server) = others.swap_remove(index);
        Ok(Some(Found {
            server,
            delay,
            place: Some(place),
        }))
    }

    /// The fastest of the next few that the user did not choose.
    async fn find_any(&mut self, session: &SessionInfo) -> Result<Option<Found>> {
        let chosen = others(session)?;
        let mut servers = candidates(storage::load_servers()?, &session.server_id);
        servers.retain(|s| !chosen.iter().any(|(_, c)| c.id == s.id));
        if servers.is_empty() {
            return Ok(None);
        }
        let start = self.tested % servers.len();
        servers.rotate_left(start);
        servers.truncate(CANDIDATES);
        self.tested = start + servers.len();

        let results = speed_test::real_delays(&servers, &session.config, true).await;
        self.any.begin(MAX_SEARCH_PAUSE);
        let working = results?.into_iter().filter_map(|(i, r)| Some((i, r.ok()?)));
        let best = working.min_by_key(|(i, delay)| (self.last_try(&servers[*i]), *delay));
        Ok(best.map(|(index, delay)| Found {
            server: servers.swap_remove(index),
            delay,
            place: None,
        }))
    }

    /// `None` when the user no longer wants this server: a lot can change during the tests.
    fn switch(
        &mut self,
        session: &SessionInfo,
        found: Found,
    ) -> Result<Option<(SessionInfo, Found)>> {
        let general = storage::load_config()?.general;
        let servers = storage::load_servers()?;
        let is_same = |server: &ProfileItem| server.id == found.server.id;
        let mut chosen = fallback::next(&general, &servers, session).into_iter();
        let mut all = servers.iter().filter(|_| general.auto_switch);
        let wanted = match chosen.find(|(_, server)| is_same(server)) {
            Some((place, server)) => Some((Some(place), server)),
            None => all.find(|server| is_same(server)).map(|s| (None, s)),
        };
        let Some((place, server)) = wanted else {
            return Ok(None);
        };
        self.tried.push(server.id.clone());
        // Without fallback servers, the new one is simply the server in use from now on
        let instead_of =
            fallback::replaced(&general, &servers, server).filter(|_| general.fallback);
        let new = manager::switch_server(session, server, instead_of)
            .with_context(|| format!("Failed to switch to '{}'", server.label()))?;
        let found = Found {
            server: server.clone(),
            place,
            ..found
        };
        Ok(Some((new, found)))
    }
}

/// The servers that the user chose for the time when this one does not answer.
fn others(session: &SessionInfo) -> Result<Vec<(usize, ProfileItem)>> {
    let general = storage::load_config()?.general;
    let servers = storage::load_servers()?;
    let others = fallback::next(&general, &servers, session).into_iter();
    Ok(others.map(|(place, s)| (place, s.clone())).collect())
}

fn announce_switch(trouble: &str, found: &Found) {
    Health::save(Some(found.delay));
    Problem::clear();
    let title = match found.place {
        Some(1) => "Back on your 1st server".to_string(),
        Some(place) => format!("Switched to your {} server", ordinal(place)),
        None => "Switched server".to_string(),
    };
    let name = found.server.label();
    let body = format!(
        "{}. Now connected to {} ({} ms)",
        trouble, name, found.delay
    );
    notify(&title, &body);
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
    let next = match change {
        Some(Change::Down) if others(session).is_ok_and(|others| !others.is_empty()) => {
            ". Trying your other servers"
        }
        _ => "",
    };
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
        Some(Change::Down) => {
            Problem::save("no_answer", &format!("The server does not answer{}", next))
        }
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
        Some(Change::Down) => notify(
            "Connection lost",
            &format!("{} does not answer{}.", server, next),
        ),
        None => {}
    }
}

/// Fails with the reason when the core stops again and again.
async fn restart(session: &SessionInfo, crashes: &mut usize) -> std::result::Result<(), String> {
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
                return Ok(());
            }
            Err(e) => {
                reason = format!("{:#}", e);
                app_logger::error("monitor", &reason);
            }
        }
    }
    Err(reason)
}

/// Ends the connection and clears the system proxy.
fn give_up(session: &SessionInfo, reason: &str) {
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
    fn a_server_that_was_no_help_gets_another_chance_after_the_others() {
        let server = |id: &str| ProfileItem {
            id: id.to_string(),
            ..ProfileItem::new(ConfigType::VLESS, "h".into(), 1)
        };
        let mut servers = ["second", "third", "fourth"].map(server);
        let mut search = Search::default();
        let mut next = |search: &Search| {
            servers.sort_by_key(|s| search.last_try(s));
            servers[0].id.clone()
        };
        for expected in ["second", "third", "fourth", "second", "third"] {
            let id = next(&search);
            assert_eq!(id, expected);
            search.tried.push(id);
        }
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
