use crate::models::app_config::{AppConfig, RoutingMode};
use crate::models::profile::CoreType;
use crate::models::routing::RoutingRuleset;
use crate::utils::paths;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

/// What the running connection was started with. The settings may have changed since, and
/// `connect --socks-port` never stores its values there.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub server: String,
    #[serde(default)]
    pub server_id: String,
    /// Including the options of `connect`
    #[serde(default)]
    pub config: AppConfig,
    /// The stored settings at that time, see `settings`
    #[serde(default)]
    pub settings: Value,
    pub core: CoreType,
    pub binary: PathBuf,
    pub config_path: PathBuf,
    /// `None` for a raw core config, whose ports are unknown
    pub socks_port: Option<u16>,
    pub http_port: Option<u16>,
    /// SOCKS and HTTP with a login for the local network
    pub lan_port: Option<u16>,
    /// The local network can use the SOCKS and HTTP ports without a login
    #[serde(default)]
    pub open_to_lan: bool,
    /// `None` when the core does not count traffic
    pub stats_port: Option<u16>,
    pub tun: bool,
    /// Whether a test request says anything about the server
    pub can_check: bool,
    /// Unix time in seconds
    pub started_at: i64,
    /// The 1st server, while a fallback server is used because that one does not answer
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instead_of: Option<Replaced>,
    /// Names of servers that TUN looks up directly, all others go through the proxy. `None` when
    /// an older version made the connection, whose monitor has no fallback servers
    #[serde(default)]
    pub tun_names: Option<Vec<String>>,
}

/// A server that another one stands in for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Replaced {
    pub id: String,
    pub name: String,
}

impl SessionInfo {
    pub fn load() -> Option<Self> {
        let json = std::fs::read(paths::session_file()).ok()?;
        serde_json::from_slice(&json).ok()
    }

    pub fn save(&self) -> Result<()> {
        paths::write_atomic(&paths::session_file(), &serde_json::to_vec_pretty(self)?)
    }

    /// All ports that the core of this connection listens on.
    pub fn ports(&self) -> Vec<u16> {
        let ports = [
            self.socks_port,
            self.http_port,
            self.lan_port,
            self.stats_port,
        ];
        let past_rules = self.config.inbound.past_rules().into_iter();
        let past_rules = past_rules.map(|(_, port, _)| port);
        ports.into_iter().flatten().chain(past_rules).collect()
    }

    /// The local port for requests that test the server. Connections of older versions have none
    /// of its own. `None` when a request would say nothing about the server.
    pub fn check_port(&self) -> Option<u16> {
        let own = self.config.inbound.check_port;
        own.or(self.socks_port).filter(|_| self.can_check)
    }

    /// Whether the stored settings changed since, so that only a reconnect applies them.
    pub fn is_outdated(&self, config: &AppConfig, rulesets: &[RoutingRuleset]) -> bool {
        !self.settings.is_null() && self.settings != settings(config, rulesets)
    }

    pub fn remove() {
        let _ = std::fs::remove_file(paths::session_file());
    }
}

/// The part of the settings that only takes effect on a new connection.
pub fn settings(config: &AppConfig, rulesets: &[RoutingRuleset]) -> Value {
    let mut json = serde_json::to_value(config).unwrap_or_default();
    json["logging"] = config.logging.network_log_enabled.into();
    json["ping"].take();
    for live in [
        "active_server_id",
        "system_proxy_enabled",
        "dropped_server",
        "notifications",
        "auto_switch",
        "auto_update",
        "auto_update_geo",
        "columns",
    ] {
        json["general"][live].take();
    }
    // Left out, so that connections of older versions do not look outdated
    if let Some(general) = json["general"].as_object_mut() {
        general.retain(|key, _| !key.starts_with("fallback"));
    }
    if config.routing.routing_mode == RoutingMode::Rule {
        let active = rulesets
            .iter()
            .find(|r| r.id == config.routing.active_ruleset);
        json["rules"] = serde_json::to_value(active.map(|r| &r.rules)).unwrap_or_default();
        // Only when set, so that connections of older versions do not look outdated
        if let Some(route) = active.filter(|r| r.final_outbound != "proxy") {
            json["routing"]["final"] = route.final_outbound.clone().into();
        }
        if let Some(strategy) = active.and_then(|r| r.domain_strategy.clone()) {
            json["routing"]["domain_strategy"] = strategy.into();
        }
    }
    json
}

/// Keeps two programs from starting, stopping or restarting the core at the same time.
/// Released when the returned file is dropped or the process ends.
pub fn lock() -> Result<std::fs::File> {
    let file = std::fs::File::create(paths::config_dir().join(".connection.lock"))
        .context("Failed to create the connection lock")?;
    file.lock().context("Failed to lock the connection")?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_have_a_port_of_their_own() {
        let mut session: SessionInfo = serde_json::from_value(serde_json::json!({
            "server": "", "core": "xray", "binary": "", "config_path": "", "socks_port": 1,
            "tun": false, "can_check": true, "started_at": 0,
        }))
        .unwrap();
        assert_eq!(session.check_port(), Some(1), "made by an older version");
        session.config.inbound.check_port = Some(2);
        assert_eq!(session.check_port(), Some(2));
        session.can_check = false;
        assert_eq!(session.check_port(), None);
    }

    #[test]
    fn fallback_servers_are_used_without_a_reconnect() {
        let mut config = AppConfig::default();
        let before = settings(&config, &[]);
        config.general.fallback = true;
        config.general.fallback_servers = vec!["id".to_string()];
        assert_eq!(settings(&config, &[]), before);
        config.inbound.sniffing = !config.inbound.sniffing;
        assert_ne!(settings(&config, &[]), before);
    }
}
