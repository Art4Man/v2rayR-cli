use anyhow::Result;
use serde::Deserialize;
use std::time::Duration;

#[derive(Debug, Deserialize)]
pub struct IpInfo {
    pub ip: String,
    pub country: Option<String>,
    pub city: Option<String>,
    pub organization: Option<String>,
}

impl IpInfo {
    pub fn display(&self) -> String {
        let mut parts = vec![self.ip.clone()];
        let location: Vec<&str> = [self.city.as_deref(), self.country.as_deref()]
            .iter()
            .flatten()
            .copied()
            .collect();
        if !location.is_empty() {
            parts.push(format!("({})", location.join(", ")));
        }
        if let Some(ref org) = self.organization {
            parts.push(format!("— {}", org));
        }
        parts.join(" ")
    }
}

pub async fn check_ip(proxy_port: Option<u16>) -> Result<IpInfo> {
    let client = if let Some(port) = proxy_port {
        let proxy = reqwest::Proxy::all(format!("socks5://127.0.0.1:{}", port))?;
        reqwest::Client::builder()
            .proxy(proxy)
            .timeout(Duration::from_secs(10))
            .user_agent("v2rayr-cli")
            .build()?
    } else {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent("v2rayr-cli")
            .build()?
    };

    let info = client
        .get("https://api.ip.sb/geoip")
        .send()
        .await?
        .json::<IpInfo>()
        .await?;

    Ok(info)
}
