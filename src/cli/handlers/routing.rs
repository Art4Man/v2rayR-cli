use crate::cli::app::RoutingCommands;
use crate::models::app_config::OutputFormat;
use crate::models::routing::{RoutingRule, RoutingRuleset};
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
                    storage::modify_config(|config| {
                        config.routing.active_ruleset = r.id.clone();
                        Ok(())
                    })?;
                    println!("Active ruleset set to: {} ({})", r.remarks, r.id);
                }
                None => {
                    let ids: Vec<&str> = rulesets.iter().map(|r| r.id.as_str()).collect();
                    bail!(
                        "Ruleset not found: {}. Available: {}",
                        ruleset,
                        ids.join(", ")
                    );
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
                protocol: protocol.map(|p| p.split(',').map(|s| s.trim().to_string()).collect()),
                network,
                enabled: true,
            };

            let config = storage::load_config()?;
            let (remarks, rule_index) =
                modify_ruleset(&config.routing.active_ruleset, |ruleset| {
                    ruleset.rules.push(rule);
                    Ok((ruleset.remarks.clone(), ruleset.rules.len() - 1))
                })?;
            println!("Rule added to ruleset '{}' (index {})", remarks, rule_index);

            Ok(())
        }

        RoutingCommands::RuleRm { index } => {
            let config = storage::load_config()?;
            let (remarks, removed) = modify_ruleset(&config.routing.active_ruleset, |ruleset| {
                if index >= ruleset.rules.len() {
                    bail!(
                        "Rule index {} out of range (ruleset has {} rules)",
                        index,
                        ruleset.rules.len()
                    );
                }
                Ok((ruleset.remarks.clone(), ruleset.rules.remove(index)))
            })?;
            println!(
                "Removed rule #{} (outbound: {}) from '{}'",
                index, removed.outbound_tag, remarks
            );

            Ok(())
        }
    }
}

fn modify_ruleset<R>(id: &str, change: impl FnOnce(&mut RoutingRuleset) -> Result<R>) -> Result<R> {
    storage::modify_routing_rulesets(|rulesets| {
        let Some(ruleset) = rulesets.iter_mut().find(|r| r.id == id) else {
            bail!("Active ruleset '{}' not found", id);
        };
        change(ruleset)
    })
}
