use crate::cli::app::{AutostartArg, Toggle};
use crate::cli::handlers::core::print_progress;
use crate::cli::output;
use crate::core::manager;
use crate::core::session::SessionInfo;
use crate::models::app_config::{AppConfig, OutputFormat};
use crate::models::profile::{ConfigType, CoreType, ProfileItem};
use crate::services::autostart::Autostart;
use crate::services::monitor::Health;
use crate::services::{
    autostart, core_updater, monitor, speed_test, storage, subscription, system_proxy, traffic, tun,
};
use crate::utils::text::{duration, format_bytes, printable, truncate};
use crate::utils::{http, paths, process};
use anyhow::{bail, Context, Result};
use crossterm::cursor::MoveToColumn;
use crossterm::terminal::{Clear, ClearType};
use std::io::{IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{Duration, Instant};

pub async fn handle_connect(
    server: Option<String>,
    socks_port: Option<u16>,
    http_port: Option<u16>,
    allow_lan: bool,
    set_system_proxy: bool,
) -> Result<()> {
    let mut config = storage::load_config()?;
    let profile = match server {
        Some(query) => find(&query)?,
        None => active_server(&config)?,
    };

    // These apply to this connection only
    if let Some(port) = socks_port {
        config.inbound.socks_port = port;
    }
    if let Some(port) = http_port {
        config.inbound.http_port = port;
    }
    config.inbound.allow_lan |= allow_lan;
    config.general.system_proxy_enabled |= set_system_proxy;
    config.validate()?;

    connect(&profile, &config).await?;

    if set_system_proxy {
        storage::modify_config(|c| {
            c.general.system_proxy_enabled = true;
            Ok(())
        })?;
    }
    Ok(())
}

/// Prints the core logs until the connection ends, and ends it when this program is stopped.
pub async fn follow() -> Result<()> {
    let Some(session) = SessionInfo::load() else {
        return Ok(());
    };
    println!("Showing the core log. Press Ctrl+C to disconnect");
    let mut logs = [(paths::xray_log_file(), 0), (paths::access_log_file(), 0)];
    let mut working = None;
    let mut core_pid = manager::get_running_core().map(|(_, pid)| pid);
    let mut next_look = Instant::now();
    let mut stop = std::pin::pin!(process::stop_requested());
    loop {
        for (path, position) in &mut logs {
            print!("{}", printable(&read_new(path, position)));
        }
        std::io::stdout().flush()?;

        if Instant::now() >= next_look {
            next_look = Instant::now() + Duration::from_secs(2);
            if SessionInfo::load().is_none_or(|s| s.started_at != session.started_at) {
                println!("The connection was ended or replaced by another command");
                return Ok(());
            }
            let pid = manager::get_running_core().map(|(_, pid)| pid);
            if pid.is_some() && pid != core_pid {
                println!("The core was restarted");
                core_pid = pid;
                logs.iter_mut().for_each(|(_, position)| *position = 0);
            }
            let now_working = Health::load().map(|h| h.delay_ms.is_some());
            if now_working != working && now_working.is_some() {
                println!(
                    "{}",
                    watch_line(Some(&session), Health::load().as_ref(), true)
                );
            }
            working = now_working.or(working);
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(300)) => {}
            _ = &mut stop => {
                println!();
                return handle_disconnect();
            }
        }
    }
}

/// Complete lines added to a file since `position`. A restarted core begins the file anew.
fn read_new(path: &Path, position: &mut u64) -> String {
    let mut read = || -> std::io::Result<String> {
        let mut file = std::fs::File::open(path)?;
        if file.metadata()?.len() < *position {
            *position = 0;
        }
        file.seek(SeekFrom::Start(*position))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let complete = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        *position += complete as u64;
        Ok(String::from_utf8_lossy(&bytes[..complete]).into_owned())
    };
    read().unwrap_or_default()
}

pub async fn handle_reconnect() -> Result<()> {
    let config = storage::load_config()?;
    connect(&active_server(&config)?, &config).await
}

pub async fn handle_switch(server: String) -> Result<()> {
    connect(&find(&server)?, &storage::load_config()?).await
}

pub fn handle_disconnect() -> Result<()> {
    if manager::disconnect()? {
        println!("Disconnected");
    } else {
        println!("Not connected");
    }
    Ok(())
}

fn describe_check(result: &Result<Option<u32>>) -> String {
    match result {
        Ok(Some(ms)) => format!("✓ The server works ({} ms)", ms),
        Ok(None) => "- The server was not tested (direct mode or a raw config)".to_string(),
        Err(e) => format!("✗ No traffic gets through. {}", e),
    }
}

fn describe_lan(info: &SessionInfo) -> Option<String> {
    match info.lan_port {
        Some(port) => Some(format!("port {} (SOCKS and HTTP, with password)", port)),
        None => info
            .open_to_lan
            .then(|| "SOCKS and HTTP ports, without a password".to_string()),
    }
}

pub async fn handle_status(format: &OutputFormat) -> Result<()> {
    manager::cleanup_after_crash();
    let config = storage::load_config()?;
    let running = manager::get_running_core();
    let info = running.and_then(|_| SessionInfo::load());
    let check = match &info {
        Some(info) => Some(monitor::check(info, &config.ping).await),
        None => None,
    };
    let server = match (&info, &config.general.active_server_id) {
        (Some(info), _) => Some(info.server.clone()),
        (None, Some(id)) => storage::find_server(id)?.map(|s| s.label()),
        (None, None) => None,
    };
    let (socks_port, http_port) = match &info {
        Some(info) => (info.socks_port, info.http_port),
        None => (
            Some(config.inbound.socks_port),
            Some(config.inbound.http_port),
        ),
    };

    if matches!(format, OutputFormat::Json) {
        let delay = check
            .as_ref()
            .and_then(|c| c.as_ref().ok().copied().flatten());
        output::print_json(&serde_json::json!({
            "connected": running.is_some(),
            // null: not tested
            "working": match &check {
                Some(Ok(Some(_))) => Some(true),
                Some(Err(_)) => Some(false),
                _ => None,
            },
            "delay_ms": delay,
            "connected_since": info.as_ref().map(|i| i.started_at),
            "core": running.map(|r| r.0),
            "pid": running.map(|r| r.1),
            "server": server,
            "socks_port": socks_port,
            "http_port": http_port,
            "lan_port": info.as_ref().and_then(|i| i.lan_port),
            "open_to_lan": info.as_ref().is_some_and(|i| i.open_to_lan),
            "system_proxy": system_proxy::is_active(),
            "tun": tun::is_running(),
            "monitored": monitor::is_running(),
        }));
        return Ok(());
    }

    let Some((core, pid)) = running else {
        println!(
            "Status:  {}",
            match monitor::is_running() {
                true => "Restarting, the core stopped",
                false => "Disconnected",
            }
        );
        return Ok(());
    };
    println!("Status:  Connected");
    if let Some(check) = &check {
        println!("Test:    {}", describe_check(check));
    }
    if let Some(server) = server {
        println!("Server:  {}", server);
    }
    if let Some(info) = &info {
        let seconds = chrono::Utc::now().timestamp() - info.started_at;
        println!("Time:    {}", duration(seconds));
    }
    println!("Core:    {} (PID {})", core, pid);
    for (name, port) in [("SOCKS:", socks_port), ("HTTP:", http_port)] {
        if let Some(port) = port {
            println!("{:<8} 127.0.0.1:{}", name, port);
        }
    }
    if let Some(lan) = info.as_ref().and_then(describe_lan) {
        println!("LAN:     {}", lan);
    }
    println!("Proxy:   {}", on_off(system_proxy::is_active()));
    println!("TUN:     {}", on_off(tun::is_running()));
    let alerts = config.general.notifications && monitor::is_running();
    println!("Alerts:  {}", on_off(alerts));
    Ok(())
}

/// Redraws one line until Ctrl+C. The connection is not affected.
pub async fn handle_watch() -> Result<()> {
    const STEP: Duration = Duration::from_secs(1);
    let client = http::client(None)?.no_proxy().timeout(STEP).build()?;
    let terminal = std::io::stdout().is_terminal();
    let mut last: Option<(Instant, (u64, u64))> = None;
    let mut stop = std::pin::pin!(tokio::signal::ctrl_c());
    loop {
        manager::cleanup_after_crash();
        let running = manager::get_running_core();
        let info = running.and_then(|_| SessionInfo::load());
        let totals = match info.as_ref().and_then(|i| Some((i.core, i.stats_port?))) {
            Some((core, port)) => traffic::totals(&client, core, port).await.ok(),
            None => None,
        };
        let now = Instant::now();
        let mut line = watch_line(info.as_ref(), Health::load().as_ref(), running.is_some());
        if let Some((up, down)) = totals {
            let speed = |total: u64, previous: u64, since: Instant| {
                let seconds = now.duration_since(since).as_secs_f64().max(0.1);
                format_bytes((total.saturating_sub(previous) as f64 / seconds) as u64)
            };
            let (since, (last_up, last_down)) = last.unwrap_or((now, (up, down)));
            line += &format!(
                "  ↑ {} ({}/s)  ↓ {} ({}/s)",
                format_bytes(up),
                speed(up, last_up, since),
                format_bytes(down),
                speed(down, last_down, since)
            );
        }
        last = totals.map(|t| (now, t));

        if terminal {
            // A wrapped line could not be erased again
            let width = crossterm::terminal::size().map_or(80, |(width, _)| width);
            let mut out = std::io::stdout();
            crossterm::execute!(out, MoveToColumn(0), Clear(ClearType::CurrentLine))?;
            write!(out, "{}", truncate(&line, width.saturating_sub(1) as usize))?;
            out.flush()?;
        } else {
            println!("{}", line);
        }
        tokio::select! {
            _ = tokio::time::sleep(STEP) => {}
            _ = &mut stop => {
                println!();
                return Ok(());
            }
        }
    }
}

fn watch_line(info: Option<&SessionInfo>, health: Option<&Health>, running: bool) -> String {
    if !running {
        return match monitor::is_running() {
            true => "◌ Restarting, the core stopped".to_string(),
            false => "○ Disconnected".to_string(),
        };
    }
    let state = match health.map(|h| h.delay_ms) {
        Some(Some(ms)) => format!("● Connected  {} ms", ms),
        Some(None) => "✗ No traffic gets through".to_string(),
        None => "● Connected".to_string(),
    };
    let Some(info) = info else {
        return state;
    };
    let seconds = chrono::Utc::now().timestamp() - info.started_at;
    format!("{}  {}  {}", state, info.server, duration(seconds))
}

/// The setting is remembered and applied again on every connect.
pub fn handle_proxy(action: Toggle) -> Result<()> {
    let wanted = match action {
        Toggle::On => true,
        Toggle::Off => false,
        Toggle::Status => {
            println!("System proxy: {}", on_off(system_proxy::is_active()));
            return Ok(());
        }
    };
    let config = storage::modify_config(|c| {
        c.general.system_proxy_enabled = wanted;
        Ok(c.clone())
    })?;
    if !wanted {
        system_proxy::disable_if_ours()?;
        println!("System proxy: off");
    } else if manager::get_running_core().is_some() {
        system_proxy::enable(config.inbound.socks_port, config.inbound.http_port)?;
        println!("System proxy: on");
    } else {
        println!("The system proxy will be set when you connect");
    }
    Ok(())
}

pub fn handle_autostart(action: AutostartArg) -> Result<()> {
    let wanted = match action {
        AutostartArg::On | AutostartArg::Boot => Autostart::Boot,
        AutostartArg::Login => Autostart::Login,
        AutostartArg::Off => Autostart::Off,
        AutostartArg::Status => {
            println!("Autostart: {}", autostart::state());
            return Ok(());
        }
    };
    let config = storage::load_config()?;
    if wanted != Autostart::Off {
        active_server(&config)?;
    }
    match autostart::set(wanted) {
        Err(e) if matches!(action, AutostartArg::On) => {
            eprintln!(
                "Warning: it cannot start at boot, only when you log in: {:#}",
                e
            );
            autostart::set(Autostart::Login)?;
        }
        result => result?,
    }
    if wanted != Autostart::Off && config.general.tun_mode {
        eprintln!(
            "Warning: TUN mode asks for administrator rights, which is not possible at boot or \
             login. Turn it off for autostart: v2rayr config set general.tun_mode false"
        );
    }
    println!("Autostart: {}", autostart::state());
    Ok(())
}

async fn connect(profile: &ProfileItem, config: &AppConfig) -> Result<()> {
    if core_updater::install_missing(profile, config, print_progress).await? {
        println!();
    }
    println!("Connecting to '{}'...", profile.label());
    let session = manager::connect(profile, config)?;
    storage::modify_config(|c| {
        c.general.active_server_id = Some(profile.id.clone());
        Ok(())
    })?;

    println!("Connected (PID: {}, Core: {})", session.pid, session.core);
    println!("  SOCKS: 127.0.0.1:{}", config.inbound.socks_port);
    println!("  HTTP:  127.0.0.1:{}", config.inbound.http_port);
    let info = SessionInfo::load();
    if let Some(lan) = info.as_ref().and_then(describe_lan) {
        println!("  LAN:   {}", lan);
    }
    if system_proxy::is_active() {
        println!("  System proxy: on");
    }
    if config.general.tun_mode {
        println!("  TUN:   on");
    }
    for warning in session.warnings {
        eprintln!("Warning: {}", warning);
    }
    if let Some(info) = info {
        let started = Instant::now();
        let mut result = monitor::check(&info, &config.ping).await;
        // A group needs a moment to find a working member
        while result.is_err() && started.elapsed().as_secs() < 4 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            result = monitor::check(&info, &config.ping).await;
        }
        println!("{}", describe_check(&result));
    }
    Ok(())
}

/// Tests all servers, or those of one subscription, and returns the id of the fastest.
pub async fn find_fastest(sub: Option<String>) -> Result<String> {
    let mut servers = storage::load_servers()?;
    servers.retain(|s| s.config_type != ConfigType::Group);
    if let Some(query) = sub {
        let sub = storage::find_subscription(&query)?
            .with_context(|| format!("Subscription not found: {}", query))?;
        servers.retain(|s| s.subscription_id.as_ref() == Some(&sub.id));
    }
    if servers.is_empty() {
        bail!("There are no servers to test");
    }
    let config = storage::load_config()?;
    for core in [CoreType::Xray, CoreType::Singbox] {
        let on_core = |s: &&ProfileItem| {
            s.via.is_none() && s.effective_core(config.core.default_core) == core
        };
        if let Some(server) = servers.iter().find(on_core) {
            match core_updater::install_missing(server, &config, print_progress).await {
                Ok(true) => println!(),
                Ok(false) => {}
                Err(e) => eprintln!("Warning: {:#}", e),
            }
        }
    }

    println!("Testing {} servers...", servers.len());
    let results = process::stoppable(speed_test::real_delays(&servers, &config)).await?;
    let fastest = speed_test::fastest(&results);
    let reason = results.iter().find_map(|(_, r)| r.as_ref().err().cloned());
    storage::save_latencies(&speed_test::by_id(&servers, results))?;
    let Some((delay, index)) = fastest else {
        let reason = reason.map(|e| format!(" ({})", e)).unwrap_or_default();
        bail!("No server answered{}", reason);
    };
    let name = printable(&servers[index].label());
    println!("The fastest is '{}' ({} ms)", name, delay);
    Ok(servers[index].id.clone())
}

fn find(query: &str) -> Result<ProfileItem> {
    storage::find_server(query)?.with_context(|| format!("Server not found: {}", query))
}

fn active_server(config: &AppConfig) -> Result<ProfileItem> {
    let Some(id) = &config.general.active_server_id else {
        bail!("No server specified and no active server set. Use: v2rayr server select <server>");
    };
    let servers = storage::load_servers()?;
    if let Some(server) = servers.iter().find(|s| s.id == *id) {
        return Ok(server.clone());
    }
    let (server, message) = subscription::replacement(id, config, &servers)
        .context("The active server no longer exists. Select one with: v2rayr server select")?;
    println!("{}", message);
    // Autostart has no terminal
    if !std::io::stdout().is_terminal() {
        monitor::notify("Server replaced", &message);
    }
    Ok(server.clone())
}

fn on_off(value: bool) -> &'static str {
    if value {
        "on"
    } else {
        "off"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_log_lines_are_read_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log");
        let mut position = 0;
        assert_eq!(read_new(&path, &mut position), "");
        std::fs::write(&path, "one\ntw").unwrap();
        assert_eq!(read_new(&path, &mut position), "one\n");
        std::fs::write(&path, "one\ntwo\n").unwrap();
        assert_eq!(read_new(&path, &mut position), "two\n");
        std::fs::write(&path, "new\n").unwrap();
        assert_eq!(read_new(&path, &mut position), "new\n");
        assert_eq!(printable("a\x1b[31m\n"), "a[31m\n");
    }
}
