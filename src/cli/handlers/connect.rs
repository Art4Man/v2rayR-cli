use crate::cli::app::{AutostartArg, Toggle};
use crate::cli::handlers::core::print_progress;
use crate::cli::handlers::logs::{visit_line, NewVisits};
use crate::cli::output;
use crate::core::session::{Replaced, SessionInfo};
use crate::core::{manager, plan};
use crate::models::app_config::AppConfig;
use crate::models::profile::{ConfigType, CoreType, ProfileItem};
use crate::say;
use crate::services::autostart::Autostart;
use crate::services::core_updater::Missing;
use crate::services::monitor::{Health, Problem, State};
use crate::services::{
    autostart, core_updater, fallback, monitor, speed_test, storage, subscription, system_proxy,
    traffic, tun,
};
use crate::utils::fail::{self, Fail};
use crate::utils::text::{duration, format_bytes, local_time, printable, short_id, truncate};
use crate::utils::{http, paths, process};
use anyhow::{anyhow, bail, Context, Result};
use crossterm::cursor::MoveToColumn;
use crossterm::terminal::{Clear, ClearType};
use std::io::{IsTerminal, Write};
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
        Some(query) => storage::find_server(&query)?,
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

    connect(&profile, &config, None).await?;

    if set_system_proxy && system_proxy::is_active() {
        storage::modify_config(|c| {
            c.general.system_proxy_enabled = true;
            Ok(())
        })?;
    }
    Ok(())
}

/// Prints the core logs until the connection ends, and ends it when this program is stopped.
pub async fn follow() -> Result<()> {
    let Some(mut session) = SessionInfo::load() else {
        return Ok(());
    };
    say!("Showing the sites that are opened. Press Ctrl+C to disconnect");
    let mut log = NewVisits::default();
    let mut working = None;
    let mut core_pid = manager::get_running_core().map(|(_, pid)| pid);
    let mut next_look = Instant::now();
    let mut stop = std::pin::pin!(process::stop_requested());
    loop {
        for visit in log.read(usize::MAX) {
            say!("{}", visit_line(&visit));
        }

        if Instant::now() >= next_look {
            next_look = Instant::now() + Duration::from_secs(2);
            monitor::mark_watched();
            let current = SessionInfo::load().filter(|s| s.started_at == session.started_at);
            let Some(current) = current else {
                say!("The connection was ended or replaced by another command");
                return Ok(());
            };
            let pid = manager::get_running_core().map(|(_, pid)| pid);
            if pid.is_some() && pid != core_pid {
                match current.server_id == session.server_id {
                    true => say!("The core was restarted"),
                    false => say!("Switched to '{}'", server_name(&current)),
                }
                core_pid = pid;
                session = current;
            }
            let now_working = Health::load().map(|h| h.delay_ms.is_some());
            if now_working != working && now_working.is_some() {
                say!(
                    "{}",
                    watch_line(Some(&session), Health::load().as_ref(), true)
                );
            }
            working = now_working.or(working);
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(300)) => {}
            _ = &mut stop => {
                say!();
                return handle_disconnect();
            }
        }
    }
}

pub async fn handle_reconnect() -> Result<()> {
    let config = storage::load_config()?;
    let session = manager::get_running_core().and_then(|_| SessionInfo::load());
    // The 1st server may still be down, so the one that stands in for it stays
    if let Some(session) = session.filter(|s| s.instead_of.is_some()) {
        let servers = storage::load_servers()?;
        if let Some(server) = servers.iter().find(|s| s.id == session.server_id) {
            let instead_of = fallback::replaced(&config.general, &servers, server);
            return connect(server, &config, instead_of).await;
        }
    }
    connect(&active_server(&config)?, &config, None).await
}

pub async fn handle_switch(server: String) -> Result<()> {
    let (server, config) = (storage::find_server(&server)?, storage::load_config()?);
    connect(&server, &config, None).await
}

pub fn handle_disconnect() -> Result<()> {
    let (stopped, warning) = manager::disconnect()?;
    if stopped {
        say!("Disconnected");
    } else {
        say!("Not connected");
    }
    if let Some(warning) = warning {
        eprintln!("Warning: {}", warning);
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

fn server_name(info: &SessionInfo) -> String {
    let name = printable(&info.server);
    match &info.instead_of {
        Some(first) => format!("{} (instead of {})", name, printable(&first.name)),
        None => name,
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

/// Everything `status` tells, and `connect` after it is done.
struct Status {
    state: State,
    running: Option<(CoreType, u32)>,
    info: Option<SessionInfo>,
    /// What stopped and is being started again
    restarting: Option<&'static str>,
    /// What the kill switch blocks meanwhile
    blocked: Option<&'static str>,
    /// `None` while not connected. `Some(None)`: not tested
    delay: Option<Result<Option<u32>>>,
    checked_at: Option<i64>,
    outdated: bool,
    /// The fallback servers for the current one
    next: Option<String>,
    /// Whether the 1st server, which another one stands in for, failed its last test
    first_failed: bool,
    config: AppConfig,
}

impl Status {
    fn new(config: &AppConfig, delay: Option<Result<Option<u32>>>) -> Result<Self> {
        let running = manager::get_running_core();
        let info = running.and_then(|_| SessionInfo::load());
        let answers = match &delay {
            Some(Ok(Some(_))) => Some(true),
            Some(Err(_)) => Some(false),
            _ => None,
        };
        let stored = (storage::load_config()?, storage::load_routing_rulesets()?);
        let restarting = monitor::restarting(running.is_some(), info.as_ref());
        let servers = storage::load_servers()?;
        let general = &stored.0.general;
        Ok(Self {
            state: State::new(
                running.is_some(),
                restarting.is_some(),
                answers,
                answers == Some(false) && monitor::is_offline(),
            ),
            outdated: info.as_ref().is_some_and(|i| {
                i.is_outdated(&stored.0, &stored.1)
                    || fallback::needs_reconnect(i, general, &servers)
            }),
            next: info
                .as_ref()
                .and_then(|i| fallback::names(&fallback::next(general, &servers, i))),
            first_failed: info
                .as_ref()
                .and_then(|i| i.instead_of.as_ref())
                .is_some_and(|first| servers.iter().any(|s| s.id == first.id && s.test_failed)),
            checked_at: answers.map(|_| chrono::Utc::now().timestamp()),
            blocked: manager::blocked(),
            restarting,
            running,
            info,
            delay,
            config: config.clone(),
        })
    }

    fn json(&self) -> serde_json::Value {
        let info = self.info.as_ref();
        let config = info.map_or(&self.config, |i| &i.config);
        let (socks_port, http_port) = match info {
            Some(info) => (info.socks_port, info.http_port),
            None => (
                Some(config.inbound.socks_port),
                Some(config.inbound.http_port),
            ),
        };
        let active = || {
            let id = self.config.general.active_server_id.clone()?;
            let server = storage::find_server(&id).ok()?;
            Some((server.id.clone(), server.label()))
        };
        // While its core is started again, a connection still belongs to its server
        let restarting = (self.state == State::Restarting).then(SessionInfo::load);
        let restarting = restarting.flatten();
        let used = info.or(restarting.as_ref());
        let (server_id, server) = used
            .map(|i| (i.server_id.clone(), i.server.clone()))
            .or_else(active)
            .unzip();
        let first = used.and_then(|i| i.instead_of.as_ref());
        serde_json::json!({
            "state": self.state,
            "connected": self.running.is_some(),
            // null: not tested
            "working": match &self.delay {
                Some(Ok(Some(_))) => Some(true),
                Some(Err(_)) => Some(false),
                _ => None,
            },
            "delay_ms": self.delay.as_ref().and_then(|d| d.as_ref().ok().copied().flatten()),
            "checked_at": self.checked_at,
            "connected_since": info.map(|i| i.started_at),
            "core": self.running.map(|r| r.0),
            "pid": self.running.map(|r| r.1),
            "server": server,
            "server_id": server_id,
            "instead_of": first.map(|f| &f.name),
            "instead_of_id": first.map(|f| &f.id),
            "socks_port": socks_port,
            "http_port": http_port,
            "lan_port": info.and_then(|i| i.lan_port),
            "open_to_lan": info.is_some_and(|i| i.open_to_lan),
            "system_proxy": system_proxy::is_active(),
            "tun": self.has_tun(),
            "kill_switch": manager::has_kill_switch(),
            "route_mode": config.routing.routing_mode,
            "ruleset_id": config.routing.active_ruleset,
            "reconnect_needed": self.outdated,
            "monitored": monitor::is_running(),
            "last_error": Problem::load(),
            "log_dir": paths::log_dir(),
        })
    }

    /// Whether programs use it right now.
    fn has_tun(&self) -> bool {
        tun::is_running() && !self.info.as_ref().is_some_and(|i| i.waits_for_tun())
    }

    /// The state as an error with its exit code, unless the connection works.
    fn check(&self) -> Result<()> {
        let restarting = self.restarting.unwrap_or_default();
        let restarting = format!("Not connected, {} and is started again", restarting);
        let (code, exit, message, hint) = match self.state {
            State::Connected => return Ok(()),
            State::NoTraffic => (
                "no_traffic",
                fail::NO_TRAFFIC,
                "Connected, but no traffic gets through",
                "v2rayr connect --fastest",
            ),
            State::Offline => (
                "offline",
                fail::OFFLINE,
                "This computer has no internet",
                "The connection works again once the internet is back",
            ),
            State::Restarting => (
                "restarting",
                fail::NOT_CONNECTED,
                restarting.as_str(),
                "v2rayr status",
            ),
            State::Disconnected => (
                "not_connected",
                fail::NOT_CONNECTED,
                "Not connected",
                "v2rayr connect",
            ),
        };
        Err(Fail::new(code, exit, message, hint).into())
    }
}

/// With `check` the exit code tells whether the connection works.
pub async fn handle_status(check: bool) -> Result<()> {
    manager::cleanup_after_crash();
    let config = storage::load_config()?;
    let info = manager::get_running_core().and_then(|_| SessionInfo::load());
    let delay = match &info {
        Some(info) => Some(monitor::check(info, &config.ping).await),
        None => None,
    };
    let status = Status::new(&config, delay)?;
    output::result(status.json());
    if !output::is_json() {
        print_status(&status);
    }
    match check {
        true => status.check(),
        false => Ok(()),
    }
}

fn print_status(status: &Status) {
    let restarting = format!("Restarting, {}", status.restarting.unwrap_or_default());
    println!(
        "Status:  {}",
        match status.state {
            State::Restarting => restarting.as_str(),
            State::Disconnected => "Disconnected",
            State::Offline => "Connected, but this computer has no internet",
            State::NoTraffic => "Connected, but no traffic gets through",
            State::Connected => "Connected",
        }
    );
    print_details(status);
    if let Some(blocked) = status.blocked {
        println!("{}. Turn it off with: v2rayr disconnect", blocked);
    }
}

fn print_details(status: &Status) {
    let Some((core, pid)) = status.running else {
        if let Some(problem) = Problem::load() {
            let at = local_time(Some(problem.at), "%Y-%m-%d %H:%M");
            println!("Reason:  {} ({})", problem.message, at);
        }
        return;
    };
    if let Some(delay) = &status.delay {
        println!("Test:    {}", describe_check(delay));
    }
    if let Some(info) = &status.info {
        println!("Server:  {}", server_name(info));
        if let Some(next) = &status.next {
            println!("If down: {}", printable(next));
        }
        let seconds = chrono::Utc::now().timestamp() - info.started_at;
        println!("Time:    {}", duration(seconds));
        for (name, port) in [("SOCKS:", info.socks_port), ("HTTP:", info.http_port)] {
            if let Some(port) = port {
                println!("{:<8} 127.0.0.1:{}", name, port);
            }
        }
        if let Some(lan) = describe_lan(info) {
            println!("LAN:     {}", lan);
        }
    }
    println!("Core:    {} (PID {})", core, pid);
    println!("Proxy:   {}", on_off(system_proxy::is_active()));
    println!("TUN:     {}", on_off(status.has_tun()));
    if manager::has_kill_switch() {
        println!("Kill switch: on");
    }
    let alerts = status.config.general.notifications && monitor::is_running();
    println!("Alerts:  {}", on_off(alerts));
    if status.outdated {
        println!("The settings changed since. Use them with: v2rayr reconnect");
    }
    let first = status.info.as_ref().and_then(|i| i.instead_of.as_ref());
    if let Some(first) = first {
        let name = printable(&first.name);
        if status.first_failed {
            let id = short_id(&first.id);
            println!("Test whether '{name}' works again: v2rayr speed ping {id} --real");
        }
        println!("Go back to '{}' with: v2rayr connect", name);
    }
}

/// The state as `status` prints it, from the last check of the monitor.
fn watch_json(totals: Option<(u64, u64)>) -> Result<serde_json::Value> {
    let health = Health::load();
    let delay = health.as_ref().map(|h| match h.delay_ms {
        Some(ms) => Ok(Some(ms)),
        None => Err(anyhow!("The server does not answer")),
    });
    let mut status = Status::new(&storage::load_config()?, delay)?;
    status.checked_at = health.map(|h| h.checked_at);
    let mut json = status.json();
    json["uploaded_bytes"] = totals.map(|t| t.0).into();
    json["downloaded_bytes"] = totals.map(|t| t.1).into();
    Ok(json)
}

/// Redraws one line until Ctrl+C, or prints one JSON object per second. The connection is
/// not affected.
pub async fn handle_watch() -> Result<()> {
    const STEP: Duration = Duration::from_secs(1);
    let client = http::client(None)?.no_proxy().timeout(STEP).build()?;
    let terminal = std::io::stdout().is_terminal();
    let mut last: Option<(Instant, (u64, u64))> = None;
    let mut stop = std::pin::pin!(tokio::signal::ctrl_c());
    loop {
        monitor::mark_watched();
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

        if output::is_json() {
            output::mark_done();
            println!("{}", watch_json(totals)?);
        } else if terminal {
            // A wrapped line could not be erased again
            let width = crossterm::terminal::size().map_or(80, |(width, _)| width);
            let mut out = std::io::stdout();
            crossterm::execute!(out, MoveToColumn(0), Clear(ClearType::CurrentLine))?;
            write!(out, "{}", truncate(&line, width.saturating_sub(1) as usize))?;
            out.flush()?;
        } else {
            say!("{}", line);
        }
        tokio::select! {
            _ = tokio::time::sleep(STEP) => {}
            _ = &mut stop => {
                say!();
                return Ok(());
            }
        }
    }
}

fn watch_line(info: Option<&SessionInfo>, health: Option<&Health>, running: bool) -> String {
    if let Some(what) = monitor::restarting(running, info) {
        let blocked = manager::blocked().map_or(String::new(), |text| format!(". {}", text));
        return format!("◌ Restarting, {}{}", what, blocked);
    }
    if !running {
        return "○ Disconnected".to_string();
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
    format!("{}  {}  {}", state, server_name(info), duration(seconds))
}

/// The setting is remembered and applied again on every connect.
pub fn handle_proxy(action: Toggle) -> Result<()> {
    let wanted = match action {
        Toggle::On => true,
        Toggle::Off => false,
        Toggle::Status => {
            let active = system_proxy::is_active();
            say!("System proxy: {}", on_off(active));
            output::result(serde_json::json!({ "system_proxy": active }));
            return Ok(());
        }
    };
    if wanted && manager::get_running_core().is_none() {
        storage::modify_config(|c| {
            c.general.system_proxy_enabled = true;
            Ok(())
        })?;
        say!("The system proxy will be set when you connect");
        return Ok(());
    }
    let ports = storage::load_config()?.inbound;
    system_proxy::switch(wanted, ports.socks_port, ports.http_port)?;
    say!("System proxy: {}", on_off(wanted));
    Ok(())
}

pub fn handle_autostart(action: AutostartArg) -> Result<()> {
    let wanted = match action {
        AutostartArg::On | AutostartArg::Boot => Autostart::Boot,
        AutostartArg::Login => Autostart::Login,
        AutostartArg::Off => Autostart::Off,
        AutostartArg::Status => {
            let state = autostart::state().to_string();
            say!("Autostart: {}", state);
            output::result(serde_json::json!({ "autostart": state }));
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
    say!("Autostart: {}", autostart::state());
    Ok(())
}

/// `instead_of` is the 1st server when `profile` goes on standing in for it.
async fn connect(
    profile: &ProfileItem,
    config: &AppConfig,
    instead_of: Option<Replaced>,
) -> Result<()> {
    let absent = core_updater::absent_cores(config);
    if !absent.is_empty() {
        let stored = storage::load_servers()?;
        let subs = storage::load_subscriptions()?;
        let route = plan::active_route(config)?;
        let missing = core_updater::missing_for_connection(
            &absent,
            profile,
            &stored,
            &subs,
            config,
            Some(&route),
        );
        install_missing(missing).await?;
    }
    say!("Connecting to '{}'...", profile.label());
    let was_active = manager::is_active();
    let is_first = instead_of.is_none();
    let make = || manager::connect(profile, config, instead_of);
    let (session, is_cancelled) = process::undisturbed(make).await;
    let session = session?;
    if is_cancelled && !was_active {
        manager::disconnect()?;
        std::process::exit(130);
    }
    let general = storage::modify_config(|c| {
        if is_first {
            fallback::make_first(&mut c.general, &storage::load_servers()?, &profile.id);
        }
        Ok(c.general.clone())
    })?;

    say!("Connected (PID: {}, Core: {})", session.pid, session.core);
    say!("  SOCKS: 127.0.0.1:{}", config.inbound.socks_port);
    say!("  HTTP:  127.0.0.1:{}", config.inbound.http_port);
    let info = SessionInfo::load();
    if let Some(lan) = info.as_ref().and_then(describe_lan) {
        say!("  LAN:   {}", lan);
    }
    if system_proxy::is_active() {
        say!("  System proxy: on");
    }
    if config.general.tun_mode {
        let state = if session.in_place { "stayed on" } else { "on" };
        say!("  TUN:   {}", state);
    }
    if config.general.kill_switch {
        say!("  Kill switch: on");
    }
    let servers = storage::load_servers()?;
    let next = info.as_ref().map(|i| fallback::next(&general, &servers, i));
    let next = next.and_then(|servers| fallback::names(&servers));
    if let Some(next) = &next {
        say!("  If down: {}", next);
    }
    for warning in session.warnings {
        eprintln!("Warning: {}", output::clean(&warning));
    }
    if let Some(info) = info {
        let mut result = process::stoppable(first_check(&info, config)).await;
        say!("{}", describe_check(&result));
        if result.is_err() && next.is_some() && !monitor::is_offline() {
            say!("Trying your other servers...");
            if let Some(new) = process::stoppable(wait_for_other(&info)).await {
                let name = printable(&new.server);
                match &new.instead_of {
                    Some(first) => {
                        let first = printable(&first.name);
                        say!("Connected to '{}' instead of '{}'", name, first);
                    }
                    None => say!("Connected to '{}'", name),
                }
                result = process::stoppable(monitor::check(&new, &config.ping)).await;
                say!("{}", describe_check(&result));
            }
        }
        let status = Status::new(config, Some(result))?;
        output::result(status.json());
        return status.check();
    }
    Ok(())
}

async fn first_check(info: &SessionInfo, config: &AppConfig) -> Result<Option<u32>> {
    let started = Instant::now();
    let mut result = monitor::check(info, &config.ping).await;
    // A group needs a moment to find a working member
    while result.is_err() && started.elapsed().as_secs() < 4 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        result = monitor::check(info, &config.ping).await;
    }
    result
}

/// Waits until the monitor has tried the other servers. `None` when no server answers.
async fn wait_for_other(session: &SessionInfo) -> Option<SessionInfo> {
    let started = Instant::now();
    while monitor::is_running() && started.elapsed().as_secs() < 60 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let current = SessionInfo::load().filter(|s| s.started_at == session.started_at)?;
        // The old one may also answer at last
        if Health::load().is_some_and(|h| h.delay_ms.is_some()) {
            return Some(current);
        }
        if Problem::load().is_some_and(|p| p.code == monitor::NONE_ANSWERS) {
            break;
        }
    }
    None
}

/// Downloads the cores that these servers need.
pub async fn install_cores_for(servers: &[ProfileItem], config: &AppConfig) -> Result<()> {
    let absent = core_updater::absent_cores(config);
    if absent.is_empty() {
        return Ok(());
    }
    let (stored, subs) = (storage::load_servers()?, storage::load_subscriptions()?);
    let missing = core_updater::missing_cores(&absent, servers, &stored, &subs, config);
    install_missing(missing).await
}

/// Downloads all of them, also when one fails.
async fn install_missing(missing: Vec<Missing>) -> Result<()> {
    let mut result = Ok(());
    for Missing { core, reason, .. } in missing {
        say!("{}", reason);
        match core_updater::install(core, None, print_progress).await {
            Ok(_) => say!(),
            Err(e) => {
                let text = format!("{} is needed but could not be downloaded", core);
                result = Err(e.context(text));
            }
        }
    }
    result
}

/// Tests all servers, or those of one subscription, and returns the id of the fastest.
pub async fn find_fastest(sub: Option<String>) -> Result<String> {
    let mut servers = storage::load_servers()?;
    servers.retain(|s| s.config_type != ConfigType::Group);
    if let Some(query) = sub {
        let sub = storage::find_subscription(&query)?;
        servers.retain(|s| s.subscription_id.as_ref() == Some(&sub.id));
    }
    if servers.is_empty() {
        bail!("There are no servers to test");
    }
    let config = storage::load_config()?;
    if let Err(e) = install_cores_for(&servers, &config).await {
        eprintln!("Warning: {:#}", e);
    }

    let connection = || SessionInfo::load().map(|s| (s.server_id, s.started_at));
    let before = connection();
    say!("Testing {} servers...", servers.len());
    let results = process::stoppable(speed_test::real_delays(&servers, &config, true)).await?;
    let fastest = speed_test::by_delay(&results).first().copied();
    let reason = results.iter().find_map(|(_, r)| r.as_ref().err().cloned());
    storage::save_latencies(&speed_test::by_id(&servers, results), true)?;
    let Some((delay, index)) = fastest else {
        if monitor::is_offline() {
            let message = "This computer has no internet. Nothing was changed";
            return Err(Fail::new("offline", fail::OFFLINE, message, "").into());
        }
        let reason = reason.map(|e| format!(" ({})", e)).unwrap_or_default();
        let message = format!("No server answered{}. Nothing was changed", reason);
        return Err(Fail::new("no_answer", fail::NO_TRAFFIC, message, "").into());
    };
    if connection() != before {
        bail!("Another program changed the connection during the test, so it was left alone");
    }
    let name = printable(&servers[index].label());
    say!("The fastest is '{}' ({} ms)", name, delay);
    Ok(servers[index].id.clone())
}

fn active_server(config: &AppConfig) -> Result<ProfileItem> {
    let Some(id) = &config.general.active_server_id else {
        return Err(Fail::new(
            "no_server",
            fail::NOT_FOUND,
            "No server specified and no active server set",
            "v2rayr connect --fastest",
        )
        .into());
    };
    let servers = storage::load_servers()?;
    if let Some(server) = servers.iter().find(|s| s.id == *id) {
        return Ok(server.clone());
    }
    let (server, message) = subscription::replacement(id, config, &servers)
        .context("The active server no longer exists. Select one with: v2rayr server select")?;
    say!("{}", message);
    // Autostart has no terminal
    if !std::io::stdout().is_terminal() {
        monitor::notify("Server replaced", &message);
    }
    Ok(server.clone())
}

pub fn on_off(value: bool) -> &'static str {
    if value {
        "on"
    } else {
        "off"
    }
}
