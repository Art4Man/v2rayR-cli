use crate::core::plan::{self, Plan, Route};
use crate::core::{manager, singbox_config_gen, xray_config_gen};
use crate::models::app_config::{AppConfig, PingConfig};
use crate::models::profile::{ConfigType, CoreType, Network, ProfileItem};
use crate::models::routing::RoutingRuleset;
use crate::models::subscription::SubItem;
use crate::services::storage;
use crate::utils::{http, net, paths};
use anyhow::{Context, Result};
use futures_util::stream::FuturesUnordered;
use futures_util::StreamExt;
use std::cell::RefCell;
use std::collections::HashSet;
use std::fs::File;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{watch, Semaphore};

const DEFAULT_TEST_URL: &str = "https://speed.cloudflare.com/__down?bytes=25000000";
const PARALLEL_TESTS: usize = 32;
const PARALLEL_PINGS: usize = 128;
/// A real test that takes longer than this while others answer quickly waits for a dead server,
/// so the next one starts. It keeps its own full timeout. On a slow line nothing is released,
/// because more tests at once would make working servers look dead.
const BUSY: Duration = Duration::from_secs(5);
/// A TCP connection takes one round trip, and one second more if a packet is lost.
const REACHABLE: Duration = Duration::from_millis(1000);
/// Servers tested by one core process.
const PROBE_BATCH: usize = 100;
/// Core processes that test at the same time.
const PARALLEL_BATCHES: usize = 2;
/// For test cores. Systems give higher ports to connections, Linux from 32768 and others from
/// 49152. One of those can be taken before the core opens it, or none may be left. Windows also
/// reserves blocks of hundreds there, for WSL or Docker for example.
const PROBE_PORTS: std::ops::Range<u16> = 12000..20000;

/// Time a server gets to prove that it is faster than one that has answered already.
const GRACE: Duration = Duration::from_millis(1500);

/// Why a test gave no delay. Only `NoAnswer` says something about the server.
#[derive(Debug, Clone)]
pub enum Failure {
    NoAnswer(String),
    /// For example because the core is missing
    NotTested(String),
    /// Another one was faster, so nobody waited for this one
    TooSlow,
}

impl Failure {
    pub fn is_no_answer(&self) -> bool {
        matches!(self, Self::NoAnswer(_))
    }

    fn not_tested(error: anyhow::Error) -> Self {
        Self::NotTested(format!("{:#}", error))
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NoAnswer(reason) | Self::NotTested(reason) => reason,
            Self::TooSlow => "slower",
        })
    }
}

pub type TestResult = std::result::Result<u32, Failure>;

/// TCP connect time in milliseconds, name resolution excluded.
pub fn tcp_ping(address: &str, port: u16, timeout_ms: u64) -> Option<u32> {
    let host = address.trim_matches(['[', ']']);
    let timeout = Duration::from_millis(timeout_ms.max(1));
    let targets: Vec<SocketAddr> = (host, port).to_socket_addrs().ok()?.collect();
    // A host may have an unreachable IPv6 address next to a working IPv4 one
    targets.iter().take(3).find_map(|target| {
        let start = Instant::now();
        net::accepts(target, timeout).then(|| start.elapsed().as_millis().max(1) as u32)
    })
}

/// Pings several times and returns the average of the successful attempts.
pub fn tcp_ping_avg(address: &str, port: u16, count: u32, timeout_ms: u64) -> Option<u32> {
    let mut times = Vec::new();
    for _ in 0..count.max(1) {
        match tcp_ping(address, port, timeout_ms) {
            Some(ms) => times.push(ms),
            // A server that never answered will not start doing so
            None if times.is_empty() => return None,
            None => {}
        }
    }
    Some(times.iter().sum::<u32>() / times.len() as u32)
}

/// Whether a TCP ping can say anything about this server.
pub fn supports_tcp_ping(server: &ProfileItem) -> bool {
    !matches!(
        server.config_type,
        ConfigType::Group | ConfigType::Hysteria2 | ConfigType::Tuic | ConfigType::WireGuard
    ) && !matches!(server.network, Network::Kcp | Network::Quic)
}

/// Pings many servers at once. `on_result` gets the index into `servers`.
pub fn tcp_ping_all(
    servers: &[ProfileItem],
    subs: &[SubItem],
    count: u32,
    timeout_ms: u64,
    on_result: impl Fn(usize, TestResult) + Sync,
) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..PARALLEL_PINGS.min(servers.len()) {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(server) = servers.get(index) else {
                    break;
                };
                let result = if !supports_tcp_ping(server) {
                    Err(Failure::NotTested("UDP".to_string()))
                } else {
                    let timeout = || "timeout".to_string();
                    tcp_ping_avg(&server.address, server.port, count, timeout_ms).ok_or_else(|| {
                        match plan::chain(server, None, subs).0 {
                            // Perhaps only its front server can reach it
                            Some(_) => Failure::NotTested(timeout()),
                            None => Failure::NoAnswer(timeout()),
                        }
                    })
                };
                on_result(index, result);
            });
        }
    });
}

/// Measures the delay of a real HTTP request through each server, which also proves that
/// credentials and transport work. Runs separate core processes, so the current connection
/// is not touched. With `quick` the others only get a moment once one server has answered,
/// which is enough to find the fastest.
pub async fn real_delay_all(
    servers: &[ProfileItem],
    config: &AppConfig,
    quick: bool,
    on_result: impl Fn(usize, TestResult),
) -> Result<()> {
    allow_many_connections();
    let stored = storage::load_servers()?;
    let subs = storage::load_subscriptions()?;
    let mut xray = Vec::new();
    let mut singbox = Vec::new();
    for (index, server) in servers.iter().enumerate() {
        match probe_plan(server, &stored, &subs, config) {
            Ok(plan) if plan.core == CoreType::Singbox => singbox.push((index, plan)),
            Ok(plan) => xray.push((index, plan)),
            Err(e) => on_result(index, Err(Failure::not_tested(e))),
        }
    }

    let mut batches = Vec::new();
    for (core, tests) in [(CoreType::Xray, xray), (CoreType::Singbox, singbox)] {
        let tests = tests.chunks(PROBE_BATCH);
        batches.extend(tests.map(|batch| (core, batch.to_vec())));
    }
    let run = Run {
        quick,
        slots: Semaphore::new(PARALLEL_TESTS),
        answered: watch::Sender::new(None),
    };
    futures_util::stream::iter(batches)
        .for_each_concurrent(PARALLEL_BATCHES, |(core, batch)| {
            probe_batches(core, batch, config, &run, &on_result)
        })
        .await;
    Ok(())
}

/// What the batches of one test run share.
struct Run {
    quick: bool,
    slots: Semaphore,
    /// How long the latest successful test took
    answered: watch::Sender<Option<Duration>>,
}

impl Run {
    /// The slots keep a slow line from being shared by too many tests. A server without even a
    /// TCP answer takes nothing from the line, so its test goes on without a slot.
    async fn test(&self, node: &plan::Node, port: u16, config: &PingConfig) -> TestResult {
        let mut slot = self.slots.acquire().await.ok();
        let started = tokio::time::Instant::now();
        let mut test = pin!(delay_through(
            port,
            config.effective_url(),
            config.http_ping_timeout_secs
        ));
        let mut unreachable = pin!(async {
            let host = node.profile.address.trim_matches(['[', ']']);
            let connect = tokio::net::TcpStream::connect((host, node.profile.port));
            let Ok(Ok(stream)) = tokio::time::timeout(REACHABLE, connect).await else {
                return true;
            };
            // Reset for the same reason as in `net::accepts`
            let _ = stream.set_zero_linger();
            false
        });
        let mut checkable = node.via.is_none() && supports_tcp_ping(&node.profile);
        let mut answered = self.answered.subscribe();
        let mut too_slow = pin!(async {
            let first = answered.wait_for(Option::is_some).await.map(|t| *t);
            let first = first.ok().flatten().unwrap_or_default();
            tokio::time::sleep_until(started + GRACE.max(first * 2)).await;
        });
        let mut busy = pin!(tokio::time::sleep_until(started + BUSY));
        loop {
            tokio::select! {
                biased;
                result = &mut test => {
                    if result.is_ok() {
                        self.answered.send_replace(Some(started.elapsed()));
                    }
                    return result.map_err(|e| Failure::NoAnswer(format!("{:#}", e)));
                }
                _ = &mut too_slow, if self.quick => return Err(Failure::TooSlow),
                dead = &mut unreachable, if checkable => {
                    checkable = false;
                    if dead {
                        slot = None;
                    }
                }
                _ = &mut busy, if slot.is_some() && !busy.is_elapsed() => {
                    if self.answered.borrow().is_some_and(|needed| needed < BUSY / 4) {
                        slot = None;
                    }
                }
            }
        }
    }
}

/// macOS allows a program 256 open files unless it asks for more.
fn allow_many_connections() {
    #[cfg(unix)]
    // SAFETY: both calls only access the struct, which outlives them
    unsafe {
        let mut limit: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 {
            limit.rlim_cur = limit.rlim_max.min(4096).max(limit.rlim_cur);
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
        }
    }
}

async fn probe_batches(
    core: CoreType,
    batch: Vec<(usize, Plan)>,
    config: &AppConfig,
    run: &Run,
    on_result: &impl Fn(usize, TestResult),
) {
    let mut batches = vec![batch];
    while let Some(mut batch) = batches.pop() {
        let ports = match Ports::reserve(batch.len()) {
            Ok(ports) => ports,
            Err(e) => {
                let reason = format!("{:#}", e);
                for (index, _) in batch {
                    on_result(index, Err(Failure::NotTested(reason.clone())));
                }
                continue;
            }
        };
        let result = probe_batch(core, &batch, &ports.numbers, config, run, on_result).await;
        drop(ports);
        match result {
            Ok(()) => {}
            // One server the core rejects must not spoil the others: narrow it down
            Err(e) if batch.len() > 1 => {
                explore(format!("START of {core} for {} failed: {e:#}", batch.len()));
                let rest = batch.split_off(batch.len() / 2);
                batches.push(rest);
                batches.push(batch);
            }
            Err(e) => {
                let name = batch[0].1.nodes[0].profile.label();
                explore(format!("START of {core} for {name} failed: {e:#}"));
                on_result(batch[0].0, Err(Failure::not_tested(e)))
            }
        }
    }
}

/// Only for the experiment on Windows: writes down what went wrong.
fn explore(text: String) {
    use std::io::Write;
    let Some(path) = std::env::var_os("EXPLORE_LOG") else {
        return;
    };
    let (now, dir) = (
        chrono::Utc::now().format("%H:%M:%S%.3f"),
        paths::config_dir(),
    );
    let test = dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let line = format!("{now} {test} {}\n", text.replace(['\n', '\r'], " | "));
    if let Ok(mut file) = File::options().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
    }
}

/// Only for the experiment on Windows: who uses which UDP ports.
fn udp_in_use() -> String {
    let run = |program: &str, args: &[&str]| {
        let output = std::process::Command::new(program).args(args).output();
        output.map_or(String::new(), |o| {
            String::from_utf8_lossy(&o.stdout).into_owned()
        })
    };
    let mut ports: std::collections::BTreeMap<String, Vec<u16>> = Default::default();
    for line in run("netstat", &["-ano", "-p", "udp"]).lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if let ["UDP", address, _, pid] = words[..] {
            let port = address
                .rsplit(':')
                .next()
                .and_then(|p| p.parse::<u16>().ok());
            ports
                .entry(pid.to_string())
                .or_default()
                .extend(port.filter(|p| *p >= 49152));
        }
    }
    ports.retain(|_, ports| !ports.is_empty());
    let of = |(pid, ports): (&String, &Vec<u16>)| {
        let filter = format!("PID eq {pid}");
        let name = run("tasklist", &["/NH", "/FO", "CSV", "/FI", &filter]);
        let name = name
            .split(',')
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        let (first, last) = (ports.iter().min(), ports.iter().max());
        format!("{name} {pid}: {} ports {first:?} to {last:?}", ports.len())
    };
    ports.iter().map(of).collect::<Vec<_>>().join("; ")
}

fn probe_plan(
    server: &ProfileItem,
    stored: &[ProfileItem],
    subs: &[SubItem],
    config: &AppConfig,
) -> Result<Plan> {
    if server.config_type == ConfigType::Group {
        anyhow::bail!("Test the members of a group instead");
    }
    let (core, nodes) = plan::resolve(server, stored, subs, config.core.default_core)?;
    if server.raw_config(core).is_some_and(manager::is_full_config) {
        anyhow::bail!("A complete custom config can only be tested by connecting to it");
    }
    manager::find_binary(core, config)?;
    let plan = Plan {
        core,
        nodes,
        targets: Vec::new(),
        warnings: Vec::new(),
        route: Route {
            rules: Vec::new(),
            last: "proxy".to_string(),
            domain_strategy: "AsIs".to_string(),
        },
    };
    probe_config(core, &[(plan.clone(), 1)], config)?;
    Ok(plan)
}

fn probe_config(
    core: CoreType,
    plans: &[(Plan, u16)],
    config: &AppConfig,
) -> Result<serde_json::Value> {
    match core {
        CoreType::Singbox => singbox_config_gen::generate_probe(plans, config),
        _ => xray_config_gen::generate_probe(plans, config),
    }
}

/// Fails only when the core does not start; results of single servers go to `on_result`.
async fn probe_batch(
    core: CoreType,
    batch: &[(usize, Plan)],
    ports: &[u16],
    config: &AppConfig,
    run: &Run,
    on_result: &impl Fn(usize, TestResult),
) -> Result<()> {
    let plans: Vec<(Plan, u16)> = batch
        .iter()
        .zip(ports)
        .map(|((_, plan), port)| (plan.clone(), *port))
        .collect();
    let mut probe = Probe::start(core, &plans, config).await?;

    let mut results: FuturesUnordered<_> = batch
        .iter()
        .zip(ports)
        .map(|((index, plan), port)| async move {
            let result = run.test(&plan.nodes[0], *port, &config.ping).await;
            (*index, *port, result)
        })
        .collect();
    while let Some((index, port, mut result)) = results.next().await {
        if result.as_ref().is_err_and(Failure::is_no_answer) {
            if !matches!(probe.child.try_wait(), Ok(None)) {
                let reason = format!("{} stopped during the test", core);
                result = Err(Failure::NotTested(reason));
            } else if !net::accepts_locally(port) {
                let reason = "This computer cannot open more connections at the moment";
                result = Err(Failure::NotTested(reason.to_string()));
            }
        }
        if let Err(e) = &result {
            let node = batch
                .iter()
                .find(|(i, _)| *i == index)
                .map(|(_, p)| &p.nodes[0].profile);
            let name = node.map(|p| format!("{} at port {}", p.label(), p.port));
            let log = std::fs::read_to_string(&probe.files[1]).unwrap_or_default();
            let last: Vec<&str> = log.lines().rev().take(6).collect();
            explore(format!(
                "RESULT {core} {name:?}: {e:?}. Log, the latest first: {last:?}"
            ));
        }
        on_result(index, result);
    }
    Ok(())
}

/// All results of `real_delay_all`, in no particular order.
pub async fn real_delays(
    servers: &[ProfileItem],
    config: &AppConfig,
    quick: bool,
) -> Result<Vec<(usize, TestResult)>> {
    let results = RefCell::new(Vec::with_capacity(servers.len()));
    real_delay_all(servers, config, quick, |index, result| {
        results.borrow_mut().push((index, result));
    })
    .await?;
    Ok(results.into_inner())
}

/// Results with server ids in place of indices, as they are stored.
pub fn by_id(
    servers: &[ProfileItem],
    results: Vec<(usize, TestResult)>,
) -> Vec<(String, TestResult)> {
    let with_id = |(i, result): (usize, TestResult)| (servers[i].id.clone(), result);
    results.into_iter().map(with_id).collect()
}

/// Delays and indices of those that answered, the fastest first.
pub fn by_delay(results: &[(usize, TestResult)]) -> Vec<(u32, usize)> {
    let answered = results
        .iter()
        .filter_map(|(i, r)| Some((*r.as_ref().ok()?, *i)));
    let mut answered: Vec<_> = answered.collect();
    answered.sort_unstable();
    answered
}

/// Servers that failed their last test and that nothing else needs. Groups and complete
/// custom configs stay, because no test can tell whether those are dead.
pub fn dead_servers<'a>(
    servers: &'a [ProfileItem],
    subs: &[SubItem],
    rulesets: &[RoutingRuleset],
    in_use: &[String],
) -> Vec<&'a ProfileItem> {
    let custom = |s: &ProfileItem| {
        let raw = [&s.raw_xray, &s.raw_singbox];
        raw.into_iter().flatten().any(manager::is_full_config)
    };
    let of_servers = servers.iter().map(|s| (&s.via, &s.exit));
    let of_subs = subs.iter().map(|s| (&s.via, &s.exit));
    let chained: HashSet<&String> = of_servers
        .chain(of_subs)
        .flat_map(|(via, exit)| [via, exit])
        .flatten()
        .collect();
    let in_route = |s: &ProfileItem| rulesets.iter().any(|r| r.uses_server(&s.id));
    servers
        .iter()
        .filter(|s| s.test_failed && s.config_type != ConfigType::Group && !custom(s))
        .filter(|s| !in_use.contains(&s.id) && !chained.contains(&s.id) && !in_route(s))
        .collect()
}

/// Every test core shares this lock, also those of other windows. Whoever gets it alone knows
/// that no test is running. It is free again when a program is ended by force.
fn lock_file() -> std::io::Result<File> {
    File::create(paths::config_dir().join(".probe.lock"))
}

/// Deletes the files of tests that were ended by force. They hold the access data of servers.
pub fn remove_leftovers() {
    let Ok(lock) = lock_file() else { return };
    if lock.try_lock().is_err() {
        return;
    }
    for dir in [paths::config_dir(), paths::log_dir()] {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with("probe-") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// A core process that is stopped and cleaned up when dropped.
struct Probe {
    child: std::process::Child,
    files: [std::path::PathBuf; 2],
    _lock: Option<File>,
}

impl Probe {
    async fn start(core: CoreType, plans: &[(Plan, u16)], config: &AppConfig) -> Result<Self> {
        let binary = manager::find_binary(core, config)?;
        // A disk that cannot lock files is no reason to fail, only old files are kept there
        let lock = lock_file().and_then(|file| file.lock_shared().map(|_| file));
        let name = format!("probe-{}", uuid::Uuid::new_v4().simple());
        let config_path = paths::config_dir().join(format!("{}.json", name));
        let log = paths::log_dir().join(format!("{}.log", name));
        manager::write_config(&config_path, &probe_config(core, plans, config)?)?;
        let child = match manager::spawn(core, &binary, &config_path, &log) {
            Ok(child) => child,
            Err(e) => {
                let _ = std::fs::remove_file(&config_path);
                return Err(e);
            }
        };
        let mut probe = Self {
            child,
            files: [config_path, log],
            _lock: lock.ok(),
        };
        // Not a blocking wait: other tests are running, and Ctrl+C has to end this core too
        let started = Instant::now();
        // Xray opens its ports in random order, so one that is open says nothing about the others
        for (_, port) in plans {
            let answers = || net::accepts_locally(*port);
            while !manager::is_ready(&mut probe.child, answers, &probe.files[1], started)? {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        Ok(probe)
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for file in &self.files {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// Local ports for a test core. The same numbers are held for UDP until the test is over, so
/// that no other v2rayr picks them. The core would not notice: Xray shares its ports.
struct Ports {
    numbers: Vec<u16>,
    _held: Vec<UdpSocket>,
}

impl Ports {
    fn reserve(count: usize) -> Result<Self> {
        // Another start each time, Windows frees the ports of a core a moment after it ended
        let start = uuid::Uuid::new_v4().as_u128() as usize % PROBE_PORTS.len();
        Self::reserve_from(start, count)
    }

    fn reserve_from(start: usize, count: usize) -> Result<Self> {
        let (mut numbers, mut held) = (Vec::new(), Vec::new());
        for port in PROBE_PORTS.cycle().skip(start).take(PROBE_PORTS.len()) {
            if numbers.len() == count {
                break;
            }
            // Held before it is looked at, so that two v2rayr cannot both find it unused
            let Ok(socket) = UdpSocket::bind(("127.0.0.1", port)) else {
                continue;
            };
            if net::is_unused(port) {
                numbers.push(port);
                held.push(socket);
            }
        }
        if numbers.len() != count {
            explore(format!(
                "NO PORTS for {count}: UDP in use: {}",
                udp_in_use()
            ));
        }
        anyhow::ensure!(numbers.len() == count, "No free local ports");
        Ok(Self {
            numbers,
            _held: held,
        })
    }
}

/// The second request reuses the connection, so the better of the two is the plain round trip.
async fn delay_through(port: u16, url: &str, timeout_secs: u64) -> Result<u32> {
    let client = http::client(Some(port))?
        .timeout(Duration::from_secs(timeout_secs.max(1)))
        .build()?;
    let first = timed_request(&client, url).await?;
    Ok(timed_request(&client, url)
        .await
        .unwrap_or(first)
        .min(first))
}

async fn timed_request(client: &reqwest::Client, url: &str) -> Result<u32> {
    let start = Instant::now();
    let response = client.get(url).send().await.map_err(|e| {
        explore(format!("REQUEST failed: {e:?}"));
        anyhow::anyhow!(if e.is_timeout() { "timeout" } else { "failed" })
    })?;
    if response.status().is_server_error() {
        anyhow::bail!("HTTP {}", response.status().as_u16());
    }
    response.bytes().await?;
    Ok(start.elapsed().as_millis().max(1) as u32)
}

/// Delay of one HTTP request through the running core.
pub async fn http_ping(socks_port: u16, url: &str, timeout_secs: u64) -> Result<u32> {
    let client = http::client(Some(socks_port))?
        .timeout(Duration::from_secs(timeout_secs.max(1)))
        .build()?;
    timed_request(&client, url).await
}

/// Downloads through a local SOCKS port for at most ten seconds and returns MB/s.
pub async fn download_speed_test(socks_port: u16, test_url: Option<&str>) -> Result<f64> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let client = http::client(Some(socks_port))?.build()?;
    let request = client.get(test_url.unwrap_or(DEFAULT_TEST_URL)).send();
    let response = tokio::time::timeout_at(deadline, request)
        .await
        .context("timeout")??
        .error_for_status()?;

    let start = Instant::now();
    let mut stream = response.bytes_stream();
    let mut bytes = 0;
    while let Ok(Some(chunk)) = tokio::time::timeout_at(deadline, stream.next()).await {
        bytes += chunk?.len();
    }
    if bytes == 0 {
        anyhow::bail!("Nothing was downloaded");
    }
    Ok(bytes as f64 / (1024.0 * 1024.0) / start.elapsed().as_secs_f64().max(0.001))
}

/// Download speed of any server, through a core of its own.
pub async fn server_speed(
    server: &ProfileItem,
    config: &AppConfig,
    test_url: Option<&str>,
) -> Result<f64> {
    let (stored, subs) = (storage::load_servers()?, storage::load_subscriptions()?);
    let plan = probe_plan(server, &stored, &subs, config)?;
    let ports = Ports::reserve(1)?;
    let port = ports.numbers[0];
    let core = plan.core;
    let _probe = Probe::start(core, &[(plan, port)], config).await?;
    download_speed_test(port, test_url).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Mutex;

    #[test]
    fn pings_ipv4_and_ipv6_in_parallel() {
        let v4 = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut servers = vec![ProfileItem::new(
            ConfigType::VLESS,
            "127.0.0.1".into(),
            v4.local_addr().unwrap().port(),
        )];
        let v6 = TcpListener::bind("[::1]:0");
        if let Ok(v6) = &v6 {
            let port = v6.local_addr().unwrap().port();
            servers.push(ProfileItem::new(ConfigType::VLESS, "[::1]".into(), port));
        }
        let results = Mutex::new(vec![None; servers.len()]);
        tcp_ping_all(&servers, &[], 2, 1000, |i, ms| {
            results.lock().unwrap()[i] = ms.ok();
        });
        assert!(results.into_inner().unwrap().iter().all(Option::is_some));
    }

    #[test]
    fn only_dead_servers_nobody_needs_are_removed() {
        let dead = |name: &str| {
            let mut s = ProfileItem::new(ConfigType::VLESS, name.into(), 1);
            s.id = name.into();
            s.test_failed = true;
            s
        };
        let mut untested = dead("untested");
        untested.test_failed = false;
        let mut group = dead("group");
        group.config_type = ConfigType::Group;
        let mut custom = dead("custom");
        custom.raw_xray = Some(serde_json::json!({"outbounds": []}));
        let mut chained = dead("chained");
        chained.via = Some("front".into());
        let servers = [
            dead("dead"),
            untested,
            group,
            custom,
            chained,
            dead("front"),
            dead("active"),
        ];
        let found = dead_servers(&servers, &[], &[], &["active".to_string()]);
        let names: Vec<&str> = found.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(names, ["dead", "chained"]);

        let mut sub = SubItem::new("https://s".into(), "s".into());
        sub.exit = Some("dead".into());
        let found = dead_servers(&servers, &[sub], &[], &["active".to_string()]);
        assert_eq!(found.len(), 1);

        let mut route = RoutingRuleset::new("r");
        route.final_outbound = "server-chained".into();
        let found = dead_servers(&servers, &[], &[route], &["active".to_string()]);
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn no_port_is_handed_out_twice() {
        let first = Ports::reserve(100).unwrap();
        // The TCP ports are free again, so the system may offer them
        let second = Ports::reserve(100).unwrap();
        let all: HashSet<u16> = [first.numbers, second.numbers]
            .concat()
            .into_iter()
            .collect();
        assert_eq!(all.len(), 200);
        let port = second._held[0].local_addr().unwrap().port();
        assert!(UdpSocket::bind(("127.0.0.1", port)).is_err());
    }

    #[test]
    fn a_long_block_of_reserved_ports_is_skipped() {
        let block = PROBE_PORTS.take(150);
        let _block: Vec<_> = block.map(|p| UdpSocket::bind(("127.0.0.1", p))).collect();
        assert_eq!(Ports::reserve_from(0, 3).unwrap().numbers.len(), 3);
    }
}
