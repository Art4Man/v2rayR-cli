use crate::core::session::{self, Replaced, SessionInfo};
use crate::core::{plan, singbox_config_gen, xray_config_gen};
use crate::models::app_config::{AppConfig, GeneralConfig, RoutingMode};
use crate::models::profile::{CoreType, ProfileItem};
use crate::services::monitor::Problem;
use crate::services::tun::Ipv6;
use crate::services::{app_logger, fallback, monitor, storage, system_proxy, tun};
use crate::utils::{paths, process};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Loading large geo files can take a while on slow machines.
const START_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub struct Session {
    pub core: CoreType,
    pub pid: u32,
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

/// The cores on this computer.
pub fn binaries(config: &AppConfig) -> Vec<PathBuf> {
    let cores = [CoreType::Xray, CoreType::Singbox].into_iter();
    cores.flat_map(|core| find_binary(core, config)).collect()
}

/// Starts the core for `profile`, then applies TUN and the system proxy as configured.
/// The previous connection is only dropped once the new configuration is known to be buildable.
/// `instead_of` is the 1st server when `profile` only goes on standing in for it.
pub fn connect(
    profile: &ProfileItem,
    config: &AppConfig,
    instead_of: Option<Replaced>,
) -> Result<Session> {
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
    if raw.is_none() {
        let for_tun = config.general.tun_mode;
        find_ports(&plan, &mut config, for_tun)?;
    }
    let config = &config;
    let core_config = match raw {
        Some(raw) => raw.clone(),
        None => build_config(&plan, config)?,
    };
    let mut tun_names = Vec::new();
    let tun = if config.general.tun_mode {
        let singbox =
            find_binary(CoreType::Singbox, config).context("TUN mode is provided by sing-box")?;
        tun::ensure_authorized()?;
        let mut plan = plan.clone();
        // TUN keeps running when the server is replaced, so it has to know every name that must
        // not be looked up through the proxy
        let servers = storage::load_servers()?;
        let subs = storage::load_subscriptions()?;
        let chosen = fallback::hosts(&config.general, &servers, &subs);
        let may_take_over = |s: &ProfileItem| {
            chosen.contains(&s.address)
                || (config.general.auto_switch && fallback::is_name(&s.address))
        };
        let servers = servers.into_iter().filter(may_take_over);
        plan.nodes.extend(servers.map(|profile| plan::Node {
            profile,
            via: None,
            exit: None,
        }));
        tun_names = plan.server_addresses();
        tun_names.retain(|address| fallback::is_name(address));
        let ipv6 = tun::ipv6();
        // Another server may need the other core
        let cores = binaries(config);
        let tun_config = singbox_config_gen::generate_tun(&plan, config, &cores, ipv6)?;
        Some((singbox, tun_config, ipv6))
    } else {
        None
    };

    let mut ports = Vec::new();
    if raw.is_none() {
        ports.extend([config.inbound.socks_port, config.inbound.http_port]);
        ports.extend(config.inbound.lan_login_port());
    }

    let _lock = session::lock()?;
    // A connection that works must not be stopped for one that cannot start
    let old = get_running_core().and_then(|_| SessionInfo::load());
    let old_ports = old.map(|s| [s.socks_port, s.http_port, s.lan_port]);
    for port in &ports {
        if !old_ports.is_some_and(|old| old.contains(&Some(*port))) {
            ensure_port_is_free(*port)?;
        }
    }

    let mut warnings = plan.warnings.clone();
    // At boot nobody may be allowed to change what the last connection left behind
    if let Err(e) = stop_everything()?.1 {
        warnings.push(format!("The old system proxy was not cleared: {:#}", e));
    }

    let config_path = config_path(core);
    write_config(&config_path, &core_config)?;

    let info = SessionInfo {
        server: profile.label(),
        server_id: profile.id.clone(),
        config: config.clone(),
        settings: session::settings(&storage::load_config()?, &storage::load_routing_rulesets()?),
        core,
        binary,
        config_path,
        socks_port: ports.first().copied(),
        http_port: ports.get(1).copied(),
        lan_port: ports.get(2).copied(),
        open_to_lan: raw.is_none() && config.inbound.is_open_to_lan(),
        stats_port: (raw.is_none() && config.core.enable_stats_api).then_some(stats_port),
        tun: config.general.tun_mode,
        can_check: !ports.is_empty() && config.routing.routing_mode != RoutingMode::Direct,
        started_at: chrono::Utc::now().timestamp(),
        instead_of,
        tun_names: Some(tun_names),
    };
    let pid = start_core(&info)?;
    info.save()?;

    if info.open_to_lan {
        warnings.push(
            "Everyone in your network can use this proxy, because LAN sharing has no password. \
             Set one in the Settings tab or with: v2rayr config set inbound.lan_password <password>"
                .to_string(),
        );
    }
    if let Some((singbox, tun_config, ipv6)) = tun {
        // Now that the old tunnel is gone, its rules no longer hide what the computer has
        if ipv6 == Ipv6::Off && monitor::has_ipv6() {
            warnings.push(
                "IPv6 is blocked while TUN mode is on, also for computers that connect to this \
                 one, because Linux gives the tunnel no IPv6. To change that: \
                 sudo sysctl net.ipv6.conf.default.disable_ipv6=0, then connect again"
                    .to_string(),
            );
        }
        if let Err(e) = tun::start(&singbox, &tun_config) {
            // The user asked for everything to be tunneled; anything less would leak traffic
            let _ = stop_everything();
            return Err(e.context("TUN mode failed to start"));
        }
    }
    if config.general.system_proxy_enabled {
        if let Err(e) = system_proxy::enable(config.inbound.socks_port, config.inbound.http_port) {
            warnings.push(format!("System proxy was not set: {:#}", e));
        }
    }
    Problem::clear();
    if let Err(e) = monitor::start() {
        warnings.push(format!(
            "You will not be told if the connection drops: {:#}",
            e
        ));
    }
    Ok(Session {
        core,
        pid,
        warnings,
    })
}

/// Finds ports that lead to a certain server past all rules. One is for the tests, because a
/// rule may block the test page or open it directly. The others are for a tunnel: the core
/// cannot see which program sent what comes out of it, so the tunnel applies the rules for
/// programs.
pub fn find_ports(plan: &plan::Plan, config: &mut AppConfig, for_tun: bool) -> Result<()> {
    let inbound = &config.inbound;
    let taken = [
        inbound.http_port,
        inbound.lan_port,
        config.core.stats_api_port,
    ];
    let mut free = (inbound.socks_port..=u16::MAX)
        .skip(1)
        .chain((1024..inbound.socks_port).rev())
        .filter(|p| !taken.contains(p) && ensure_port_is_free(*p).is_ok());
    let mut next = || free.next().context("There is no free local port");
    if config.routing.routing_mode != RoutingMode::Direct {
        config.inbound.check_port = Some(next()?);
    }
    if for_tun && plan.route.for_routing().any(|r| r.process.is_some()) {
        let ports = plan.exits().map(|exit| Ok((exit.tag, next()?)));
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
    let past_rules = info.config.inbound.past_rules().into_iter();
    for port in [info.socks_port, info.http_port, info.lan_port]
        .into_iter()
        .flatten()
        .chain(past_rules.map(|(_, port, _)| port))
    {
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

/// Moves the running connection to another server on the same ports, so TUN, the system
/// proxy and other programs keep working. The old server is used again if that fails.
/// `instead_of` is the 1st server when `profile` only stands in for it. The next connection
/// then begins with the 1st one again.
pub fn switch_server(
    info: &SessionInfo,
    profile: &ProfileItem,
    instead_of: Option<Replaced>,
) -> Result<SessionInfo> {
    let plan = plan::build(profile, &info.config)?;
    let new = SessionInfo {
        server: profile.label(),
        server_id: profile.id.clone(),
        core: plan.core,
        binary: find_binary(plan.core, &info.config)?,
        config_path: config_path(plan.core),
        instead_of,
        ..info.clone()
    };
    let core_config = build_config(&plan, &info.config)?;
    for warning in &plan.warnings {
        app_logger::warn("route", warning);
    }
    let old = storage::load_config()?.general;
    let servers = storage::load_servers()?;
    let change_first = |change: &dyn Fn(&mut GeneralConfig)| match new.instead_of {
        Some(_) => Ok(()),
        None => storage::modify_config(|c| {
            change(&mut c.general);
            Ok(())
        }),
    };

    let _lock = session::lock()?;
    let old_config = std::fs::read(&info.config_path)?;
    // Before the old process is gone, or the TUI takes this for a crash
    new.save()?;
    if let Err(e) = process::stop(&paths::pid_file()) {
        info.save()?;
        return Err(e);
    }
    let started = write_config(&new.config_path, &core_config)
        // Before the new process appears, because the TUI then looks at this
        .and_then(|_| change_first(&|g| fallback::make_first(g, &servers, &new.server_id)))
        .and_then(|_| start_core(&new));
    if let Err(e) = started {
        process::stop(&paths::pid_file())?;
        paths::write_atomic(&info.config_path, &old_config)?;
        info.save()?;
        change_first(&|g| {
            g.active_server_id = old.active_server_id.clone();
            g.fallback_servers = old.fallback_servers.clone();
        })?;
        start_core(info)?;
        return Err(e);
    }
    Ok(new)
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
    // It may run again after another server could not take over
    if let Err(e) = process::stop(&paths::pid_file()) {
        app_logger::error("cleanup", &format!("{:#}", e));
    }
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
