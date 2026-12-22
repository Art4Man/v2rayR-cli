use crate::core::plan::{self, Plan};
use crate::core::{manager, singbox_config_gen, xray_config_gen};
use crate::models::app_config::AppConfig;
use crate::models::profile::{ConfigType, CoreType, ProfileItem};
use crate::services::storage;
use crate::utils::{http, paths};
use anyhow::{Context, Result};
use futures_util::StreamExt;
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const DEFAULT_TEST_URL: &str = "https://speed.cloudflare.com/__down?bytes=25000000";
const PARALLEL_TESTS: usize = 32;
/// Servers tested by one core process.
const PROBE_BATCH: usize = 100;

/// TCP connect time in milliseconds, name resolution excluded.
pub fn tcp_ping(address: &str, port: u16, timeout_ms: u64) -> Option<u32> {
    let host = address.trim_matches(['[', ']']);
    let timeout = Duration::from_millis(timeout_ms.max(1));
    let targets: Vec<SocketAddr> = (host, port).to_socket_addrs().ok()?.collect();
    // A host may have an unreachable IPv6 address next to a working IPv4 one
    targets.iter().take(3).find_map(|target| {
        let start = Instant::now();
        TcpStream::connect_timeout(target, timeout)
            .ok()
            .map(|_| start.elapsed().as_millis().max(1) as u32)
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
    )
}

/// Pings many servers at once. `on_result` gets the index into `servers`.
pub fn tcp_ping_all(
    servers: &[ProfileItem],
    count: u32,
    timeout_ms: u64,
    on_result: impl Fn(usize, Option<u32>) + Sync,
) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..PARALLEL_TESTS.min(servers.len()) {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(server) = servers.get(index) else {
                    break;
                };
                let latency = supports_tcp_ping(server)
                    .then(|| tcp_ping_avg(&server.address, server.port, count, timeout_ms))
                    .flatten();
                on_result(index, latency);
            });
        }
    });
}

/// Measures the delay of a real HTTP request through each server, which also proves that
/// credentials and transport work. Runs separate core processes, so the current connection
/// is not touched.
pub async fn real_delay_all(
    servers: &[ProfileItem],
    config: &AppConfig,
    on_result: impl Fn(usize, Result<u32>),
) -> Result<()> {
    let stored = storage::load_servers()?;
    let mut xray = Vec::new();
    let mut singbox = Vec::new();
    for (index, server) in servers.iter().enumerate() {
        match probe_plan(server, &stored, config) {
            Ok(plan) if plan.core == CoreType::Singbox => singbox.push((index, plan)),
            Ok(plan) => xray.push((index, plan)),
            Err(e) => on_result(index, Err(e)),
        }
    }

    for (core, tests) in [(CoreType::Xray, xray), (CoreType::Singbox, singbox)] {
        let mut batches: Vec<Vec<(usize, Plan)>> =
            tests.chunks(PROBE_BATCH).map(<[_]>::to_vec).collect();
        while let Some(mut batch) = batches.pop() {
            match probe_batch(core, &batch, config, &on_result).await {
                Ok(()) => {}
                // One server the core rejects must not spoil the others: narrow it down
                Err(_) if batch.len() > 1 => {
                    let rest = batch.split_off(batch.len() / 2);
                    batches.push(rest);
                    batches.push(batch);
                }
                Err(e) => on_result(batch[0].0, Err(e)),
            }
        }
    }
    Ok(())
}

fn probe_plan(server: &ProfileItem, stored: &[ProfileItem], config: &AppConfig) -> Result<Plan> {
    if server.config_type == ConfigType::Group {
        anyhow::bail!("Test the members of a group instead");
    }
    let (core, nodes) = plan::resolve(server, stored, config.core.default_core)?;
    if server.raw_config(core).is_some_and(manager::is_full_config) {
        anyhow::bail!("A complete custom config can only be tested by connecting to it");
    }
    manager::find_binary(core, config)?;
    let plan = Plan {
        core,
        nodes,
        rules: Vec::new(),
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
    config: &AppConfig,
    on_result: &impl Fn(usize, Result<u32>),
) -> Result<()> {
    let ports = free_ports(batch.len())?;
    let plans: Vec<(Plan, u16)> = batch
        .iter()
        .zip(&ports)
        .map(|((_, plan), port)| (plan.clone(), *port))
        .collect();
    let probe = Probe::start(core, &plans, config)?;

    let (url, timeout) = (
        config.ping.effective_url(),
        config.ping.http_ping_timeout_secs,
    );
    futures_util::stream::iter(batch.iter().zip(ports))
        .map(|((index, _), port)| async move { (*index, delay_through(port, url, timeout).await) })
        .buffer_unordered(PARALLEL_TESTS)
        .for_each(|(index, result)| async move { on_result(index, result) })
        .await;
    drop(probe);
    Ok(())
}

/// A core process that is stopped and cleaned up when dropped.
struct Probe {
    child: std::process::Child,
    files: [std::path::PathBuf; 2],
}

impl Probe {
    fn start(core: CoreType, plans: &[(Plan, u16)], config: &AppConfig) -> Result<Self> {
        let binary = manager::find_binary(core, config)?;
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
        };
        let last_port = plans.last().map(|p| p.1);
        manager::wait_for_port(&mut probe.child, last_port, &probe.files[1])?;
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

fn free_ports(count: usize) -> Result<Vec<u16>> {
    let listeners = (0..count)
        .map(|_| TcpListener::bind(("127.0.0.1", 0)))
        .collect::<std::io::Result<Vec<_>>>()
        .context("No free local ports")?;
    listeners
        .iter()
        .map(|l| Ok(l.local_addr()?.port()))
        .collect()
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
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!(if e.is_timeout() { "timeout" } else { "failed" }))?;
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

/// Downloads through the running core for at most ten seconds and returns MB/s.
pub async fn download_speed_test(socks_port: u16, test_url: Option<&str>) -> Result<f64> {
    let client = http::client(Some(socks_port))?.build()?;
    let response = client
        .get(test_url.unwrap_or(DEFAULT_TEST_URL))
        .timeout(Duration::from_secs(60))
        .send()
        .await?
        .error_for_status()?;

    let start = Instant::now();
    let mut stream = response.bytes_stream();
    let mut bytes = 0;
    while start.elapsed() < Duration::from_secs(10) {
        match tokio::time::timeout(Duration::from_secs(10), stream.next()).await {
            Ok(Some(chunk)) => bytes += chunk?.len(),
            Ok(None) => break,
            Err(_) => anyhow::bail!("The download stalled"),
        }
    }
    if bytes == 0 {
        anyhow::bail!("Nothing was downloaded");
    }
    Ok(bytes as f64 / (1024.0 * 1024.0) / start.elapsed().as_secs_f64().max(0.001))
}

#[cfg(test)]
mod tests {
    use super::*;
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
        tcp_ping_all(&servers, 2, 1000, |i, ms| {
            results.lock().unwrap()[i] = ms;
        });
        assert!(results.into_inner().unwrap().iter().all(Option::is_some));
    }
}
