use anyhow::Result;
use std::net::TcpStream;
use std::time::{Duration, Instant};

const HTTP_PING_URL: &str = "https://www.google.com/generate_204";

const DEFAULT_TEST_URL: &str = "http://cachefly.cachefly.net/10mb.test";

/// TCP ping a host:port and return latency in milliseconds.
/// Supports both IP addresses and domain names via DNS resolution.
pub fn tcp_ping(address: &str, port: u16, timeout_ms: u64) -> Option<u128> {
    use std::net::ToSocketAddrs;

    let addr = format!("{}:{}", address, port);
    let timeout = Duration::from_millis(timeout_ms);

    // Resolve DNS (supports both IP and domain names)
    let socket_addr = addr.to_socket_addrs().ok()?.next()?;

    let start = Instant::now();
    match TcpStream::connect_timeout(&socket_addr, timeout) {
        Ok(_) => Some(start.elapsed().as_millis()),
        Err(_) => None,
    }
}

/// TCP ping multiple times and return average latency.
pub fn tcp_ping_avg(address: &str, port: u16, count: u32, timeout_ms: u64) -> Option<u32> {
    let mut times: Vec<u128> = Vec::new();
    for _ in 0..count {
        if let Some(ms) = tcp_ping(address, port, timeout_ms) {
            times.push(ms);
        }
    }
    if times.is_empty() {
        None
    } else {
        Some((times.iter().sum::<u128>() / times.len() as u128) as u32)
    }
}

/// Download speed test through a SOCKS5 proxy.
/// Returns speed in MB/s.
pub async fn download_speed_test(
    socks_port: u16,
    test_url: Option<&str>,
) -> Result<f64> {
    let url = test_url.unwrap_or(DEFAULT_TEST_URL);
    let proxy = reqwest::Proxy::all(format!("socks5://127.0.0.1:{}", socks_port))?;

    let client = reqwest::Client::builder()
        .proxy(proxy)
        .timeout(Duration::from_secs(30))
        .build()?;

    let start = Instant::now();
    let resp = client.get(url).send().await?;
    let bytes = resp.bytes().await?;
    let elapsed = start.elapsed();

    let mb = bytes.len() as f64 / (1024.0 * 1024.0);
    let seconds = elapsed.as_secs_f64();

    if seconds > 0.0 {
        Ok(mb / seconds)
    } else {
        Ok(0.0)
    }
}

/// HTTP ping through a SOCKS5 proxy. Returns round-trip latency in milliseconds.
/// Uses Google's generate_204 endpoint by default.
pub async fn http_ping(socks_port: u16, url: Option<&str>) -> Result<u32> {
    let target = url.unwrap_or(HTTP_PING_URL);
    let proxy = reqwest::Proxy::all(format!("socks5://127.0.0.1:{}", socks_port))?;
    let client = reqwest::Client::builder()
        .proxy(proxy)
        .timeout(Duration::from_secs(10))
        .user_agent("v2rayr-cli")
        .build()?;

    let start = Instant::now();
    client.get(target).send().await?;
    Ok(start.elapsed().as_millis() as u32)
}
