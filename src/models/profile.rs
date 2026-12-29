use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum CoreType {
    #[default]
    Xray,
    Singbox,
    Mihomo,
}

impl fmt::Display for CoreType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Xray => write!(f, "xray"),
            Self::Singbox => write!(f, "sing-box"),
            Self::Mihomo => write!(f, "mihomo"),
        }
    }
}

impl CoreType {
    pub fn next(self) -> Option<Self> {
        match self {
            Self::Xray => Some(Self::Singbox),
            Self::Singbox | Self::Mihomo => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Xray => "xray",
            Self::Singbox => "sing-box",
            Self::Mihomo => "mihomo",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ConfigType {
    VMess,
    VLESS,
    Shadowsocks,
    Trojan,
    Socks,
    Http,
    Hysteria2,
    Tuic,
    WireGuard,
    AnyTls,
    Group,
}

impl fmt::Display for ConfigType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::VMess => write!(f, "vmess"),
            Self::VLESS => write!(f, "vless"),
            Self::Shadowsocks => write!(f, "ss"),
            Self::Trojan => write!(f, "trojan"),
            Self::Socks => write!(f, "socks"),
            Self::Http => write!(f, "http"),
            Self::Hysteria2 => write!(f, "hysteria2"),
            Self::Tuic => write!(f, "tuic"),
            Self::WireGuard => write!(f, "wireguard"),
            Self::AnyTls => write!(f, "anytls"),
            Self::Group => write!(f, "group"),
        }
    }
}

impl ConfigType {
    /// Returns the xray-core protocol string.
    pub fn xray_protocol(&self) -> &str {
        match self {
            Self::VMess => "vmess",
            Self::VLESS => "vless",
            Self::Shadowsocks => "shadowsocks",
            Self::Trojan => "trojan",
            Self::Socks => "socks",
            Self::Http => "http",
            Self::Hysteria2 => "hysteria",
            Self::Tuic => "tuic",
            Self::WireGuard => "wireguard",
            Self::AnyTls => "anytls",
            Self::Group => "group",
        }
    }

    /// Returns true if this protocol requires sing-box core.
    pub fn requires_singbox(&self) -> bool {
        matches!(self, Self::Hysteria2 | Self::Tuic | Self::AnyTls)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Network {
    #[default]
    Tcp,
    Kcp,
    Ws,
    H2,
    HttpUpgrade,
    Quic,
    Grpc,
    Xhttp,
}

impl fmt::Display for Network {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp => write!(f, "tcp"),
            Self::Kcp => write!(f, "kcp"),
            Self::Ws => write!(f, "ws"),
            Self::H2 => write!(f, "h2"),
            Self::HttpUpgrade => write!(f, "httpupgrade"),
            Self::Quic => write!(f, "quic"),
            Self::Grpc => write!(f, "grpc"),
            Self::Xhttp => write!(f, "xhttp"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum StreamSecurity {
    #[default]
    None,
    Tls,
    Reality,
}

impl fmt::Display for StreamSecurity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => write!(f, "none"),
            Self::Tls => write!(f, "tls"),
            Self::Reality => write!(f, "reality"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfileItem {
    pub id: String,
    pub config_type: ConfigType,
    pub remarks: String,
    pub address: String,
    pub port: u16,

    pub password: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,

    #[serde(default)]
    pub network: Network,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,

    #[serde(default)]
    pub stream_security: StreamSecurity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sni: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alpn: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub allow_insecure: bool,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spider_x: Option<String>,

    // VLESS flow control (e.g. "xtls-rprx-vision" for Reality)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow: Option<String>,

    #[serde(default)]
    pub mux_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mux_concurrency: Option<u16>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_override: Option<CoreType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_xray: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_singbox: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_mihomo: Option<serde_json::Value>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obfs: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obfs_password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up_mbps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub down_mbps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub congestion_control: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub udp_relay_mode: Option<String>,

    /// TUIC user id (the TUIC password lives in `password`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    /// VLESS post-quantum encryption string; `none` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encryption: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xhttp_extra: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_cert_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ech: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mldsa65_verify: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grpc_authority: Option<String>,
    /// Hysteria2 port hopping, e.g. `20000-30000`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hop_ports: Option<String>,
    /// SIP002 plugin string, e.g. `obfs-local;obfs=http`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ss_plugin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wg_address: Option<String>,
    /// Three comma separated bytes (Cloudflare WARP).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wg_reserved: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wg_preshared_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wg_mtu: Option<u32>,
    /// Seconds between packets that keep a NAT mapping open; off when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wg_keepalive: Option<u16>,
    /// Id of a server this one is dialed through (proxy chain).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// Id of a server that is dialed through this one, so that sites see its address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<String>,
    /// Server ids belonging to a `ConfigType::Group`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    /// Subscription whose servers all belong to a `ConfigType::Group`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_sub: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency: Option<u32>,
    /// The server did not answer in its last test while others did, or while it was in use.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub test_failed: bool,
    /// Unix time of the last delay test
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tested_at: Option<i64>,
    /// Download speed in MB/s
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    #[serde(default)]
    pub sort_order: i32,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Orders for server lists. Servers without a value come last.
#[derive(Debug, Clone, Copy, PartialEq, Default, clap::ValueEnum)]
pub enum SortMode {
    #[default]
    #[value(skip)]
    Default,
    Name,
    Latency,
    Speed,
    Protocol,
}

impl SortMode {
    pub fn next(self) -> Self {
        match self {
            Self::Default => Self::Name,
            Self::Name => Self::Latency,
            Self::Latency => Self::Speed,
            Self::Speed => Self::Protocol,
            Self::Protocol => Self::Default,
        }
    }

    pub fn compare(self, a: &ProfileItem, b: &ProfileItem) -> std::cmp::Ordering {
        match self {
            Self::Default => std::cmp::Ordering::Equal,
            Self::Name => a.label().to_lowercase().cmp(&b.label().to_lowercase()),
            Self::Latency => {
                let key = |s: &ProfileItem| (s.latency.is_none(), s.latency, s.test_failed);
                key(a).cmp(&key(b))
            }
            Self::Speed => {
                let key = |s: &ProfileItem| s.speed.unwrap_or(-1.0);
                key(b).total_cmp(&key(a))
            }
            Self::Protocol => a.config_type.to_string().cmp(&b.config_type.to_string()),
        }
    }
}

impl ProfileItem {
    pub fn new(config_type: ConfigType, address: String, port: u16) -> Self {
        let now = chrono::Utc::now().timestamp();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            config_type,
            remarks: String::new(),
            address,
            port,
            password: String::new(),
            username: None,
            network: Network::default(),
            header_type: None,
            host: None,
            path: None,
            stream_security: StreamSecurity::default(),
            sni: None,
            alpn: None,
            fingerprint: None,
            allow_insecure: false,
            public_key: None,
            short_id: None,
            spider_x: None,
            flow: None,
            mux_enabled: false,
            mux_concurrency: None,
            core_override: None,
            raw_xray: None,
            raw_singbox: None,
            raw_mihomo: None,
            obfs: None,
            obfs_password: None,
            up_mbps: None,
            down_mbps: None,
            congestion_control: None,
            udp_relay_mode: None,
            uuid: None,
            encryption: None,
            xhttp_extra: None,
            pinned_cert_sha256: None,
            ech: None,
            mldsa65_verify: None,
            grpc_authority: None,
            hop_ports: None,
            ss_plugin: None,
            wg_address: None,
            wg_reserved: None,
            wg_preshared_key: None,
            wg_mtu: None,
            wg_keepalive: None,
            via: None,
            exit: None,
            members: Vec::new(),
            member_sub: None,
            subscription_id: None,
            latency: None,
            test_failed: false,
            tested_at: None,
            speed: None,
            sort_order: 0,
            created_at: now,
            updated_at: now,
        }
    }

    /// Returns a display label: remarks if set, otherwise address:port.
    pub fn label(&self) -> String {
        let label = match self.remarks.as_str() {
            "" => format!("{}:{}", self.address, self.port),
            remarks => remarks.to_string(),
        };
        label.replace(char::is_control, "")
    }

    /// Refuses a server that no core could connect to.
    pub fn check(&self) -> Result<()> {
        if self.config_type == ConfigType::Group {
            return Ok(());
        }
        ensure!(!self.address.trim().is_empty(), "The address is missing");
        ensure!(self.port != 0, "The port must not be 0");
        if self.raw_xray.is_some() || self.raw_singbox.is_some() {
            return Ok(());
        }
        let (secret, name) = match self.config_type {
            ConfigType::VMess | ConfigType::VLESS => (Some(&self.password), "ID (UUID)"),
            ConfigType::Tuic => (self.uuid.as_ref(), "ID (UUID)"),
            ConfigType::WireGuard => (Some(&self.password), "private key"),
            ConfigType::Trojan | ConfigType::AnyTls => (Some(&self.password), "password"),
            ConfigType::Shadowsocks
                if !matches!(self.username.as_deref(), Some("none" | "plain")) =>
            {
                (Some(&self.password), "password")
            }
            _ => return Ok(()),
        };
        ensure!(
            secret.is_some_and(|s| !s.is_empty()),
            "The {} is missing",
            name
        );
        Ok(())
    }

    /// The core this server runs on: the required one, otherwise the given default.
    pub fn effective_core(&self, default_core: CoreType) -> CoreType {
        self.required_core().map_or(default_core, |(core, _)| core)
    }

    /// The only core that can be used for this server, and why.
    ///
    /// Current Xray removed certificate-skipping, H2, QUIC, and unencrypted connections to
    /// public servers, and it never had Shadowsocks plugins. Only Xray can check a pinned
    /// certificate, so a pinned Hysteria2 server goes there.
    pub fn required_core(&self) -> Option<(CoreType, &'static str)> {
        if let Some(core) = self.core_override {
            return Some((core, "it is chosen for this server"));
        }
        let is_pinned = self.pinned_cert_sha256.is_some();
        let pinned_hysteria = self.config_type == ConfigType::Hysteria2 && is_pinned;
        let xray_transport = matches!(self.network, Network::Xhttp | Network::Kcp);
        let singbox = |reason| Some((CoreType::Singbox, reason));
        let xray = |reason| Some((CoreType::Xray, reason));
        if self.config_type.requires_singbox() && !pinned_hysteria {
            singbox("Xray cannot use its protocol")
        } else if self.ss_plugin.is_some() {
            singbox("Xray cannot use Shadowsocks plugins")
        } else if matches!(self.network, Network::H2 | Network::Quic) {
            singbox("Xray cannot use its transport")
        } else if !xray_transport && self.skips_cert_check() {
            singbox("Xray refuses servers with an unchecked certificate")
        } else if !xray_transport && self.is_unencrypted_to_public() {
            singbox("Xray refuses servers without encryption")
        } else if xray_transport {
            xray("sing-box cannot use its transport")
        } else if self.encryption.is_some() || self.mldsa65_verify.is_some() {
            xray("sing-box cannot use its encryption")
        } else if is_pinned {
            xray("sing-box cannot check its certificate")
        } else {
            None
        }
    }

    fn skips_cert_check(&self) -> bool {
        self.allow_insecure
            && self.pinned_cert_sha256.is_none()
            && self.stream_security == StreamSecurity::Tls
    }

    fn is_unencrypted_to_public(&self) -> bool {
        let is_local = match self.address.parse::<std::net::IpAddr>() {
            Ok(std::net::IpAddr::V4(ip)) => {
                ip.is_private() || ip.is_loopback() || ip.is_link_local()
            }
            Ok(std::net::IpAddr::V6(ip)) => {
                ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
            }
            Err(_) => is_local_name(&self.address),
        };
        matches!(self.config_type, ConfigType::VLESS | ConfigType::Trojan)
            && self.stream_security == StreamSecurity::None
            && self.encryption.is_none()
            && !is_local
    }

    /// Whether both profiles describe the same server. Names, test results and settings the
    /// user adds locally (core, chain, multiplexing, custom configs) do not count.
    pub fn same_endpoint(&self, other: &Self) -> bool {
        self.port == other.port
            && self.address == other.address
            && self.password == other.password
            && self.without_local_settings() == other.without_local_settings()
    }

    fn without_local_settings(&self) -> Self {
        Self {
            id: String::new(),
            remarks: String::new(),
            core_override: None,
            raw_xray: None,
            raw_singbox: None,
            raw_mihomo: None,
            via: None,
            exit: None,
            mux_enabled: false,
            mux_concurrency: None,
            subscription_id: None,
            latency: None,
            test_failed: false,
            tested_at: None,
            speed: None,
            sort_order: 0,
            created_at: 0,
            updated_at: 0,
            ..self.clone()
        }
    }

    /// Whether one of the two profiles can be deleted without losing anything.
    pub fn is_duplicate_of(&self, other: &Self) -> bool {
        self.same_endpoint(other)
            && self.via == other.via
            && self.exit == other.exit
            && self.core_override == other.core_override
            && self.raw_xray == other.raw_xray
            && self.raw_singbox == other.raw_singbox
    }

    /// Returns the raw config for the given core type, if any.
    pub fn raw_config(&self, core: CoreType) -> Option<&serde_json::Value> {
        match core {
            CoreType::Xray => self.raw_xray.as_ref(),
            CoreType::Singbox => self.raw_singbox.as_ref(),
            CoreType::Mihomo => self.raw_mihomo.as_ref(),
        }
    }
}

/// Names that Xray takes for a local network.
fn is_local_name(host: &str) -> bool {
    let host = host.to_lowercase();
    let endings = [".lan", ".local", ".localhost", ".internal", ".home.arpa"];
    // Anything with a colon is an IPv6 address in brackets
    !host.contains(['.', ':']) || endings.iter().any(|end| host.ends_with(end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_servers_without_encryption_need_singbox() {
        let core = |address: &str| {
            let server = ProfileItem::new(ConfigType::VLESS, address.into(), 443);
            server.effective_core(CoreType::Xray)
        };
        for address in ["203.0.113.5", "example.com", "plan.example", "2606:4700::1"] {
            assert_eq!(core(address), CoreType::Singbox, "{address}");
        }
        for address in ["192.168.1.4", "fd00::1", "router", "nas.LAN", "a.home.arpa"] {
            assert_eq!(core(address), CoreType::Xray, "{address}");
        }
    }

    #[test]
    fn servers_without_a_value_come_last() {
        let server = |name: &str, latency, test_failed, speed| {
            let mut s = ProfileItem::new(ConfigType::VLESS, "h".into(), 1);
            s.remarks = name.into();
            (s.latency, s.test_failed, s.speed) = (latency, test_failed, speed);
            s
        };
        let mut servers = [
            server("failed", None, true, None),
            server("untested", None, false, None),
            server("Slow", Some(300), false, Some(9.5)),
            server("fast", Some(20), false, Some(1.0)),
        ];
        let mut order = |by: SortMode| -> Vec<String> {
            servers.sort_by(|a, b| by.compare(a, b));
            servers.iter().map(ProfileItem::label).collect()
        };
        let by_latency = ["fast", "Slow", "untested", "failed"];
        assert_eq!(order(SortMode::Latency), by_latency);
        assert_eq!(order(SortMode::Default), by_latency);
        assert_eq!(order(SortMode::Speed)[..2], ["Slow", "fast"]);
        let by_name = ["failed", "fast", "Slow", "untested"];
        assert_eq!(order(SortMode::Name), by_name);
    }
}
