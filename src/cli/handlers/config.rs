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
                    config.inbound.socks_port =
                        value.parse().map_err(|_| anyhow::anyhow!("Invalid port"))?;
                }
                "inbound.http_port" => {
                    config.inbound.http_port =
                        value.parse().map_err(|_| anyhow::anyhow!("Invalid port"))?;
                }
                "inbound.allow_lan" => {
                    config.inbound.allow_lan =
                        value.parse().map_err(|_| anyhow::anyhow!("Invalid bool"))?;
                }
                "inbound.sniffing" => {
                    config.inbound.sniffing =
                        value.parse().map_err(|_| anyhow::anyhow!("Invalid bool"))?;
                }
                "inbound.dest_override" => {
                    let items: Vec<String> = value
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    let valid = ["http", "tls", "quic", "fakedns"];
                    for item in &items {
                        if !valid.contains(&item.as_str()) {
                            bail!("Invalid dest_override protocol: {}. Valid: http, tls, quic, fakedns", item);
                        }
                    }
                    config.inbound.dest_override = items;
                }
                "core.log_level" => {
                    config.core.log_level = value;
                }
                "core.xray_path" => {
                    config.core.xray_path = Some(value);
                }
                "core.enable_stats_api" => {
                    config.core.enable_stats_api =
                        value.parse().map_err(|_| anyhow::anyhow!("Invalid bool"))?;
                }
                "dns.remote_dns" => {
                    config.dns.remote_dns = value;
                }
                "dns.direct_dns" => {
                    config.dns.direct_dns = value;
                }
                "dns.bootstrap_dns" => {
                    config.dns.bootstrap_dns = if value.is_empty() { None } else { Some(value) };
                }
                "dns.fake_ip" => {
                    config.dns.fake_ip =
                        value.parse().map_err(|_| anyhow::anyhow!("Invalid bool"))?;
                }
                "dns.query_strategy" => {
                    config.dns.query_strategy = value;
                }
                "routing.domain_strategy" => {
                    config.routing.domain_strategy = value;
                }
                "routing.active_ruleset" => {
                    config.routing.active_ruleset = value;
                }
                "routing.mode" => {
                    config.routing.routing_mode = value
                        .parse()
                        .map_err(|e: anyhow::Error| anyhow::anyhow!("{}", e))?;
                }
                "general.tun_mode" => {
                    config.general.tun_mode =
                        value.parse().map_err(|_| anyhow::anyhow!("Invalid bool"))?;
                }
                "general.system_proxy_enabled" => {
                    config.general.system_proxy_enabled =
                        value.parse().map_err(|_| anyhow::anyhow!("Invalid bool"))?;
                }
                "fragment.enabled" => {
                    config.fragment.enabled =
                        value.parse().map_err(|_| anyhow::anyhow!("Invalid bool"))?;
                }
                "fragment.packets" => {
                    config.fragment.packets = value;
                }
                "fragment.length" => {
                    config.fragment.length = value;
                }
                "fragment.interval" => {
                    config.fragment.interval = value;
                }
                _ => bail!("Unknown config key: {}", key),
            }

            storage::save_config(&config)?;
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
