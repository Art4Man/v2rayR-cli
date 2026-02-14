use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ConfigType {
    VMess,
    VLESS,
    Shadowsocks,
    Trojan,
    Socks,
    Http,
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
        }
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

    // Mux
    #[serde(default)]
    pub mux_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mux_concurrency: Option<u16>,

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
            mux_enabled: false,
            mux_concurrency: None,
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
}
