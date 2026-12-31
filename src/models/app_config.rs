use crate::models::profile::CoreType;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    #[serde(default)]
    pub inbound: InboundConfig,
    #[serde(default)]
    pub core: CoreConfig,
    #[serde(default)]
    pub dns: DnsConfig,
    #[serde(default)]
    pub general: GeneralConfig,
    #[serde(default)]
    pub routing: RoutingPrefs,
    #[serde(default)]
    pub fragment: FragmentConfig,
    #[serde(default)]
    pub ping: PingConfig,
    #[serde(default)]
    pub logging: LoggingConfig,
}

pub const LOG_LEVELS: &[&str] = &["debug", "info", "warning", "error", "none"];
pub const QUERY_STRATEGIES: &[&str] = &["UseIP", "UseIPv4", "UseIPv6"];
/// Columns of the server list in the terminal app, besides the name
pub const COLUMNS: &[&str] = &[
    "address",
    "type",
    "subscription",
    "core",
    "delay",
    "speed",
    "down_today",
    "up_today",
    "down_total",
    "up_total",
];
pub const DOMAIN_STRATEGIES: &[&str] = &["AsIs", "IPIfNonMatch", "IPOnDemand"];

impl AppConfig {
    /// Checks values that serde accepts but the cores would not.
    pub fn validate(&self) -> anyhow::Result<()> {
        let one_of = |key: &str, value: &str, valid: &[&str]| {
            if valid.contains(&value) {
                return Ok(());
            }
            anyhow::bail!("Invalid {}: '{}'. Valid: {}", key, value, valid.join(", "))
        };
        one_of("core.log_level", &self.core.log_level, LOG_LEVELS)?;
        one_of(
            "dns.query_strategy",
            &self.dns.query_strategy,
            QUERY_STRATEGIES,
        )?;
        one_of(
            "routing.domain_strategy",
            &self.routing.domain_strategy,
            DOMAIN_STRATEGIES,
        )?;
        for protocol in &self.inbound.dest_override {
            one_of(
                "inbound.dest_override",
                protocol,
                &["http", "tls", "quic", "fakedns"],
            )?;
        }
        for column in &self.general.columns {
            one_of("general.columns", column, COLUMNS)?;
        }
        let login = [
            self.inbound.lan_username.as_str(),
            self.inbound.lan_password.as_deref().unwrap_or("-"),
        ];
        // Limits of SOCKS5 and of HTTP basic authentication
        if login.iter().any(|v| v.is_empty() || v.len() > 255) || login[0].contains(':') {
            anyhow::bail!(
                "The LAN username and password need 1 to 255 characters, and no ':' in the username"
            );
        }
        let mut ports = vec![self.inbound.socks_port, self.inbound.http_port];
        ports.extend(self.inbound.lan_login_port());
        ports.push(self.core.stats_api_port);
        for (i, port) in ports.iter().enumerate() {
            if *port == 0 || ports[..i].contains(port) {
                anyhow::bail!("The SOCKS, HTTP, LAN and stats ports must be different and not 0");
            }
        }
        if self.core.default_core == CoreType::Mihomo {
            anyhow::bail!("The mihomo core is not supported. Use xray or singbox");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboundConfig {
    #[serde(default = "default_socks_port")]
    pub socks_port: u16,
    #[serde(default = "default_http_port")]
    pub http_port: u16,
    #[serde(default)]
    pub allow_lan: bool,
    /// SOCKS and HTTP with a login, open while LAN sharing is on and has a password
    #[serde(default = "default_lan_port")]
    pub lan_port: u16,
    #[serde(default = "default_lan_username")]
    pub lan_username: String,
    #[serde(default)]
    pub lan_password: Option<String>,
    #[serde(default = "default_true")]
    pub sniffing: bool,
    #[serde(default = "default_dest_override")]
    pub dest_override: Vec<String>,
    /// Not a setting: `manager::find_ports` finds a free one for the connection. The tests of
    /// the connected server come in here
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_port: Option<u16>,
    /// The same for a tunnel. The keys are the tags of the servers
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tunnel_ports: BTreeMap<String, u16>,
}

/// Tag of the inbound at `check_port`
pub const CHECK_INBOUND: &str = "v2rayr-check";

impl Default for InboundConfig {
    fn default() -> Self {
        Self {
            socks_port: 10808,
            http_port: 10809,
            allow_lan: false,
            lan_port: default_lan_port(),
            lan_username: default_lan_username(),
            lan_password: None,
            sniffing: true,
            dest_override: default_dest_override(),
            check_port: None,
            tunnel_ports: BTreeMap::new(),
        }
    }
}

impl InboundConfig {
    /// Inbounds that lead to a certain server past all rules: tag, port and tag of the server.
    pub fn past_rules(&self) -> Vec<(String, u16, &str)> {
        let tunnel = self.tunnel_ports.iter();
        let tunnel = tunnel.map(|(server, port)| (format!("tunnel-{server}"), *port, &server[..]));
        let check = self.check_port;
        let check = check.map(|port| (CHECK_INBOUND.to_string(), port, "proxy"));
        tunnel.chain(check).collect()
    }

    pub fn lan_login_port(&self) -> Option<u16> {
        (self.allow_lan && self.lan_password.is_some()).then_some(self.lan_port)
    }

    /// Whether the local network can use the SOCKS and HTTP ports, which have no login.
    pub fn is_open_to_lan(&self) -> bool {
        self.allow_lan && self.lan_password.is_none()
    }

    pub fn listen_address(&self) -> &'static str {
        match self.is_open_to_lan() {
            true => "0.0.0.0",
            false => "127.0.0.1",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xray_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub singbox_path: Option<String>,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    /// Not a setting: `manager::connect` turns it on when the port is free
    #[serde(skip)]
    pub enable_stats_api: bool,
    #[serde(default = "default_stats_port")]
    pub stats_api_port: u16,
    #[serde(default)]
    pub default_core: CoreType,
}

impl Default for CoreConfig {
    fn default() -> Self {
        Self {
            xray_path: None,
            singbox_path: None,
            log_level: "warning".to_string(),
            enable_stats_api: false,
            stats_api_port: 10085,
            default_core: CoreType::Xray,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DnsConfig {
    #[serde(default = "default_remote_dns")]
    pub remote_dns: String,
    #[serde(default = "default_direct_dns")]
    pub direct_dns: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bootstrap_dns: Option<String>,
    #[serde(default)]
    pub fake_ip: bool,
    #[serde(default = "default_query_strategy")]
    pub query_strategy: String,
}

impl Default for DnsConfig {
    fn default() -> Self {
        Self {
            remote_dns: "https://cloudflare-dns.com/dns-query".to_string(),
            direct_dns: "223.5.5.5".to_string(),
            bootstrap_dns: None,
            fake_ip: false,
            query_strategy: "UseIP".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneralConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_server_id: Option<String>,
    /// Set when a subscription update removed the active server
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_server: Option<DroppedServer>,
    #[serde(default)]
    pub system_proxy_enabled: bool,
    #[serde(default)]
    pub tun_mode: bool,
    /// Leave TUN and the system proxy on while another server is chosen
    #[serde(default)]
    pub persist_tunnel: bool,
    /// Block what would go past a connection that dropped, and bring it back until `disconnect`
    #[serde(default)]
    pub kill_switch: bool,
    /// Desktop notifications about the connection
    #[serde(default = "default_true")]
    pub notifications: bool,
    /// Use another server when the connected one stops answering
    #[serde(default)]
    pub auto_switch: bool,
    /// The same with the servers in `fallback_servers`, in their order
    #[serde(default)]
    pub fallback: bool,
    /// Ids of the 2nd server, the 3rd and so on. The 1st is the active server
    #[serde(default)]
    pub fallback_servers: Vec<String>,
    /// Install new v2rayr releases in the background
    #[serde(default)]
    pub auto_update: bool,
    /// Update the geo files in the background
    #[serde(default)]
    pub auto_update_geo: bool,
    /// Columns of the server list in the terminal app
    #[serde(default = "default_columns")]
    pub columns: Vec<String>,
    #[serde(default)]
    pub output_format: OutputFormat,
}

fn default_columns() -> Vec<String> {
    ["address", "type", "delay"].map(String::from).to_vec()
}

/// What is left of a server that its provider no longer offers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DroppedServer {
    pub id: String,
    pub name: String,
    pub subscription_id: String,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            active_server_id: None,
            dropped_server: None,
            system_proxy_enabled: false,
            tun_mode: false,
            persist_tunnel: false,
            kill_switch: false,
            auto_switch: false,
            fallback: false,
            fallback_servers: Vec::new(),
            notifications: true,
            auto_update: false,
            auto_update_geo: false,
            columns: default_columns(),
            output_format: OutputFormat::Table,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    #[default]
    Table,
    Json,
    Plain,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum RoutingMode {
    #[default]
    Rule,
    Global,
    Direct,
}

impl std::fmt::Display for RoutingMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RoutingMode::Rule => write!(f, "rule"),
            RoutingMode::Global => write!(f, "global"),
            RoutingMode::Direct => write!(f, "direct"),
        }
    }
}

impl std::str::FromStr for RoutingMode {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "rule" => Ok(RoutingMode::Rule),
            "global" => Ok(RoutingMode::Global),
            "direct" => Ok(RoutingMode::Direct),
            _ => Err(anyhow::anyhow!(
                "Invalid routing mode: {}. Valid: rule, global, direct",
                s
            )),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutingPrefs {
    #[serde(default = "default_domain_strategy")]
    pub domain_strategy: String,
    #[serde(default = "default_active_ruleset")]
    pub active_ruleset: String,
    #[serde(default)]
    pub routing_mode: RoutingMode,
}

impl Default for RoutingPrefs {
    fn default() -> Self {
        Self {
            domain_strategy: "AsIs".to_string(),
            active_ruleset: "default-bypass-cn".to_string(),
            routing_mode: RoutingMode::Rule,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FragmentConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_fragment_packets")]
    pub packets: String,
    #[serde(default = "default_fragment_length")]
    pub length: String,
    #[serde(default = "default_fragment_interval")]
    pub interval: String,
}

impl Default for FragmentConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            packets: "tlshello".to_string(),
            length: "100-200".to_string(),
            interval: "10-20".to_string(),
        }
    }
}

fn default_fragment_packets() -> String {
    "tlshello".to_string()
}
fn default_fragment_length() -> String {
    "100-200".to_string()
}
fn default_fragment_interval() -> String {
    "10-20".to_string()
}

fn default_socks_port() -> u16 {
    10808
}
fn default_http_port() -> u16 {
    10809
}
fn default_lan_port() -> u16 {
    10810
}
fn default_lan_username() -> String {
    "v2rayr".to_string()
}
fn default_true() -> bool {
    true
}
fn default_log_level() -> String {
    "warning".to_string()
}
fn default_stats_port() -> u16 {
    10085
}
fn default_remote_dns() -> String {
    "https://cloudflare-dns.com/dns-query".to_string()
}
fn default_direct_dns() -> String {
    "223.5.5.5".to_string()
}
fn default_query_strategy() -> String {
    "UseIP".to_string()
}
fn default_domain_strategy() -> String {
    "AsIs".to_string()
}
fn default_active_ruleset() -> String {
    "default-bypass-cn".to_string()
}
fn default_dest_override() -> Vec<String> {
    vec!["http".to_string(), "tls".to_string()]
}

// --- Ping ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PingConfig {
    /// Preset name: google | cloudflare | apple | gstatic | ubuntu | microsoft | custom
    #[serde(default = "default_ping_url_preset")]
    pub http_ping_url: String,
    /// Used only when http_ping_url == "custom"
    #[serde(default)]
    pub http_ping_custom_url: String,
    #[serde(default = "default_ping_timeout")]
    pub http_ping_timeout_secs: u64,
}

impl Default for PingConfig {
    fn default() -> Self {
        Self {
            http_ping_url: "google".to_string(),
            http_ping_custom_url: String::new(),
            http_ping_timeout_secs: 10,
        }
    }
}

impl PingConfig {
    /// Returns the actual URL to use for HTTP ping.
    pub fn effective_url(&self) -> &str {
        match self.http_ping_url.as_str() {
            "google" => "https://www.google.com/generate_204",
            "cloudflare" => "https://cp.cloudflare.com/generate_204",
            "apple" => "https://captive.apple.com/hotspot-detect.html",
            "gstatic" => "https://connectivitycheck.gstatic.com/generate_204",
            "ubuntu" => "http://connectivity-check.ubuntu.com",
            "microsoft" => "https://www.msftconnecttest.com/connecttest.txt",
            "custom" => self.http_ping_custom_url.as_str(),
            _ => "https://www.google.com/generate_204",
        }
    }
}

fn default_ping_url_preset() -> String {
    "google".to_string()
}
fn default_ping_timeout() -> u64 {
    10
}

// --- Logging ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoggingConfig {
    /// Not `app_log_enabled`: that was off by default and every stored config has it
    #[serde(default = "default_true")]
    pub app_log: bool,
    #[serde(default = "default_true")]
    pub network_log_enabled: bool,
    #[serde(default = "default_log_max_lines")]
    pub app_log_max_lines: u32,
    #[serde(default = "default_log_max_lines")]
    pub network_log_max_lines: u32,
    #[serde(default)]
    pub app_log_key_events: bool,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            app_log: true,
            network_log_enabled: true,
            app_log_max_lines: 250,
            network_log_max_lines: 250,
            app_log_key_events: false,
        }
    }
}

fn default_log_max_lines() -> u32 {
    250
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lan_password_closes_the_ports_without_login() {
        let mut config = AppConfig::default();
        config.inbound.lan_password = Some("secret".into());
        assert_eq!(config.inbound.lan_login_port(), None);
        assert_eq!(config.inbound.listen_address(), "127.0.0.1");
        config.inbound.allow_lan = true;
        assert_eq!(config.inbound.lan_login_port(), Some(10810));
        assert_eq!(config.inbound.listen_address(), "127.0.0.1");
        config.validate().unwrap();

        config.inbound.lan_port = config.inbound.http_port;
        assert!(config.validate().is_err());
        config.inbound.lan_password = None;
        config.validate().unwrap();
        assert_eq!(config.inbound.listen_address(), "0.0.0.0");

        for (user, password) in [("", "x"), ("a:b", "x"), ("a", "")] {
            let mut config = AppConfig::default();
            config.inbound.lan_username = user.into();
            config.inbound.lan_password = Some(password.into());
            assert!(config.validate().is_err(), "{user}/{password}");
        }
    }
}
