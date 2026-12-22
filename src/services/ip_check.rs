use crate::utils::http;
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
    let mut builder = http::client(proxy_port)?.timeout(Duration::from_secs(10));
    if proxy_port.is_none() {
        builder = builder.no_proxy();
    }
    let client = builder.build()?;

    let info = client
        .get("https://api.ip.sb/geoip")
        .send()
        .await?
        .error_for_status()?
        .json::<IpInfo>()
        .await?;

    Ok(info)
}
