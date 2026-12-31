use crate::models::app_config::AppConfig;
use crate::models::profile::{ConfigType, ProfileItem};
use crate::models::routing::RoutingRuleset;
use crate::models::subscription::SubItem;
use crate::services::monitor;
use crate::services::speed_test::{Failure, TestResult};
use crate::utils::fail::Fail;
use crate::utils::paths;
use crate::utils::text::short_id;
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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
    serde_json::from_str(&content).with_context(|| format!("Failed to parse {}", path.display()))
}

fn write_json_file<T: serde::Serialize + ?Sized>(path: &Path, data: &T) -> Result<()> {
    paths::write_atomic(path, serde_json::to_string_pretty(data)?.as_bytes())
}

/// Held while a file is read, changed and written back, so that a CLI command and the TUI
/// (or a background update) cannot overwrite each other's changes.
fn lock() -> Result<std::fs::File> {
    let path = paths::config_dir().join(".lock");
    let file = std::fs::File::create(&path)
        .with_context(|| format!("Failed to create {}", path.display()))?;
    file.lock().context("Failed to lock the config directory")?;
    Ok(file)
}

/// Loads, changes and saves a file under the lock. `change` must not call back into storage
/// functions that modify data. Nothing is written when `change` fails.
fn modify<T, R>(path: &Path, change: impl FnOnce(&mut T) -> Result<R>) -> Result<R>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Default,
{
    let _lock = lock()?;
    let mut data: T = read_json_file(path)?;
    let result = change(&mut data)?;
    write_json_file(path, &data)?;
    Ok(result)
}

// --- Servers ---

pub fn load_servers() -> Result<Vec<ProfileItem>> {
    read_json_file(&paths::servers_file())
}

pub fn modify_servers<R>(change: impl FnOnce(&mut Vec<ProfileItem>) -> Result<R>) -> Result<R> {
    modify(&paths::servers_file(), change)
}

pub fn add_servers(new: Vec<ProfileItem>) -> Result<()> {
    modify_servers(|servers| {
        let groups = new.iter().filter(|s| s.config_type == ConfigType::Group);
        for group in groups {
            let same =
                |s: &ProfileItem| s.config_type == ConfigType::Group && s.remarks == group.remarks;
            ensure!(
                !servers.iter().any(same),
                "There is already a group '{}'",
                group.label()
            );
        }
        servers.extend(new);
        Ok(())
    })
}

/// Removes servers by id and returns how many existed.
pub fn remove_servers(ids: &[String]) -> Result<usize> {
    modify_servers(|servers| {
        let before = servers.len();
        servers.retain(|s| !ids.contains(&s.id));
        Ok(before - servers.len())
    })
}

/// Removes servers identical to an earlier one and returns their names. Those in `keep`, the
/// most important first, survive under their own id.
pub fn dedupe_servers(keep: &[String]) -> Result<Vec<String>> {
    let rank = |server: &ProfileItem| {
        let place = keep.iter().position(|id| *id == server.id);
        place.unwrap_or(keep.len())
    };
    modify_servers(|servers| {
        let mut kept: Vec<ProfileItem> = Vec::with_capacity(servers.len());
        let mut removed = Vec::new();
        for server in servers.drain(..) {
            match kept.iter().position(|k| k.is_duplicate_of(&server)) {
                Some(i) if rank(&server) < rank(&kept[i]) => {
                    removed.push(kept[i].label());
                    kept[i] = server;
                }
                Some(_) => removed.push(server.label()),
                None => kept.push(server),
            }
        }
        *servers = kept;
        Ok(removed)
    })
}

/// Stores the results of one test. When nobody answered, this computer is probably offline
/// and the servers are not called dead. Without `real` only ports were tested: a closed one
/// is a failure, but an open one says nothing about the delay of the server.
pub fn save_latencies(results: &[(String, TestResult)], real: bool) -> Result<()> {
    let online = results.iter().any(|(_, result)| result.is_ok());
    if !online && monitor::is_offline() {
        return Ok(());
    }
    let now = Some(chrono::Utc::now().timestamp());
    let results: HashMap<&str, &TestResult> =
        results.iter().map(|(id, r)| (id.as_str(), r)).collect();
    modify_servers(|servers| {
        for server in servers.iter_mut() {
            match results.get(server.id.as_str()) {
                Some(Ok(_)) if !real => {}
                Some(Ok(ms)) => {
                    server.latency = Some(*ms);
                    server.tested_at = now;
                    server.test_failed = false;
                }
                Some(Err(Failure::NoAnswer(_))) => {
                    server.latency = None;
                    server.tested_at = now;
                    server.test_failed |= online;
                }
                // The old delay would sort it before the server that won
                Some(Err(Failure::TooSlow)) => server.latency = None,
                Some(Err(Failure::NotTested(_))) | None => {}
            }
        }
        Ok(())
    })
}

/// Stores what the monitor found out about the server in use. `None`: it does not answer.
pub fn save_health(id: &str, delay: Option<u32>) -> Result<()> {
    modify_servers(|servers| {
        let mut servers = servers.iter_mut();
        if let Some(server) = servers.find(|s| s.id == id && s.config_type != ConfigType::Group) {
            server.latency = delay;
            server.tested_at = Some(chrono::Utc::now().timestamp());
            server.test_failed = delay.is_none();
        }
        Ok(())
    })
}

/// Stores a measured download speed, or that there is none.
pub fn save_speed(id: &str, speed: Option<f64>) -> Result<()> {
    modify_servers(|servers| {
        if let Some(server) = servers.iter_mut().find(|s| s.id == id) {
            server.speed = speed;
        }
        Ok(())
    })
}

/// Finds a server by id, name, list number (as shown by `server list`), or id prefix.
pub fn find_server(query: &str) -> Result<ProfileItem> {
    let servers = load_servers()?;
    let with = |test: &dyn Fn(&ProfileItem) -> bool| -> Vec<&ProfileItem> {
        servers.iter().filter(|s| test(s)).collect()
    };
    let number = query.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
    let ways = [
        with(&|s| s.id == query),
        with(&|s| s.remarks == query),
        number.and_then(|n| servers.get(n)).into_iter().collect(),
        with(&|s| query.len() >= 4 && s.id.starts_with(query)),
    ];
    let found = ways.into_iter().find(|w| !w.is_empty()).unwrap_or_default();
    let describe = |s: &ProfileItem| (s.id.clone(), s.label());
    Ok(Fail::unless_single("server", query, found, describe)?.clone())
}

pub fn modify_server<R>(id: &str, change: impl FnOnce(&mut ProfileItem) -> Result<R>) -> Result<R> {
    modify_servers(|servers| {
        let existing = servers
            .iter_mut()
            .find(|s| s.id == id)
            .context("The server no longer exists")?;
        // The change may have repaired it
        existing.test_failed = false;
        change(existing)
    })
}

/// Id of a server that may be in the chain of the server, group or subscription `of`.
pub fn find_chain_server(query: &str, of: &str) -> Result<String> {
    let server = find_server(query)?;
    if server.id == of || server.config_type == ConfigType::Group {
        bail!("'{}' cannot be used in this chain", server.label());
    }
    Ok(server.id)
}

// --- Subscriptions ---

pub fn load_subscriptions() -> Result<Vec<SubItem>> {
    read_json_file(&paths::subscriptions_file())
}

pub fn modify_subscriptions<R>(change: impl FnOnce(&mut Vec<SubItem>) -> Result<R>) -> Result<R> {
    modify(&paths::subscriptions_file(), change)
}

pub fn modify_subscription(id: &str, change: impl FnOnce(&mut SubItem)) -> Result<()> {
    modify_subscriptions(|subs| {
        let sub = subs
            .iter_mut()
            .find(|s| s.id == id)
            .context("The subscription no longer exists")?;
        change(sub);
        Ok(())
    })
}

pub fn add_subscription(sub: SubItem) -> Result<()> {
    modify_subscriptions(|subs| {
        if let Some(known) = subs.iter().find(|s| s.url.trim() == sub.url.trim()) {
            let message = format!("This address is already there as '{}'", known.remarks);
            let hint = format!("v2rayr sub update {}", short_id(&known.id));
            return Err(Fail::new("already_exists", 1, message, &hint).into());
        }
        subs.push(sub);
        Ok(())
    })
}

pub fn remove_subscription(id: &str) -> Result<bool> {
    let removed = modify_subscriptions(|subs| {
        let before = subs.len();
        subs.retain(|s| s.id != id);
        Ok(subs.len() < before)
    })?;
    if removed {
        modify_servers(|servers| {
            servers.retain(|s| s.subscription_id.as_deref() != Some(id));
            Ok(())
        })?;
    }
    Ok(removed)
}

pub fn find_subscription(query: &str) -> Result<SubItem> {
    let subs = load_subscriptions()?;
    let with = |test: &dyn Fn(&SubItem) -> bool| -> Vec<&SubItem> {
        subs.iter().filter(|s| test(s)).collect()
    };
    let ways = [
        with(&|s| s.id == query),
        with(&|s| s.remarks == query),
        with(&|s| !query.is_empty() && s.id.starts_with(query)),
    ];
    let found = ways.into_iter().find(|w| !w.is_empty()).unwrap_or_default();
    let describe = |s: &SubItem| (s.id.clone(), s.remarks.clone());
    Ok(Fail::unless_single("subscription", query, found, describe)?.clone())
}

// --- App Config ---

pub fn load_config() -> Result<AppConfig> {
    let mut config: AppConfig = read_json_file(&paths::config_file())?;
    // Offered by earlier versions, but no core knows them
    if matches!(
        config.dns.query_strategy.as_str(),
        "UseIPv4v6" | "UseIPv6v4"
    ) {
        config.dns.query_strategy = "UseIP".to_string();
    }
    Ok(config)
}

pub fn modify_config<R>(change: impl FnOnce(&mut AppConfig) -> Result<R>) -> Result<R> {
    let _lock = lock()?;
    let mut config = load_config()?;
    let result = change(&mut config)?;
    write_json_file(&paths::config_file(), &config)?;
    Ok(result)
}

pub fn save_config(config: &AppConfig) -> Result<()> {
    let _lock = lock()?;
    write_json_file(&paths::config_file(), config)
}

// --- Routing ---

/// Loads all rulesets, adding any built-in preset that is missing from the file.
pub fn load_routing_rulesets() -> Result<Vec<RoutingRuleset>> {
    let mut rulesets: Vec<RoutingRuleset> = read_json_file(&paths::routing_file())?;
    add_missing_presets(&mut rulesets);
    Ok(rulesets)
}

fn add_missing_presets(rulesets: &mut Vec<RoutingRuleset>) {
    for preset in RoutingRuleset::presets() {
        if !rulesets.iter().any(|r| r.id == preset.id) {
            rulesets.push(preset);
        }
    }
}

pub fn modify_routing_rulesets<R>(
    change: impl FnOnce(&mut Vec<RoutingRuleset>) -> Result<R>,
) -> Result<R> {
    modify(&paths::routing_file(), |rulesets| {
        add_missing_presets(rulesets);
        change(rulesets)
    })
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
    let backup: FullBackup =
        serde_json::from_str(&content).with_context(|| "Failed to parse backup file")?;

    let _lock = lock()?;
    write_json_file(&paths::config_file(), &backup.app_config)?;
    write_json_file(&paths::servers_file(), &backup.servers)?;
    write_json_file(&paths::subscriptions_file(), &backup.subscriptions)?;
    write_json_file(&paths::routing_file(), &backup.routing_rulesets)?;

    Ok(backup)
}
