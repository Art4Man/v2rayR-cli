use crate::cli::app::{Place, RoutingCommands, RuleFields, RulesetFields};
use crate::cli::output;
use crate::models::app_config::OutputFormat;
use crate::models::routing::{RoutingRule, RoutingRuleset};
use crate::say;
use crate::services::{routing, storage};
use crate::utils::{fields, paths};
use anyhow::{ensure, Context, Result};
use std::path::Path;

pub async fn handle(cmd: RoutingCommands, format: &OutputFormat) -> Result<()> {
    match cmd {
        RoutingCommands::Show { ruleset } => {
            let ruleset = routing::load(ruleset.as_deref())?;
            // Programs get the tags with the ids
            let ruleset = match format {
                OutputFormat::Json => ruleset,
                _ => routing::portable(ruleset)?,
            };
            output::print_routing_ruleset(&ruleset, format);
        }

        RoutingCommands::Set { ruleset } => {
            let (ruleset, dns) = routing::activate(&ruleset)?;
            say!(
                "Active ruleset set to: {} ({})",
                ruleset.remarks,
                ruleset.id
            );
            if let Some(dns) = dns {
                say!("Direct DNS set to: {}", dns);
            }
        }

        RoutingCommands::List => {
            let config = storage::load_config()?;
            let rulesets = storage::load_routing_rulesets()?;
            output::print_routing_rulesets(&rulesets, &config.routing.active_ruleset, format);
        }

        RoutingCommands::Create {
            name,
            copy_from,
            fields,
        } => {
            let change = |ruleset: &mut RoutingRuleset| set_ruleset_fields(ruleset, &fields);
            let ruleset = routing::create(&name, copy_from.as_deref(), change)?;
            say!(
                "Created ruleset '{}' ({}) with {} rules",
                ruleset.remarks,
                ruleset.id,
                ruleset.rules.len()
            );
        }

        RoutingCommands::Edit { ruleset, fields } => {
            let old = routing::edit(&ruleset, |r| set_ruleset_fields(r, &fields))?;
            say!("Changed ruleset '{}'", old.remarks);
        }

        RoutingCommands::Move { ruleset, to } => {
            let index = routing::move_to(&ruleset, |from, last| match to {
                Place::Up => from.saturating_sub(1),
                Place::Down => from + 1,
                Place::Top => 0,
                Place::Bottom => last,
            })?;
            say!("'{}' is now number {} in the list", ruleset, index + 1);
        }

        RoutingCommands::Rename { ruleset, name } => {
            let old = routing::edit(&ruleset, |r| {
                r.remarks = name.clone();
                Ok(())
            })?;
            say!("Renamed ruleset '{}' to '{}'", old.remarks, name.trim());
        }

        RoutingCommands::Delete { ruleset } => {
            let deleted = routing::delete(&ruleset)?;
            if routing::is_preset(&deleted.id) {
                say!(
                    "'{}' is built in and cannot be removed. Its original name and rules are back",
                    deleted.remarks
                );
            } else {
                say!("Deleted ruleset '{}'", deleted.remarks);
            }
        }

        RoutingCommands::Update { ruleset } => {
            let id = routing::load(ruleset.as_deref())?.id;
            print_changed(routing::update(&id).await?);
        }

        RoutingCommands::Import {
            source,
            name,
            into,
            append,
            ..
        } => {
            let is_url = |s: &&str| s.starts_with("http://") || s.starts_with("https://");
            let url = source.as_deref().filter(is_url);
            let (text, default_name) = match &source {
                None => (
                    arboard::Clipboard::new()
                        .and_then(|mut cb| cb.get_text())
                        .context("Failed to read clipboard")?,
                    "Imported",
                ),
                Some(source) if is_url(&source.as_str()) => {
                    let url = source;
                    let path = url.split(['?', '#']).next().unwrap_or(url);
                    let file = path.rsplit('/').next().unwrap_or(url);
                    let name = file.split('.').next().filter(|n| !n.is_empty());
                    let text = routing::download(url).await;
                    (
                        text.with_context(|| format!("Failed to download {}", url))?,
                        name.unwrap_or("Imported"),
                    )
                }
                Some(path) => {
                    let text = std::fs::read_to_string(path)
                        .with_context(|| format!("Failed to read file: {}", path))?;
                    let name = Path::new(path).file_stem().and_then(|n| n.to_str());
                    (text, name.unwrap_or("Imported"))
                }
            };
            if let Some(ruleset) = into {
                print_changed(routing::import_into(&ruleset, &text, append)?);
                return Ok(());
            }
            let name = name.as_deref().unwrap_or(default_name);
            for import in routing::import(&text, name, url)? {
                let ruleset = import.ruleset;
                for warning in import.warnings {
                    eprintln!("  ! {}", warning);
                }
                say!(
                    "Imported ruleset '{}' ({}) with {} rules",
                    ruleset.remarks,
                    ruleset.id,
                    ruleset.rules.len()
                );
            }
        }

        RoutingCommands::Export {
            ruleset,
            file,
            clipboard,
        } => {
            let ruleset = routing::load(ruleset.as_deref())?;
            let ruleset = routing::portable(ruleset)?;
            let json = serde_json::to_string_pretty(&ruleset)?;
            if let Some(file) = file {
                paths::write_atomic(Path::new(&file), json.as_bytes())?;
                say!("Exported ruleset '{}' to {}", ruleset.remarks, file);
            } else if clipboard {
                arboard::Clipboard::new()
                    .and_then(|mut cb| cb.set_text(json))
                    .context("Failed to write to the clipboard")?;
                say!("Copied ruleset '{}'", ruleset.remarks);
            } else {
                println!("{}", json);
                output::mark_done();
            }
        }

        RoutingCommands::RuleAdd {
            outbound,
            fields,
            at,
            ruleset,
        } => {
            let mut rule = RoutingRule::new(&routing::outbound(&outbound)?);
            set_fields(&mut rule, &fields)?;
            routing::check_rule(&rule)?;
            let (remarks, rule_index) = modify(ruleset, |ruleset| {
                let index = at.unwrap_or(ruleset.rules.len());
                if index != ruleset.rules.len() {
                    check_index(ruleset, index)?;
                }
                ruleset.rules.insert(index, rule);
                Ok((ruleset.remarks.clone(), index))
            })?;
            say!("Rule added to ruleset '{}' (index {})", remarks, rule_index);
        }

        RoutingCommands::RuleEdit {
            index,
            outbound,
            fields,
            ruleset,
        } => {
            let outbound = outbound.as_deref().map(routing::outbound).transpose()?;
            let remarks = modify(ruleset, |ruleset| {
                check_index(ruleset, index)?;
                let rule = &mut ruleset.rules[index];
                if let Some(outbound) = outbound {
                    rule.outbound_tag = outbound;
                }
                set_fields(rule, &fields)?;
                routing::check_rule(rule)?;
                Ok(ruleset.remarks.clone())
            })?;
            say!("Changed rule #{} of '{}'", index, remarks);
        }

        RoutingCommands::RuleMove { from, to, ruleset } => {
            let remarks = modify(ruleset, |ruleset| {
                check_index(ruleset, from)?;
                check_index(ruleset, to)?;
                let rule = ruleset.rules.remove(from);
                ruleset.rules.insert(to, rule);
                Ok(ruleset.remarks.clone())
            })?;
            say!("Moved rule #{} of '{}' to #{}", from, remarks, to);
        }

        RoutingCommands::RuleEnable { index, ruleset } => set_enabled(ruleset, index, true)?,
        RoutingCommands::RuleDisable { index, ruleset } => set_enabled(ruleset, index, false)?,

        RoutingCommands::RuleRm { index, ruleset } => {
            let (remarks, removed) = modify(ruleset, |ruleset| {
                check_index(ruleset, index)?;
                Ok((ruleset.remarks.clone(), ruleset.rules.remove(index)))
            })?;
            say!(
                "Removed rule #{} (outbound: {}) from '{}'",
                index,
                routing::outbound_name(&removed.outbound_tag, &storage::load_servers()?),
                remarks
            );
        }
    }
    Ok(())
}

fn print_changed(import: routing::Import) {
    for warning in import.warnings {
        eprintln!("  ! {}", warning);
    }
    let ruleset = import.ruleset;
    say!(
        "'{}' now has {} rules",
        ruleset.remarks,
        ruleset.rules.len()
    );
}

/// Changes the given ruleset, or the active one.
fn modify<R>(
    ruleset: Option<String>,
    change: impl FnOnce(&mut RoutingRuleset) -> Result<R>,
) -> Result<R> {
    let query = match ruleset {
        Some(query) => query,
        None => storage::load_config()?.routing.active_ruleset,
    };
    routing::modify(&query, change)
}

fn set_ruleset_fields(ruleset: &mut RoutingRuleset, new: &RulesetFields) -> Result<()> {
    if let Some(last) = &new.final_outbound {
        ruleset.final_outbound = routing::outbound(last)?;
    }
    for (path, value) in [("domain_strategy", &new.domain_strategy), ("url", &new.url)] {
        if let Some(value) = value {
            fields::set(ruleset, path, value.trim())?;
        }
    }
    Ok(())
}

fn set_fields(rule: &mut RoutingRule, new: &RuleFields) -> Result<()> {
    for (path, value) in [
        ("remarks", &new.name),
        ("domain", &new.domain),
        ("ip", &new.ip),
        ("port", &new.port),
        ("protocol", &new.protocol),
        ("network", &new.network),
        ("process", &new.process),
        ("inbound", &new.inbound),
        ("use_for", &new.use_for),
    ] {
        if let Some(value) = value {
            fields::set(rule, path, value.trim())?;
        }
    }
    Ok(())
}

fn set_enabled(ruleset: Option<String>, index: usize, enabled: bool) -> Result<()> {
    let remarks = modify(ruleset, |ruleset| {
        check_index(ruleset, index)?;
        let rule = &mut ruleset.rules[index];
        rule.enabled = enabled;
        if enabled {
            routing::check_rule(rule)?;
        }
        Ok(ruleset.remarks.clone())
    })?;
    let state = if enabled { "on" } else { "off" };
    say!("Turned {} rule #{} of '{}'", state, index, remarks);
    Ok(())
}

fn check_index(ruleset: &RoutingRuleset, index: usize) -> Result<()> {
    ensure!(
        index < ruleset.rules.len(),
        "Rule index {} out of range (ruleset has {} rules)",
        index,
        ruleset.rules.len()
    );
    Ok(())
}
