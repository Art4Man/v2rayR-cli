use crate::cli::app::RoutingCommands;
use crate::models::app_config::OutputFormat;
use crate::models::routing::RoutingRule;
use crate::services::storage;
use anyhow::{bail, Result};

pub fn handle(cmd: RoutingCommands, format: &OutputFormat) -> Result<()> {
    match cmd {
        RoutingCommands::Show => {
            let config = storage::load_config()?;
            let rulesets = storage::load_routing_rulesets()?;
            let active_id = &config.routing.active_ruleset;

            let active = rulesets.iter().find(|r| r.id == *active_id);

            match active {
                Some(ruleset) => {
                    crate::cli::output::print_routing_ruleset(ruleset, format);
                }
                None => {
                    println!("Active ruleset '{}' not found", active_id);
                    println!("Run 'v2rayr routing list' to see available rulesets");
                }
            }

            Ok(())
        }

        RoutingCommands::Set { ruleset } => {
            let rulesets = storage::load_routing_rulesets()?;
            let found = rulesets
                .iter()
                .find(|r| r.id == ruleset || r.remarks == ruleset);

            match found {
                Some(r) => {
                    let mut config = storage::load_config()?;
                    config.routing.active_ruleset = r.id.clone();
                    storage::save_config(&config)?;
                    println!("Active ruleset set to: {} ({})", r.remarks, r.id);
                }
                None => {
                    println!("Ruleset not found: {}", ruleset);
                    println!("Available rulesets:");
                    for r in &rulesets {
                        println!("  {} - {}", r.id, r.remarks);
                    }
                }
            }

            Ok(())
        }

        RoutingCommands::List => {
            let config = storage::load_config()?;
            let rulesets = storage::load_routing_rulesets()?;
            crate::cli::output::print_routing_rulesets(
                &rulesets,
                &config.routing.active_ruleset,
                format,
            );
            Ok(())
        }

        RoutingCommands::RuleAdd {
            outbound,
            domain,
            ip,
            port,
            protocol,
            network,
        } => {
            if domain.is_none() && ip.is_none() && port.is_none() && protocol.is_none() {
                bail!("At least one of --domain, --ip, --port, or --protocol is required");
            }

            let valid_outbounds = ["proxy", "direct", "block"];
            if !valid_outbounds.contains(&outbound.as_str()) {
                bail!(
                    "Invalid outbound tag '{}'. Must be one of: proxy, direct, block",
                    outbound
                );
            }

            let rule = RoutingRule {
                outbound_tag: outbound,
                domain: domain.map(|d| d.split(',').map(|s| s.trim().to_string()).collect()),
                ip: ip.map(|i| i.split(',').map(|s| s.trim().to_string()).collect()),
                port,
                protocol: protocol
                    .map(|p| p.split(',').map(|s| s.trim().to_string()).collect()),
                network,
                enabled: true,
            };

            let config = storage::load_config()?;
            let mut rulesets = storage::load_routing_rulesets()?;
            let active_id = &config.routing.active_ruleset;

            let Some(rs) = rulesets.iter_mut().find(|r| r.id == *active_id) else {
                bail!("Active ruleset '{}' not found", active_id);
            };

            rs.rules.push(rule);
            let remarks = rs.remarks.clone();
            let rule_index = rs.rules.len() - 1;
            storage::save_routing_rulesets(&rulesets)?;
            println!("Rule added to ruleset '{}' (index {})", remarks, rule_index);

            Ok(())
        }

        RoutingCommands::RuleRm { index } => {
            let config = storage::load_config()?;
            let mut rulesets = storage::load_routing_rulesets()?;
            let active_id = &config.routing.active_ruleset;

            let Some(rs) = rulesets.iter_mut().find(|r| r.id == *active_id) else {
                bail!("Active ruleset '{}' not found", active_id);
            };

            if index >= rs.rules.len() {
                bail!(
                    "Rule index {} out of range (ruleset has {} rules)",
                    index,
                    rs.rules.len()
                );
            }
            let removed = rs.rules.remove(index);
            let remarks = rs.remarks.clone();
            storage::save_routing_rulesets(&rulesets)?;
            println!(
                "Removed rule #{} (outbound: {}) from '{}'",
                index, removed.outbound_tag, remarks
            );

            Ok(())
        }
    }
}
