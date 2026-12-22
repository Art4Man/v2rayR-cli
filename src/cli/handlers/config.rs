use crate::cli::app::ConfigCommands;
use crate::services::storage;
use crate::utils::{fields, paths};
use anyhow::Result;

pub fn handle(cmd: ConfigCommands) -> Result<()> {
    match cmd {
        ConfigCommands::Show => {
            let config = storage::load_config()?;
            println!("{}", serde_json::to_string_pretty(&config)?);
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
            println!("Set {} successfully", key);
        }

        ConfigCommands::Reset => {
            let config = crate::models::app_config::AppConfig::default();
            storage::save_config(&config)?;
            println!("Configuration reset to defaults");
        }

        ConfigCommands::Path => {
            println!("{}", paths::config_dir().display());
        }

        ConfigCommands::Backup { path } => {
            let dest = std::path::Path::new(&path);
            let backup = storage::export_all(dest)?;
            println!(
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
            println!(
                "Restored: {} servers, {} subscriptions, {} rulesets",
                backup.servers.len(),
                backup.subscriptions.len(),
                backup.routing_rulesets.len(),
            );
        }
    }

    Ok(())
}
