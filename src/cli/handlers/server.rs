use crate::cli::app::{ProtocolArg, ServerCommands};
use crate::cli::output;
use crate::core::session::SessionInfo;
use crate::core::singbox_config_gen::Servers;
use crate::core::{manager, plan};
use crate::models::app_config::{GeneralConfig, OutputFormat};
use crate::models::profile::{ConfigType, ProfileItem, StreamSecurity};
use crate::say;
use crate::services::speed_test::{Failure, TestResult};
use crate::services::{config_parser, fallback, speed_test, storage, traffic};
use crate::utils::fail::Fail;
use crate::utils::text::{self, printable};
use crate::utils::{fields, process};
use anyhow::{bail, Result};
use std::collections::HashMap;
use std::io::IsTerminal;

pub async fn handle(cmd: ServerCommands, format: &OutputFormat) -> Result<()> {
    match cmd {
        ServerCommands::List { sub } => {
            let servers = storage::load_servers()?;
            let general = storage::load_config()?.general;
            let order = fallback::order(&general, &servers).into_iter();
            let order = order.filter(|_| general.fallback);
            let places: Vec<(usize, String)> =
                order.map(|(place, s)| (place, s.id.clone())).collect();
            let servers: Vec<(usize, ProfileItem)> = (1..).zip(servers).collect();

            let filtered = if let Some(ref filter) = sub {
                let filter_lower = filter.to_lowercase();
                let filter_str = filter.as_str();

                // Try to find subscription by ID or name (case-insensitive)
                let sub_found = storage::load_subscriptions()?.into_iter().find(|s| {
                    s.id == filter_str
                        || s.id.starts_with(filter_str)
                        || s.remarks.to_lowercase() == filter_lower
                        || s.remarks.to_lowercase().contains(&filter_lower)
                });

                if let Some(subscription) = sub_found {
                    // Filter servers by subscription_id
                    servers
                        .into_iter()
                        .filter(|(_, s)| s.subscription_id.as_deref() == Some(&subscription.id))
                        .collect::<Vec<_>>()
                } else {
                    // No subscription found, try server ID match
                    servers
                        .into_iter()
                        .filter(|(_, s)| {
                            s.id == filter_str
                                || s.id.starts_with(filter_str)
                                || s.remarks.to_lowercase().contains(&filter_lower)
                        })
                        .collect::<Vec<_>>()
                }
            } else {
                servers
            };

            if filtered.is_empty() && !matches!(format, OutputFormat::Json) {
                if let Some(filter) = sub {
                    say!("No servers found for: {}", filter);
                } else {
                    say!("No servers found. Add one with: v2rayr server add");
                }
            } else {
                let active = general.active_server_id.as_deref();
                output::print_servers(&filtered, active, &places, format);
            }
        }

        ServerCommands::Add {
            protocol,
            address,
            port,
            password,
            username,
            uuid,
            flow,
            wg_address,
            insecure,
            remarks,
            network,
            tls,
            sni,
            method,
            path,
            host,
            alpn,
            fingerprint,
            public_key,
            short_id,
        } => {
            let config_type = match protocol {
                ProtocolArg::Vmess => ConfigType::VMess,
                ProtocolArg::Vless => ConfigType::VLESS,
                ProtocolArg::Ss => ConfigType::Shadowsocks,
                ProtocolArg::Trojan => ConfigType::Trojan,
                ProtocolArg::Socks => ConfigType::Socks,
                ProtocolArg::Http => ConfigType::Http,
                ProtocolArg::Hysteria2 => ConfigType::Hysteria2,
                ProtocolArg::Tuic => ConfigType::Tuic,
                ProtocolArg::Anytls => ConfigType::AnyTls,
                ProtocolArg::Wireguard => ConfigType::WireGuard,
            };

            let mut profile = ProfileItem::new(config_type, address, port);
            profile.password = password;
            profile.remarks = remarks.unwrap_or_default();
            profile.username = method.or(username);
            profile.uuid = uuid;
            profile.flow = flow;
            profile.wg_address = wg_address;
            profile.allow_insecure = insecure;
            profile.path = path;
            profile.host = host;
            profile.sni = sni;
            profile.alpn = alpn;
            profile.fingerprint = fingerprint;
            profile.public_key = public_key;
            profile.short_id = short_id;

            profile.network = config_parser::parse_network_str(&network);
            profile.stream_security = match tls.as_str() {
                "tls" => StreamSecurity::Tls,
                "reality" => StreamSecurity::Reality,
                _ => StreamSecurity::None,
            };

            profile.check()?;
            let id = profile.id.clone();
            storage::add_servers(vec![profile])?;
            say!("Server added: {}", text::short_id(&id));
            output::result(serde_json::json!({ "id": id }));
        }

        ServerCommands::Rm { servers } => {
            let found = servers
                .iter()
                .map(|q| find(q))
                .collect::<Result<Vec<ProfileItem>>>()?;
            refuse_in_use(&found)?;
            let ids: Vec<String> = found.iter().map(|s| s.id.clone()).collect();
            let (general, stored) = (storage::load_config()?.general, storage::load_servers()?);
            storage::remove_servers(&ids)?;
            for server in found {
                let place = fallback::places(&general, &stored, |s| s.id == server.id);
                let place = place.map(|place| format!(", {place}")).unwrap_or_default();
                say!("Server removed: {}{}", server.label(), place);
            }
            say_how_to_replace(&general, &stored, |s| ids.contains(&s.id));
        }

        ServerCommands::Set {
            server,
            field,
            mut value,
        } => {
            if field == "id" {
                bail!("The id of a server cannot be changed");
            }
            let profile = find(&server)?;
            if matches!(field.as_str(), "via" | "exit") && !value.is_empty() {
                value = storage::find_chain_server(&value, &profile.id)?;
            }
            if field == "members" {
                let names = value.split(',').map(str::trim).filter(|m| !m.is_empty());
                let ids: Result<Vec<String>> = names.map(member).collect();
                value = ids?.join(",");
            }
            let label = storage::modify_server(&profile.id, |stored| {
                fields::set(stored, &field, &value)?;
                stored.updated_at = chrono::Utc::now().timestamp();
                Ok(stored.label())
            })?;
            say!("{} of '{}' updated", field, label);
        }

        ServerCommands::Group { name, members, sub } => {
            let mut group = ProfileItem::new(ConfigType::Group, "group".into(), 0);
            group.remarks = name;
            for name in &members {
                group.members.push(member(name)?);
            }
            if let Some(query) = sub {
                let sub = storage::find_subscription(&query)?;
                group.member_sub = Some(sub.id);
            }
            let (id, label) = (group.id.clone(), group.label());
            storage::add_servers(vec![group])?;
            say!("Group added: {}", label);
            output::result(serde_json::json!({ "id": id }));
        }

        ServerCommands::Dedupe => {
            let general = storage::load_config()?.general;
            let removed = storage::dedupe_servers(&fallback::in_use(&general))?;
            for name in &removed {
                say!("  - {}", name);
            }
            say!("Removed {} duplicate(s)", removed.len());
            output::result(serde_json::json!({ "removed": removed }));
        }

        ServerCommands::Sort { by } => {
            storage::modify_servers(|servers| {
                servers.sort_by(|a, b| by.compare(a, b));
                Ok(())
            })?;
            say!("Servers sorted. Their numbers in `server list` have changed");
        }

        ServerCommands::Prune { yes, dry_run } => process::stoppable(prune(yes, dry_run)).await?,

        ServerCommands::Show { server } => {
            let server = find(&server)?;
            let usage = traffic::by_server().remove(&server.id).unwrap_or_default();
            match format {
                OutputFormat::Json => {
                    let mut json = serde_json::to_value(&server)?;
                    let ((up, down), (all_up, all_down)) = (usage.today(), usage.total);
                    json["traffic"] = serde_json::json!({
                        "up_today": up, "down_today": down, "up_total": all_up, "down_total": all_down,
                    });
                    output::print_json(&json)
                }
                _ => output::print_server_detail(&server, &usage),
            }
        }

        ServerCommands::Config { server, tun } => {
            let server = find(&server)?;
            let mut config = storage::load_config()?;
            let plan = plan::build(&server, &config)?;
            let for_tun = tun || config.general.tun_mode;
            manager::find_ports(&plan, &mut config, for_tun, &Default::default())?;
            output::print_json(&if tun {
                manager::find_binary(plan.core, &config)?;
                manager::generate_tun(&plan, &config, Servers::Inside)?
            } else {
                manager::build_config(&plan, &config)?
            });
        }

        ServerCommands::Select { server } => {
            let server = find(&server)?;
            storage::modify_config(|config| {
                let servers = storage::load_servers()?;
                fallback::make_first(&mut config.general, &servers, &server.id);
                Ok(())
            })?;
            say!("Active server set to: {}", server.label());
        }
    }

    Ok(())
}

/// Id of a server that may be in a group.
fn member(query: &str) -> Result<String> {
    let server = storage::find_server(query)?;
    if server.config_type == ConfigType::Group {
        bail!("'{}' is a group itself", server.label());
    }
    Ok(server.id)
}

/// Servers that `prune` tests again with the dead ones although they answered. When none of
/// them does so any more, the reason is not the servers. One alone could stop by chance.
const WITNESSES: usize = 3;

async fn prune(yes: bool, dry_run: bool) -> Result<()> {
    let mut servers = storage::load_servers()?;
    servers.retain(|s| s.config_type != ConfigType::Group);
    if servers.is_empty() {
        say!("No servers to test");
        output::result(serde_json::json!({ "dead": [], "removed": 0 }));
        return Ok(());
    }
    let config = storage::load_config()?;
    say!("Testing {} servers...", servers.len());
    let results = speed_test::real_delays(&servers, &config, false).await?;
    let answered = speed_test::by_delay(&results);
    let (mut failed, mut untested) = (HashMap::new(), Vec::new());
    for (index, result) in &results {
        let server = &servers[*index];
        match result {
            Ok(_) => {}
            Err(e) if e.is_no_answer() => {
                failed.insert(server.id.clone(), e.to_string());
            }
            Err(e) => untested.push((server, e.to_string())),
        }
    }
    let tested = results.len();
    storage::save_latencies(&speed_test::by_id(&servers, results), true)?;

    let report_untested = |untested: &[(&ProfileItem, String)]| {
        if !untested.is_empty() {
            say!("Not tested, so they are kept:");
        }
        for (server, reason) in untested {
            say!("  {}: {}", printable(&server.label()), reason);
        }
    };
    report_untested(&untested);
    if answered.is_empty() {
        bail!("No server answered, so none is removed. This computer may be offline");
    }

    // The user may have connected or edited a server during the test
    let stored = storage::load_servers()?;
    let in_use = fallback::in_use(&storage::load_config()?.general);
    let mut dead = speed_test::dead_servers(
        &stored,
        &storage::load_subscriptions()?,
        &storage::load_routing_rulesets()?,
        &in_use,
    );
    dead.retain(|s| failed.contains_key(&s.id));
    if !dead.is_empty() {
        // One lost packet or a busy computer must not cost a server
        say!("Testing {} that failed once more...", dead.len());
        let witnesses = answered.iter().take(WITNESSES);
        let mut again: Vec<_> = witnesses.map(|(_, i)| servers[*i].clone()).collect();
        let witnesses = again.len();
        again.extend(dead.iter().map(|s| (*s).clone()));
        let results = speed_test::real_delays(&again, &config, false).await?;
        let of = |index| results.iter().find(|(i, _)| *i == index).map(|(_, r)| r);
        let silent: Vec<_> = (0..witnesses)
            .filter_map(|i| of(i)?.as_ref().err())
            .collect();
        if silent.len() == witnesses {
            bail!(
                "'{}' answered before, but not now ({}), so no server is removed. The network may be down",
                again[0].label(),
                silent[0]
            );
        }
        let untested = results.iter().filter_map(|(i, r)| match r {
            Err(e) if !e.is_no_answer() => Some((&again[*i], e.to_string())),
            _ => None,
        });
        report_untested(&untested.collect::<Vec<_>>());
        let results = speed_test::by_id(&again, results);
        let gone = |r: &TestResult| r.as_ref().is_err_and(Failure::is_no_answer);
        dead.retain(|s| results.iter().any(|(id, r)| *id == s.id && gone(r)));
        let answered = results.into_iter().filter(|(_, r)| r.is_ok());
        storage::save_latencies(&answered.collect::<Vec<_>>(), true)?;
    }
    let report = |removed: usize| {
        let as_json = |s: &&ProfileItem| {
            let reason = &failed[&s.id];
            serde_json::json!({ "id": s.id, "name": s.label(), "error": reason })
        };
        let dead: Vec<_> = dead.iter().map(as_json).collect();
        output::result(serde_json::json!({ "dead": dead, "removed": removed }));
    };
    if dead.is_empty() {
        report(0);
        say!(
            "Nothing to remove, {} of {} servers failed",
            failed.len(),
            tested
        );
        return Ok(());
    }
    say!("These servers do not answer:");
    for server in &dead {
        say!(
            "  {} ({}:{}): {}",
            printable(&server.label()),
            printable(&server.address),
            server.port,
            failed[&server.id]
        );
    }
    if dead.iter().any(|s| s.subscription_id.is_some()) {
        say!("Those of a subscription come back with its next update if it still offers them.");
    }
    if dry_run {
        say!("{} of {} would be removed", dead.len(), stored.len());
        report(0);
        return Ok(());
    }
    if !yes
        && !confirm(&format!(
            "Remove {} of {} servers?",
            dead.len(),
            stored.len()
        ))
        .await?
    {
        say!("Nothing was removed");
        report(0);
        return Ok(());
    }
    let ids: Vec<String> = dead.iter().map(|s| s.id.clone()).collect();
    let removed = storage::remove_servers(&ids)?;
    say!("Removed {} servers", removed);
    report(removed);
    Ok(())
}

/// The connection would go on, but could never be made again.
pub fn refuse_in_use(servers: &[ProfileItem]) -> Result<()> {
    manager::cleanup_after_crash();
    let used = SessionInfo::load().map(|s| s.server_id);
    match servers.iter().find(|s| Some(&s.id) == used.as_ref()) {
        Some(server) => Err(Fail::new(
            "in_use",
            1,
            format!("'{}' is connected, so nothing was removed", server.label()),
            "v2rayr disconnect",
        )
        .into()),
        None => Ok(()),
    }
}

/// After the removal of servers that were chosen to take over.
pub fn say_how_to_replace(
    general: &GeneralConfig,
    stored: &[ProfileItem],
    is_removed: impl Fn(&ProfileItem) -> bool,
) {
    let mut chosen = fallback::chosen(general, stored).into_iter();
    if general.fallback && chosen.any(is_removed) {
        say!("Choose another one with: v2rayr fallback add <server>");
    }
}

async fn confirm(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!("Nobody can answer here. Add --yes to do it without asking");
    }
    eprint!("{} [y/N] ", question);
    // In the background, or Ctrl+C would do nothing here
    let line = tokio::task::spawn_blocking(|| std::io::stdin().lines().next());
    let answer = line.await?.transpose()?.unwrap_or_default();
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

fn find(query: &str) -> Result<ProfileItem> {
    storage::find_server(query)
}
