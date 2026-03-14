use crate::models::app_config::AppConfig;
use crate::models::profile::ProfileItem;
use crate::models::routing::RoutingRuleset;
use crate::models::subscription::SubItem;
use crate::utils::paths;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

fn read_json_file<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    if !path.exists() {
        return Ok(T::default());
    }
    let content = std::fs::read_to_string(path)
        .with_context(|| format!("Failed to read {}", path.display()))?;
    if content.trim().is_empty() {
        return Ok(T::default());
    }
    serde_json::from_str(&content)
        .with_context(|| format!("Failed to parse {}", path.display()))
}

fn write_json_file<T: serde::Serialize + ?Sized>(path: &Path, data: &T) -> Result<()> {
    let content = serde_json::to_string_pretty(data)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content)
        .with_context(|| format!("Failed to write {}", path.display()))?;
    Ok(())
}

// --- Servers ---

pub fn load_servers() -> Result<Vec<ProfileItem>> {
    read_json_file(&paths::servers_file())
}

pub fn save_servers(servers: &[ProfileItem]) -> Result<()> {
    write_json_file(&paths::servers_file(), &servers)
}

pub fn add_server(server: ProfileItem) -> Result<()> {
    let mut servers = load_servers()?;
    servers.push(server);
    save_servers(&servers)
}

pub fn remove_server(id: &str) -> Result<bool> {
    let mut servers = load_servers()?;
    let len_before = servers.len();
    servers.retain(|s| s.id != id);
    if servers.len() == len_before {
        return Ok(false);
    }
    save_servers(&servers)?;
    Ok(true)
}

pub fn find_server(query: &str) -> Result<Option<ProfileItem>> {
    let servers = load_servers()?;
    let found = servers
        .into_iter()
        .find(|s| s.id == query || s.remarks == query || s.id.starts_with(query));
    Ok(found)
}

pub fn update_server(updated: &ProfileItem) -> Result<bool> {
    let mut servers = load_servers()?;
    if let Some(existing) = servers.iter_mut().find(|s| s.id == updated.id) {
        *existing = updated.clone();
        save_servers(&servers)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

// --- Subscriptions ---

pub fn load_subscriptions() -> Result<Vec<SubItem>> {
    read_json_file(&paths::subscriptions_file())
}

pub fn save_subscriptions(subs: &[SubItem]) -> Result<()> {
    write_json_file(&paths::subscriptions_file(), &subs)
}

pub fn add_subscription(sub: SubItem) -> Result<()> {
    let mut subs = load_subscriptions()?;
    subs.push(sub);
    save_subscriptions(&subs)
}

pub fn remove_subscription(id: &str) -> Result<bool> {
    let mut subs = load_subscriptions()?;
    let len_before = subs.len();
    subs.retain(|s| s.id != id);
    if subs.len() == len_before {
        return Ok(false);
    }
    save_subscriptions(&subs)?;

    // Remove associated servers
    let mut servers = load_servers()?;
    servers.retain(|s| s.subscription_id.as_deref() != Some(id));
    save_servers(&servers)?;

    Ok(true)
}

pub fn find_subscription(query: &str) -> Result<Option<SubItem>> {
    let subs = load_subscriptions()?;
    let found = subs
        .into_iter()
        .find(|s| s.id == query || s.remarks == query || s.id.starts_with(query));
    Ok(found)
}

// --- App Config ---

pub fn load_config() -> Result<AppConfig> {
    read_json_file(&paths::config_file())
}

pub fn save_config(config: &AppConfig) -> Result<()> {
    write_json_file(&paths::config_file(), config)
}

// --- Routing ---

pub fn load_routing_rulesets() -> Result<Vec<RoutingRuleset>> {
    let path = paths::config_dir().join("routing_rulesets.json");
    let mut rulesets: Vec<RoutingRuleset> = read_json_file(&path)?;

    if rulesets.is_empty() {
        let defaults = vec![
            RoutingRuleset::default_bypass_cn(),
            RoutingRuleset::default_bypass_iran(),
            RoutingRuleset::default_bypass_russia(),
            RoutingRuleset::default_global(),
        ];
        write_json_file(&path, &defaults)?;
        return Ok(defaults);
    }

    // Migration: ensure all default presets exist
    let required_ids = vec![
        "default-bypass-cn",
        "default-bypass-iran",
        "default-bypass-russia",
        "default-global",
    ];

    let mut modified = false;
    for required_id in required_ids {
        if !rulesets.iter().any(|r| r.id == required_id) {
            match required_id {
                "default-bypass-iran" => {
                    rulesets.push(RoutingRuleset::default_bypass_iran());
                    modified = true;
                }
                "default-bypass-russia" => {
                    rulesets.push(RoutingRuleset::default_bypass_russia());
                    modified = true;
                }
                _ => {}
            }
        }
    }

    if modified {
        write_json_file(&path, &rulesets)?;
    }

    Ok(rulesets)
}

pub fn save_routing_rulesets(rulesets: &[RoutingRuleset]) -> Result<()> {
    let path = paths::config_dir().join("routing_rulesets.json");
    write_json_file(&path, rulesets)
}

// --- Backup / Restore ---

#[derive(Serialize, Deserialize)]
pub struct FullBackup {
    pub version: u32,
    pub created_at: i64,
    pub app_config: AppConfig,
    pub servers: Vec<ProfileItem>,
    pub subscriptions: Vec<SubItem>,
    pub routing_rulesets: Vec<RoutingRuleset>,
}

pub fn export_all(dest: &Path) -> Result<FullBackup> {
    let backup = FullBackup {
        version: 1,
        created_at: chrono::Utc::now().timestamp(),
        app_config: load_config()?,
        servers: load_servers()?,
        subscriptions: load_subscriptions()?,
        routing_rulesets: load_routing_rulesets()?,
    };
    write_json_file(dest, &backup)?;
    Ok(backup)
}

pub fn import_all(src: &Path) -> Result<FullBackup> {
    let content = std::fs::read_to_string(src)
        .with_context(|| format!("Failed to read {}", src.display()))?;
    let backup: FullBackup = serde_json::from_str(&content)
        .with_context(|| "Failed to parse backup file")?;

    save_config(&backup.app_config)?;
    save_servers(&backup.servers)?;
    save_subscriptions(&backup.subscriptions)?;
    save_routing_rulesets(&backup.routing_rulesets)?;

    Ok(backup)
}
