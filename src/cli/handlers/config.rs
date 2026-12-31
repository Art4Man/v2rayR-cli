use crate::cli::app::ConfigCommands;
use crate::cli::output;
use crate::say;
use crate::services::{fallback, storage};
use crate::utils::{fields, paths};
use anyhow::{bail, Result};
use serde_json::json;

pub const CHOOSE_FALLBACK: &str = "v2rayr fallback set <server> <server>";

pub fn handle(cmd: ConfigCommands) -> Result<()> {
    match cmd {
        ConfigCommands::Show => {
            let config = storage::load_config()?;
            output::print_json(&config);
        }

        // Scripts written for 0.2 may still set it
        ConfigCommands::Set { key, .. } if key == "core.enable_stats_api" => {
            say!("{} is no longer needed: traffic is always counted", key);
        }

        // Ids and the right order are too easy to get wrong by hand
        ConfigCommands::Set { key, .. } if key == "general.fallback_servers" => {
            bail!("Choose them with: {}", CHOOSE_FALLBACK);
        }

        ConfigCommands::Set { key, value } => {
            let path = match key.as_str() {
                "routing.mode" => "routing.routing_mode",
                other => other,
            };
            let general = storage::modify_config(|config| {
                fields::set(config, path, &value)?;
                config.validate()?;
                Ok(config.general.clone())
            })?;
            say!("Set {} successfully", key);
            if path == "general.fallback" && general.fallback {
                let servers = storage::load_servers()?;
                if fallback::chosen(&general, &servers).is_empty() {
                    say!("Choose the 2nd and the 3rd with: {}", CHOOSE_FALLBACK);
                }
            }
        }

        ConfigCommands::Reset => {
            let config = crate::models::app_config::AppConfig::default();
            storage::save_config(&config)?;
            say!("Configuration reset to defaults");
        }

        ConfigCommands::Path => {
            say!("{}", paths::config_dir().display());
            output::result(json!({ "path": paths::config_dir() }));
        }

        ConfigCommands::Backup { path } => {
            let dest = std::path::Path::new(&path);
            let backup = storage::export_all(dest)?;
            say!(
                "Backup saved to {} ({} servers, {} subscriptions, {} rulesets)",
                dest.display(),
                backup.servers.len(),
                backup.subscriptions.len(),
                backup.routing_rulesets.len(),
            );
        }

        ConfigCommands::Restore { path } => {
            let src = std::path::Path::new(&path);
            let backup = storage::import_all(src)?;
            say!(
                "Restored: {} servers, {} subscriptions, {} rulesets",
                backup.servers.len(),
                backup.subscriptions.len(),
                backup.routing_rulesets.len(),
            );
        }
    }

    Ok(())
}
