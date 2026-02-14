use crate::cli::app::ConfigCommands;
use crate::services::storage;
use crate::utils::paths;
use anyhow::{bail, Result};

pub fn handle(cmd: ConfigCommands) -> Result<()> {
    match cmd {
        ConfigCommands::Show => {
            let config = storage::load_config()?;
            println!("{}", serde_json::to_string_pretty(&config)?);
        }

        ConfigCommands::Set { key, value } => {
            let mut config = storage::load_config()?;

            match key.as_str() {
                "inbound.socks_port" => {
                    config.inbound.socks_port = value.parse().map_err(|_| anyhow::anyhow!("Invalid port"))?;
                }
                "inbound.http_port" => {
                    config.inbound.http_port = value.parse().map_err(|_| anyhow::anyhow!("Invalid port"))?;
                }
                "inbound.allow_lan" => {
                    config.inbound.allow_lan = value.parse().map_err(|_| anyhow::anyhow!("Invalid bool"))?;
                }
                "inbound.sniffing" => {
                    config.inbound.sniffing = value.parse().map_err(|_| anyhow::anyhow!("Invalid bool"))?;
                }
                "core.log_level" => {
                    config.core.log_level = value;
                }
                "core.xray_path" => {
                    config.core.xray_path = Some(value);
                }
                "core.enable_stats_api" => {
                    config.core.enable_stats_api = value.parse().map_err(|_| anyhow::anyhow!("Invalid bool"))?;
                }
                "dns.servers" => {
                    config.dns.servers = value.split(',').map(|s| s.trim().to_string()).collect();
                }
                "routing.domain_strategy" => {
                    config.routing.domain_strategy = value;
                }
                "routing.active_ruleset" => {
                    config.routing.active_ruleset = value;
                }
                _ => bail!("Unknown config key: {}", key),
            }

            storage::save_config(&config)?;
            println!("Config updated: {} = {}", key, serde_json::to_string(&config)?
                .chars().take(0).collect::<String>()); // just confirm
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
    }

    Ok(())
}
