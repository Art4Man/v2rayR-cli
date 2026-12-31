use crate::cli::app::FallbackCommands;
use crate::cli::handlers::config::CHOOSE_FALLBACK;
use crate::cli::handlers::connect::{install_cores_for, on_off};
use crate::cli::output;
use crate::core::manager;
use crate::core::session::SessionInfo;
use crate::models::profile::ProfileItem;
use crate::say;
use crate::services::{fallback, monitor, storage};
use crate::utils::process;
use crate::utils::text::{ordinal, printable};
use anyhow::{bail, Result};
use serde_json::json;

pub async fn handle(command: Option<FallbackCommands>) -> Result<()> {
    match command.unwrap_or(FallbackCommands::List) {
        FallbackCommands::List => {}
        FallbackCommands::On => turn(true)?,
        FallbackCommands::Off => turn(false)?,
        FallbackCommands::Set { servers } => choose(&servers, true).await?,
        FallbackCommands::Add { servers } => choose(&servers, false).await?,
        FallbackCommands::Rm { servers } => remove(&servers)?,
    }
    show()
}

fn turn(on: bool) -> Result<()> {
    storage::modify_config(|config| {
        config.general.fallback = on;
        Ok(())
    })
}

fn find(queries: &[String]) -> Result<Vec<ProfileItem>> {
    let find = |query: &String| storage::find_server(query);
    queries.iter().map(find).collect()
}

/// Whoever chooses servers wants them to be used, so this also turns them on.
async fn choose(queries: &[String], replace: bool) -> Result<()> {
    let mut servers = find(queries)?;
    let config = storage::modify_config(|config| {
        let first = config.general.active_server_id.clone();
        if let Some(server) = servers.iter().find(|s| Some(&s.id) == first.as_ref()) {
            say!("'{}' is your 1st server already", server.label());
        }
        servers.retain(|s| Some(&s.id) != first.as_ref());
        if servers.is_empty() {
            bail!("Choose other servers than the 1st one");
        }
        for server in &servers {
            fallback::check(server, config)?;
        }
        let stored = storage::load_servers()?;
        let general = &mut config.general;
        if replace {
            general.fallback_servers.clear();
        }
        let end = 2 + fallback::chosen(general, &stored).len();
        let ids: Vec<String> = servers.iter().map(|s| s.id.clone()).collect();
        fallback::put(general, &stored, end, &ids)?;
        general.fallback = true;
        Ok(config.clone())
    })?;

    // Nobody could download or notice anything once the 1st server is down
    if let Err(e) = install_cores_for(&servers, &config).await {
        eprintln!("Warning: {:#}", e);
    }
    if monitor::is_offline() {
        eprintln!("Warning: this computer has no internet, so they were not tested");
        return Ok(());
    }
    say!("Testing them...");
    let tested: Vec<&ProfileItem> = servers.iter().collect();
    let results = process::stoppable(fallback::test(&tested, &config)).await?;
    for (server, result) in servers.iter().zip(results) {
        let name = printable(&server.label());
        match result {
            Ok(_) => {}
            Err(e) if e.is_no_answer() => eprintln!("Warning: '{}' failed the test: {}", name, e),
            Err(e) => eprintln!("Warning: '{}' was not tested: {}", name, e),
        }
    }
    Ok(())
}

fn remove(queries: &[String]) -> Result<()> {
    let servers = find(queries)?;
    let stored = storage::load_servers()?;
    storage::modify_config(|config| {
        let general = &mut config.general;
        let chosen = fallback::chosen(general, &stored);
        for server in &servers {
            if Some(&server.id) == general.active_server_id.as_ref() {
                let hint = "Connect to another one to change that";
                bail!("'{}' is your 1st server. {}", server.label(), hint);
            }
            if !chosen.iter().any(|s| s.id == server.id) {
                bail!("'{}' is not one of the chosen servers", server.label());
            }
        }
        for server in &servers {
            fallback::remove(general, &stored, &server.id);
        }
        Ok(())
    })
}

fn show() -> Result<()> {
    let general = storage::load_config()?.general;
    let (servers, subs) = (storage::load_servers()?, storage::load_subscriptions()?);
    let order = fallback::order(&general, &servers);
    let session = manager::get_running_core().and_then(|_| SessionInfo::load());
    let is_used = |server: &ProfileItem| session.as_ref().is_some_and(|s| s.server_id == server.id);

    say!("Fallback servers: {}", on_off(general.fallback));
    if order.first().is_none_or(|(place, _)| *place != 1) {
        say!("1st: the server that you connect to");
    }
    for (place, server) in &order {
        let state = match server.latency {
            _ if server.test_failed => " (the last test failed)".to_string(),
            Some(delay) => format!(" ({} ms)", delay),
            None => String::new(),
        };
        let used = if is_used(server) { ", in use" } else { "" };
        say!("{}: {}{}{}", ordinal(*place), server.label(), state, used);
    }
    if fallback::chosen(&general, &servers).is_empty() {
        say!("Choose the 2nd and the 3rd with: {}", CHOOSE_FALLBACK);
    } else if !general.fallback {
        say!("Turn them on with: v2rayr fallback on");
    } else if session.as_ref().is_some_and(|s| !s.can_check) {
        say!("They do not take over from this connection, because nothing can test it");
    } else if session
        .as_ref()
        .is_some_and(|s| fallback::needs_reconnect(s, &general, &servers, &subs))
    {
        say!("The connection does not know all of them yet. Use them with: v2rayr reconnect");
    }

    let servers: Vec<_> = order
        .iter()
        .map(|(place, server)| {
            json!({
                "place": place,
                "id": server.id,
                "name": server.label(),
                "in_use": is_used(server),
                "delay_ms": server.latency,
                "test_failed": server.test_failed,
            })
        })
        .collect();
    output::result(json!({ "enabled": general.fallback, "servers": servers }));
    Ok(())
}
