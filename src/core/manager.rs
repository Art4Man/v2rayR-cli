use crate::core::session::{self, SessionInfo};
use crate::core::singbox_config_gen::{self, Servers};
use crate::core::{plan, xray_config_gen};
use crate::models::app_config::{AppConfig, RoutingMode};
use crate::models::profile::{CoreType, ProfileItem};
use crate::services::monitor::Problem;
use crate::services::{app_logger, monitor, storage, system_proxy, tun};
use crate::utils::{paths, process};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Loading large geo files can take a while on slow machines.
const START_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub struct Session {
    pub core: CoreType,
    pub pid: u32,
    /// TUN and the system proxy kept running, only the server changed.
    pub in_place: bool,
    /// Problems that did not prevent the connection itself.
    pub warnings: Vec<String>,
}

/// Finds a core binary: custom path, then our bin directory, then `$PATH`.
pub fn find_binary(core: CoreType, config: &AppConfig) -> Result<PathBuf> {
    let (name, custom, hint) = match core {
        CoreType::Xray => ("xray", &config.core.xray_path, "core install"),
        CoreType::Singbox => (
            "sing-box",
            &config.core.singbox_path,
            "core install-singbox",
        ),
        CoreType::Mihomo => bail!("The mihomo core is not supported. Use xray or sing-box"),
    };
    if let Some(path) = custom.as_deref().filter(|p| !p.is_empty()) {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
        bail!(
            "Configured {} path does not exist: {}",
            core,
            path.display()
        );
    }

    let file = format!("{}{}", name, std::env::consts::EXE_SUFFIX);
    let search = std::env::var_os("PATH").unwrap_or_default();
    std::iter::once(paths::bin_dir())
        .chain(std::env::split_paths(&search))
        .map(|dir| dir.join(&file))
        .find(|p| p.is_file())
        .with_context(|| format!("{} not found. Install it with: v2rayr {}", core, hint))
}

/// A connection that is ready to be made. Making the draft itself changes nothing.
struct Draft {
    info: SessionInfo,
    core_config: Value,
    tun: Option<TunDraft>,
    /// Hosts that the core has to reach past TUN
    servers: Vec<String>,
    warnings: Vec<String>,
}

struct TunDraft {
    singbox: PathBuf,
    config: Value,
}

impl Draft {
    fn new(profile: &ProfileItem, config: &AppConfig) -> Result<Self> {
        let mut config = config.clone();
        // Traffic is always counted, unless another program has the port
        let stats_port = config.core.stats_api_port;
        let ours = get_running_core().and_then(|_| SessionInfo::load()?.stats_port);
        config.core.enable_stats_api =
            ours == Some(stats_port) || TcpListener::bind(("127.0.0.1", stats_port)).is_ok();

        let plan = plan::build(profile, &config)?;
        let core = plan.core;
        let binary = find_binary(core, &config)?;

        let raw = profile.raw_config(core).filter(|r| is_full_config(r));
        if config.general.tun_mode && raw.is_none() {
            let old = running_session().map(|s| s.config.inbound.tunnel_ports);
            add_tunnel_ports(&plan, &mut config, &old.unwrap_or_default())?;
        }
        let config = config;
        let core_config = match raw {
            Some(raw) => raw.clone(),
            None => build_config(&plan, &config)?,
        };
        let tun = match config.general.tun_mode {
            true => Some(TunDraft {
                singbox: find_binary(CoreType::Singbox, &config)
                    .context("TUN mode is provided by sing-box")?,
                config: generate_tun(&plan, &config, Servers::InFiles)?,
            }),
            false => None,
        };

        let mut ports = Vec::new();
        if raw.is_none() {
            ports.extend([config.inbound.socks_port, config.inbound.http_port]);
            ports.extend(config.inbound.lan_login_port());
        }
        let info = SessionInfo {
            server: profile.label(),
            server_id: profile.id.clone(),
            settings: session::settings(
                &storage::load_config()?,
                &storage::load_routing_rulesets()?,
            ),
            core,
            binary,
            config_path: config_path(core),
            socks_port: ports.first().copied(),
            http_port: ports.get(1).copied(),
            lan_port: ports.get(2).copied(),
            open_to_lan: raw.is_none() && config.inbound.is_open_to_lan(),
            stats_port: (raw.is_none() && config.core.enable_stats_api).then_some(stats_port),
            tun: config.general.tun_mode,
            can_check: !ports.is_empty() && config.routing.routing_mode != RoutingMode::Direct,
            started_at: chrono::Utc::now().timestamp(),
            config,
        };
        Ok(Self {
            info,
            core_config,
            tun,
            servers: past_tun(&plan)?,
            warnings: plan.warnings,
        })
    }

    /// The running connection, if replacing its core is enough to get this one. Everything
    /// that TUN and other programs rely on is the same then.
    fn in_place_of(&self) -> Option<SessionInfo> {
        let new = &self.info;
        let ports = |s: &SessionInfo| s.socks_port.zip(s.http_port);
        running_session().filter(|old| {
            new.config.general.persist_tunnel
                // Connecting again is what people try when something hangs
                && old.server_id != new.server_id
                && ports(old).is_some_and(|old| ports(new) == Some(old))
                && old.tun == new.tun
                && self.tun.as_ref().is_none_or(|t| tun::runs_with(&t.config))
        })
    }
}

/// Whether `connect` would leave TUN running. It needs no password then.
pub fn keeps_tun(profile: &ProfileItem, config: &AppConfig) -> bool {
    config.general.persist_tunnel
        && Draft::new(profile, config).is_ok_and(|draft| draft.in_place_of().is_some())
}

/// Starts the core for `profile`, then applies TUN and the system proxy as configured.
/// The previous connection is only dropped once the new configuration is known to be buildable.
/// With `persist_tunnel` only the core is replaced, as long as nothing but the server changed.
pub fn connect(profile: &ProfileItem, config: &AppConfig) -> Result<Session> {
    let mut draft = Draft::new(profile, config)?;
    if draft.tun.is_some() && draft.in_place_of().is_none() {
        tun::ensure_authorized()?;
    }

    let _lock = session::lock()?;
    // A connection that works must not be stopped for one that cannot start
    let old = get_running_core().and_then(|_| SessionInfo::load());
    let old_ports = old.map(|s| s.ports());
    for port in draft.info.ports().into_iter().flatten() {
        if !old_ports.is_some_and(|old| old.contains(&Some(port))) {
            ensure_port_is_free(port)?;
        }
    }

    let mut warnings = std::mem::take(&mut draft.warnings);
    let in_place_of = draft.in_place_of();
    let pid = match &in_place_of {
        Some(old) => switch_in_place(old, &draft)?,
        None => start(&draft)?,
    };

    let info = &draft.info;
    let in_place = in_place_of.is_some();
    if info.open_to_lan {
        warnings.push(
            "Everyone in your network can use this proxy, because LAN sharing has no password. \
             Set one in the Settings tab or with: v2rayr config set inbound.lan_password <password>"
                .to_string(),
        );
    }
    let inbound = &info.config.inbound;
    let proxy = match info.config.general.system_proxy_enabled {
        true if in_place && system_proxy::is_active() => Ok(()),
        true => system_proxy::enable(inbound.socks_port, inbound.http_port)
            .context("System proxy was not set"),
        // At boot nobody may be allowed to change what the last connection left behind
        false => system_proxy::disable_if_ours()
            .map(|_| ())
            .context("The old system proxy was not cleared"),
    };
    if let Err(e) = proxy {
        warnings.push(format!("{:#}", e));
    }
    Problem::clear();
    if let Err(e) = monitor::start() {
        warnings.push(format!(
            "You will not be told if the connection drops: {:#}",
            e
        ));
    }
    Ok(Session {
        core: info.core,
        pid,
        in_place,
        warnings,
    })
}

/// Ends the old connection and makes a new one.
fn start(draft: &Draft) -> Result<u32> {
    let _ = stop_everything()?;
    write_config(&draft.info.config_path, &draft.core_config)?;
    let result = start_tun_and_core(draft);
    if result.is_err() {
        // The user asked for everything to be tunneled; anything less would leak traffic
        let _ = stop_everything();
    }
    result
}

fn start_tun_and_core(draft: &Draft) -> Result<u32> {
    let failed = "TUN mode failed to start";
    let start_tun = |t: &TunDraft| {
        tun::set_servers(&draft.servers)?;
        tun::start(&t.singbox, &t.config)
    };
    let tun = draft.tun.as_ref().map(start_tun);
    let tun = tun.transpose().context(failed)?;
    let pid = start_core(&draft.info)?;
    draft.info.save()?;
    if let Some(tun) = tun {
        tun.finish().context(failed)?;
    }
    Ok(pid)
}

/// Goes on with another server while TUN and the system proxy stay as they are.
fn switch_in_place(old: &SessionInfo, draft: &Draft) -> Result<u32> {
    // It watches the old server, and would take the stopped core for a crash
    monitor::stop()?;
    let result = replace_core(old, &draft.info, &draft.core_config, &draft.servers);
    if result.is_err() {
        if let Err(e) = monitor::start() {
            app_logger::error("monitor", &format!("{:#}", e));
        }
    }
    result
}

/// Hosts that the core has to reach past TUN.
fn past_tun(plan: &plan::Plan) -> Result<Vec<String>> {
    let mut hosts = plan.server_addresses();
    if storage::load_config()?.general.auto_switch {
        hosts.extend(server_names()?);
    }
    Ok(hosts)
}

/// Names of all servers. Auto-switch tests them while the connection is down, so TUN must not
/// look them up through it.
pub fn server_names() -> Result<Vec<String>> {
    let servers = storage::load_servers()?.into_iter();
    let addresses = servers.map(|s| s.address.to_lowercase());
    let is_name = |address: &String| !address.is_empty() && address.parse::<IpAddr>().is_err();
    Ok(addresses.filter(is_name).collect())
}

/// The programs of both cores, because the next server may need the other one.
fn core_binaries(config: &AppConfig) -> Vec<PathBuf> {
    [CoreType::Xray, CoreType::Singbox]
        .into_iter()
        .filter_map(|core| find_binary(core, config).ok())
        .collect()
}

pub fn generate_tun(plan: &plan::Plan, config: &AppConfig, servers: Servers) -> Result<Value> {
    singbox_config_gen::generate_tun(plan, config, &core_binaries(config), servers)
}

/// The core cannot see which program sent what comes out of the tunnel, so the tunnel applies
/// the rules for programs. These ports take what they send to a server, past all other rules.
/// A server keeps its port of `old`, because a running TUN knows it.
pub fn add_tunnel_ports(
    plan: &plan::Plan,
    config: &mut AppConfig,
    old: &BTreeMap<String, u16>,
) -> Result<()> {
    if plan.route.for_routing().any(|r| r.process.is_some()) {
        let inbound = &config.inbound;
        let taken = [
            inbound.http_port,
            inbound.lan_port,
            config.core.stats_api_port,
        ];
        let mut free = (inbound.socks_port..=u16::MAX).skip(1).filter(|p| {
            let known = taken.contains(p) || old.values().any(|old| old == p);
            !known && ensure_port_is_free(*p).is_ok()
        });
        let ports = plan.exits().map(|exit| {
            let old = old.get(&exit.tag).filter(|p| !taken.contains(p));
            let port = old.copied().or_else(|| free.next());
            Ok((exit.tag, port.context("No free port for the tunnel")?))
        });
        config.inbound.tunnel_ports = ports.collect::<Result<_>>()?;
    }
    Ok(())
}

fn ensure_port_is_free(port: u16) -> Result<()> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    // Binding alone can succeed next to a program that listens on all addresses
    if TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok()
        || TcpListener::bind(address).is_err()
    {
        bail!("Port {} is already used by another program", port);
    }
    Ok(())
}

fn config_path(core: CoreType) -> PathBuf {
    paths::config_dir().join(match core {
        CoreType::Singbox => "singbox_config.json",
        _ => "generated_config.json",
    })
}

/// Starts the core with the config file that `connect` wrote.
fn start_core(info: &SessionInfo) -> Result<u32> {
    // Windows frees the ports of a core a moment after it ended
    let started = Instant::now();
    let tunnel_ports = info.config.inbound.tunnel_ports.values().copied();
    for port in info.ports().into_iter().flatten().chain(tunnel_ports) {
        while let Err(e) = ensure_port_is_free(port) {
            if started.elapsed() > Duration::from_secs(5) {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let (core, log) = (info.core, paths::xray_log_file());
    std::fs::create_dir_all(paths::log_dir())?;
    std::fs::File::create(paths::access_log_file()).context("Failed to reset access log")?;
    let child = spawn(core, &info.binary, &info.config_path, &log)?;
    let pid = child.id();
    process::write_pid_file(&paths::pid_file(), core_prefix(core), pid, &info.binary)?;
    if let Err(e) = wait_until_ready(child, info.socks_port, &log) {
        let _ = std::fs::remove_file(paths::pid_file());
        return Err(e.context(format!("{} failed to start", core)));
    }
    app_logger::info("core_start", &format!("{} started (PID {})", core, pid));
    Ok(pid)
}

/// Brings a crashed core back; TUN and the system proxy still point at its ports.
pub fn restart_core(info: &SessionInfo) -> Result<()> {
    let _lock = session::lock()?;
    start_core(info).map(|_| ())
}

/// Moves the running connection to another server, for the monitor.
pub fn switch_server(info: &SessionInfo, profile: &ProfileItem) -> Result<SessionInfo> {
    let plan = plan::build(profile, &info.config)?;
    let new = SessionInfo {
        server: profile.label(),
        server_id: profile.id.clone(),
        core: plan.core,
        binary: find_binary(plan.core, &info.config)?,
        config_path: config_path(plan.core),
        ..info.clone()
    };
    let core_config = build_config(&plan, &info.config)?;
    for warning in &plan.warnings {
        app_logger::warn("route", warning);
    }
    let _lock = session::lock()?;
    replace_core(info, &new, &core_config, &past_tun(&plan)?)?;
    Ok(new)
}

/// Runs the core with another server on the same ports, so that TUN, the system proxy and other
/// programs keep working. The old server is used again if that fails.
fn replace_core(
    old: &SessionInfo,
    new: &SessionInfo,
    core_config: &Value,
    servers: &[String],
) -> Result<u32> {
    let old_config = std::fs::read(&old.config_path)?;
    let old_active = storage::load_config()?.general.active_server_id;
    let old_servers = tun::servers();
    let set_active = |id: Option<&String>| {
        storage::modify_config(|c| {
            c.general.active_server_id = id.cloned();
            Ok(())
        })
    };
    if new.tun {
        // While the old core still works. Its servers stay, because it may be needed again.
        tun::add_servers(servers)?;
    }
    write_config(&new.config_path, core_config)?;

    let start_new = || {
        process::stop(&paths::pid_file())?;
        // Before the new process appears, because other windows then look at these
        set_active(Some(&new.server_id))?;
        new.save()?;
        start_core(new)
    };
    let go_back = || {
        paths::write_atomic(&old.config_path, &old_config)?;
        set_active(old_active.as_ref())?;
        old.save()?;
        // It still runs if it could not be stopped
        if get_running_core().is_none() {
            start_core(old)?;
        }
        Ok::<_, anyhow::Error>(())
    };
    let result = start_new().map_err(|error| match go_back() {
        Ok(()) => error.context(format!("Still connected to '{}'", old.server)),
        Err(e) => error.context(format!("'{}' did not start again: {:#}", old.server, e)),
    });
    if new.tun {
        let in_use = match result {
            Ok(_) => servers,
            Err(_) => &old_servers,
        };
        if let Err(e) = tun::set_servers(in_use) {
            app_logger::warn("tun", &format!("{:#}", e));
        }
    }
    result
}

/// The connection in use, also while the monitor starts its core again.
fn running_session() -> Option<SessionInfo> {
    SessionInfo::load().filter(|_| get_running_core().is_some() || monitor::is_running())
}

/// Undoes everything `connect` did. Returns whether something was running, and a warning
/// if the system proxy stayed as it was.
pub fn disconnect() -> Result<(bool, Option<String>)> {
    let _lock = session::lock()?;
    let (stopped, proxy) = stop_everything()?;
    Problem::clear();
    let warning = proxy.err().map(|e| {
        format!(
            "The system proxy could not be cleared, browsers may need it turned off by hand: {:#}",
            e
        )
    });
    Ok((stopped, warning))
}

/// Returns whether a core was running, and the result of clearing the system proxy.
fn stop_everything() -> Result<(bool, Result<bool>)> {
    if tun::is_running() {
        tun::ensure_authorized()?;
    }
    // On Windows a core that the monitor restarted ends together with the monitor
    let was_running = get_running_core().is_some();
    // First, or it would take the stopped core for a crash
    monitor::stop()?;
    let proxy = system_proxy::disable_if_ours();
    let tun = tun::stop();
    let stopped = process::stop(&paths::pid_file())? || was_running;
    SessionInfo::remove();
    if stopped {
        app_logger::info("core_stop", "Core stopped");
    }
    tun?;
    Ok((stopped, proxy))
}

/// Clears the system proxy and TUN if the core died without being disconnected.
/// Best effort: stopping TUN may need a password nobody can enter right now.
pub fn cleanup_after_crash() {
    // The monitor is about to restart the core
    if monitor::is_running() {
        return;
    }
    let nothing_left = || {
        let traces =
            SessionInfo::load().is_some() || system_proxy::left_traces() || tun::is_running();
        !traces || get_running_core().is_some()
    };
    if nothing_left() {
        return;
    }
    let _lock = session::lock();
    // Another program may have connected while this one waited
    if !nothing_left() {
        clean_up();
    }
}

/// For the monitor, once restarting the core has failed.
pub fn give_up() {
    let _lock = session::lock();
    clean_up();
}

fn clean_up() {
    let results = [system_proxy::disable_if_ours(), tun::stop()];
    for error in results.into_iter().filter_map(Result::err) {
        app_logger::error("cleanup", &format!("{:#}", error));
    }
    let _ = std::fs::remove_file(paths::health_file());
    SessionInfo::remove();
}

pub fn get_running_core() -> Option<(CoreType, u32)> {
    let running = process::running(&paths::pid_file())?;
    let core = match running.label.as_str() {
        "singbox" => CoreType::Singbox,
        _ => CoreType::Xray,
    };
    Some((core, running.pid))
}

/// Local SOCKS port while connected. With a raw core config the configured one is a guess.
pub fn socks_port() -> Option<u16> {
    get_running_core()?;
    let port = SessionInfo::load().and_then(|s| s.socks_port);
    port.or_else(|| Some(storage::load_config().ok()?.inbound.socks_port))
}

fn core_prefix(core: CoreType) -> &'static str {
    match core {
        CoreType::Singbox => "singbox",
        _ => "xray",
    }
}

pub fn is_full_config(raw: &Value) -> bool {
    raw.get("outbounds").is_some()
}

pub fn build_config(plan: &plan::Plan, config: &AppConfig) -> Result<Value> {
    match plan.core {
        CoreType::Singbox => singbox_config_gen::generate(plan, config),
        _ => xray_config_gen::generate(plan, config),
    }
}

pub fn write_config(path: &Path, config: &Value) -> Result<()> {
    paths::write_atomic(path, serde_json::to_string_pretty(config)?.as_bytes())
}

/// Spawns a core detached from the terminal, with its output going to `log`.
pub fn spawn(core: CoreType, binary: &Path, config: &Path, log: &Path) -> Result<Child> {
    let log = std::fs::File::create(log)
        .with_context(|| format!("Failed to create {}", log.display()))?;
    let mut command = Command::new(binary);
    match core {
        CoreType::Singbox => command.args(["--disable-color", "run", "-c"]),
        _ => command.args(["run", "-c"]),
    };
    command
        .arg(config)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    if paths::bin_dir().join("geosite.dat").exists() {
        command.env("XRAY_LOCATION_ASSET", paths::bin_dir());
    }
    process::detach(&mut command);
    command
        .spawn()
        .with_context(|| format!("Failed to run {}", binary.display()))
}

/// Waits until the core accepts connections on `port`. A thread keeps reaping the child
/// afterwards, otherwise a dead core would linger as a zombie and still look alive.
fn wait_until_ready(mut child: Child, port: Option<u16>, log: &Path) -> Result<()> {
    let result = wait_for_port(&mut child, port, log);
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return result;
    }
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn wait_for_port(child: &mut Child, port: Option<u16>, log: &Path) -> Result<()> {
    let started = Instant::now();
    while !is_ready(child, port, log, started)? {
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Fails when the core ended or takes too long.
pub fn is_ready(
    child: &mut Child,
    port: Option<u16>,
    log: &Path,
    started: Instant,
) -> Result<bool> {
    if child.try_wait()?.is_some() {
        bail!("{}", failure_reason(log));
    }
    let ready = match port {
        Some(port) => {
            let address = SocketAddr::from(([127, 0, 0, 1], port));
            TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok()
        }
        None => started.elapsed() > Duration::from_secs(1),
    };
    if !ready && started.elapsed() > START_TIMEOUT {
        bail!(
            "No response after {}s. {}",
            START_TIMEOUT.as_secs(),
            failure_reason(log)
        );
    }
    Ok(ready)
}

/// The error a core stopped with, if its log has one.
pub fn fatal_error(log: &Path) -> Option<String> {
    let bytes = std::fs::read(log).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let line = text.lines().rev().find(|l| {
        let words = ["Failed to", "FATAL", "panic:"];
        !l.contains("[Info]") && words.iter().any(|w| l.contains(w))
    })?;
    // Xray chains causes with " > "; the last ones are what matters
    let parts: Vec<&str> = line.split(" > ").collect();
    Some(parts[parts.len().saturating_sub(2)..].join(": "))
}

pub fn failure_reason(log: &Path) -> String {
    fatal_error(log).unwrap_or_else(|| format!("See {}", log.display()))
}
