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
            Self::Singbox => Some(Self::Mihomo),
            Self::Mihomo => None,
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
            Self::Hysteria2 => "hysteria2",
            Self::Tuic => "tuic",
        }
    }

    /// Returns true if this protocol requires sing-box core.
    pub fn requires_singbox(&self) -> bool {
        matches!(self, Self::Hysteria2 | Self::Tuic)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Network {
    Tcp,
    Kcp,
    Ws,
    H2,
    HttpUpgrade,
    Quic,
    Grpc,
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
        }
    }
}

impl Default for Network {
    fn default() -> Self {
        Self::Tcp
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum StreamSecurity {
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

impl Default for StreamSecurity {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileItem {
    pub id: String,
    pub config_type: ConfigType,
    pub remarks: String,
    pub address: String,
    pub port: u16,

    // Auth
    pub password: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,

    // Transport
    #[serde(default)]
    pub network: Network,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,

    // TLS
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

    // Reality
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spider_x: Option<String>,

    // VLESS flow control (e.g. "xtls-rprx-vision" for Reality)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow: Option<String>,

    // Mux
    #[serde(default)]
    pub mux_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mux_concurrency: Option<u16>,

    // Multi-core
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_override: Option<CoreType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_xray: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_singbox: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_mihomo: Option<serde_json::Value>,

    // Hysteria2/TUIC fields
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

    // Metadata
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    #[serde(default)]
    pub sort_order: i32,
    pub created_at: i64,
    pub updated_at: i64,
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
            subscription_id: None,
            latency: None,
            speed: None,
            sort_order: 0,
            created_at: now,
            updated_at: now,
        }
    }

    /// Returns a display label: remarks if set, otherwise address:port.
    pub fn label(&self) -> String {
        if self.remarks.is_empty() {
            format!("{}:{}", self.address, self.port)
        } else {
            self.remarks.clone()
        }
    }

    /// Returns the effective core for this server: core_override if set,
    /// or Singbox if the protocol requires it, otherwise the given default.
    pub fn effective_core(&self, default_core: CoreType) -> CoreType {
        if let Some(core) = self.core_override {
            return core;
        }
        if self.config_type.requires_singbox() {
            return CoreType::Singbox;
        }
        default_core
    }

    /// Returns true if a raw config exists for any core.
    pub fn has_raw_config(&self) -> bool {
        self.raw_xray.is_some() || self.raw_singbox.is_some() || self.raw_mihomo.is_some()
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
