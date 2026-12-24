use crate::cli::app::ConfigCommands;
use crate::cli::output;
use crate::say;
use crate::services::storage;
use crate::utils::{fields, paths};
use anyhow::Result;
use serde_json::json;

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

        ConfigCommands::Set { key, value } => {
            let path = match key.as_str() {
                "routing.mode" => "routing.routing_mode",
                other => other,
            };
            storage::modify_config(|config| {
                fields::set(config, path, &value)?;
                config.validate()
            })?;
            say!("Set {} successfully", key);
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
