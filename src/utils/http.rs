use anyhow::Result;
use std::time::Duration;

/// HTTP client, optionally going through the local SOCKS port.
/// `socks5h` leaves name resolution to the proxy, so a poisoned local DNS does not matter.
pub fn client(proxy_port: Option<u16>) -> Result<reqwest::ClientBuilder> {
    let mut builder = reqwest::Client::builder()
        .user_agent(concat!("v2rayr-cli/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15));
    if let Some(port) = proxy_port {
        builder = builder.proxy(reqwest::Proxy::all(format!(
            "socks5h://127.0.0.1:{}",
            port
        ))?);
    }
    Ok(builder)
}
