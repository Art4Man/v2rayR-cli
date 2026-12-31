use crate::core::session::{self, Replaced, SessionInfo};
use crate::core::singbox_config_gen::{self, Servers};
use crate::core::{plan, xray_config_gen};
use crate::models::app_config::{AppConfig, InboundConfig, RoutingMode};
use crate::models::profile::{CoreType, ProfileItem};
use crate::services::monitor::Problem;
use crate::services::tun::{Ipv6, Protection};
use crate::services::{app_logger, fallback, kill_switch, monitor, storage, system_proxy, tun};
use crate::utils::{paths, process};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Loading large geo files can take a while on slow machines.
const START_TIMEOUT: Duration = Duration::from_secs(15);
/// Only for the experiment on Windows: how often a connection reached itself.
pub static OWN_ANSWERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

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
    /// `instead_of` is the 1st server when `profile` only goes on standing in for it.
    fn new(
        profile: &ProfileItem,
        config: &AppConfig,
        instead_of: Option<Replaced>,
    ) -> Result<Self> {
        let mut config = config.clone();
        // Traffic is always counted, unless another program has the port
        let stats_port = config.core.stats_api_port;
        config.core.enable_stats_api = own_ports().contains(&stats_port)
            || TcpListener::bind(("127.0.0.1", stats_port)).is_ok();

        let plan = plan::build(profile, &config)?;
        let core = plan.core;
        let binary = find_binary(core, &config)?;

        let raw = profile.raw_config(core).filter(|r| is_full_config(r));
        if raw.is_none() {
            let for_tun = config.general.tun_mode;
            let old = running_session().map(|s| s.config.inbound);
            find_ports(&plan, &mut config, for_tun, &old.unwrap_or_default())?;
        }
        let config = config;
        let core_config = match raw {
            Some(raw) => raw.clone(),
            None => build_config(&plan, &config)?,
        };
        if config.general.tun_mode && config.general.kill_switch {
            kill_switch::check()?;
        }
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
            instead_of,
            has_fallback: true,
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
                && self.tun.as_ref().is_none_or(|t| {
                    tun::runs_with(&t.config)
                        && old.has_kill_switch() == new.has_kill_switch()
                        && !tun_ends_with_monitor()
                })
        })
    }
}

/// On Windows whatever the monitor started ends together with it. That can be TUN, when it had
/// to be started again. A switch replaces the monitor.
fn tun_ends_with_monitor() -> bool {
    let started = |file: PathBuf| std::fs::metadata(file).and_then(|f| f.modified()).ok();
    cfg!(windows) && started(paths::tun_pid_file()) > started(paths::monitor_pid_file())
}

/// Whether `connect` would leave TUN running. It needs no password then.
pub fn keeps_tun(profile: &ProfileItem, config: &AppConfig) -> bool {
    config.general.persist_tunnel
        && Draft::new(profile, config, None).is_ok_and(|draft| draft.in_place_of().is_some())
}

/// Starts the core for `profile`, then applies TUN and the system proxy as configured.
/// The previous connection is only dropped once the new configuration is known to be buildable.
/// With `persist_tunnel` only the core is replaced, as long as nothing but the server changed.
/// `instead_of` is the 1st server when `profile` only goes on standing in for it.
pub fn connect(
    profile: &ProfileItem,
    config: &AppConfig,
    instead_of: Option<Replaced>,
) -> Result<Session> {
    let mut draft = Draft::new(profile, config, instead_of)?;
    if draft.tun.is_some() && draft.in_place_of().is_none() {
        tun::ensure_authorized()?;
    }

    let _lock = session::lock()?;
    // A connection that works must not be stopped for one that cannot start
    let own = own_ports();
    let chosen = [
        draft.info.socks_port,
        draft.info.http_port,
        draft.info.lan_port,
    ];
    for port in chosen.into_iter().flatten().filter(|p| !own.contains(p)) {
        ensure_port_is_free(port)?;
    }

    let in_place_of = draft.in_place_of();
    let pid = match &in_place_of {
        Some(old) => switch_in_place(old, &draft)?,
        None => start(&mut draft)?,
    };

    let mut warnings = std::mem::take(&mut draft.warnings);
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
fn start(draft: &mut Draft) -> Result<u32> {
    // Nothing may get out between the two connections either
    let stay_closed = draft.info.has_kill_switch() && is_protected();
    let _closed = match stay_closed && draft.tun.is_some() {
        true => kill_switch::hold()?,
        false => None,
    };
    let result = stop_everything(stay_closed).and_then(|_| {
        // Now that the old tunnel is gone, its rules no longer hide what the computer has
        if draft.tun.is_some() && tun::ipv6() == Ipv6::Off && monitor::has_ipv6() {
            draft.warnings.push(
                "IPv6 is blocked while TUN mode is on, also for computers that connect to this \
                 one, because Linux gives the tunnel no IPv6. To change that: \
                 sudo sysctl net.ipv6.conf.default.disable_ipv6=0, then connect again"
                    .to_string(),
            );
        }
        write_config(&draft.info.config_path, &draft.core_config)?;
        if stay_closed {
            // Whoever goes on after an interruption needs what belongs to the new config
            draft.info.save()?;
        }
        start_tun_and_core(draft, stay_closed)
    });
    result.map_err(|error| match stay_closed {
        true => keep_trying(&draft.info, error),
        false => {
            // The user asked for everything to be tunneled; anything less would leak traffic
            let _ = stop_everything(false);
            error
        }
    })
}

fn start_tun_and_core(draft: &Draft, stay_closed: bool) -> Result<u32> {
    let failed = "TUN mode failed to start";
    let protection = match (draft.info.has_kill_switch(), stay_closed) {
        (false, _) => Protection::None,
        (true, false) => Protection::Guard,
        (true, true) => Protection::Stay,
    };
    let start_tun = |t: &TunDraft| {
        tun::set_servers(&draft.servers)?;
        tun::start(&t.singbox, &t.config, protection)
    };
    let tun = draft.tun.as_ref().map(start_tun);
    let tun = tun.transpose().context(failed)?;
    if tun.is_none() {
        // What blocked the internet around the old TUN, if there was one
        kill_switch::lift()?;
    }
    let pid = start_core(&draft.info)?;
    draft.info.save()?;
    if let Some(tun) = tun {
        tun.finish().context(failed)?;
    }
    Ok(pid)
}

/// The connection before was protected by the kill switch, and this one does not work yet.
/// The monitor starts it again and again, until it works or somebody disconnects.
fn keep_trying(info: &SessionInfo, error: anyhow::Error) -> anyhow::Error {
    let go_on = || {
        make_first(info)?;
        info.save()?;
        monitor::start()
    };
    if let Err(e) = go_on() {
        app_logger::error("monitor", &format!("{:#}", e));
    }
    error.context(format!(
        "Not connected. {}, or you disconnect",
        info.blocked()
    ))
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
    Ok([plan.server_addresses(), other_servers()?].concat())
}

/// Hosts of the servers that may take over. They are tested while the connection is down, so TUN
/// must not look them up through it.
pub fn other_servers() -> Result<Vec<String>> {
    let general = storage::load_config()?.general;
    let servers = storage::load_servers()?;
    let mut hosts = fallback::hosts(&general, &servers, &storage::load_subscriptions()?);
    if general.auto_switch {
        let addresses = servers.iter().map(|s| s.address.to_lowercase());
        hosts.extend(addresses.filter(|a| !a.is_empty() && a.parse::<IpAddr>().is_err()));
    }
    Ok(hosts)
}

/// The cores on this computer. Another server may need the other one.
fn binaries(config: &AppConfig) -> Vec<PathBuf> {
    let cores = [CoreType::Xray, CoreType::Singbox].into_iter();
    cores.flat_map(|core| find_binary(core, config)).collect()
}

pub fn generate_tun(plan: &plan::Plan, config: &AppConfig, servers: Servers) -> Result<Value> {
    singbox_config_gen::generate_tun(plan, config, &binaries(config), servers, tun::ipv6())
}

/// Finds ports that lead to a certain server past all rules. One is for the tests, because a
/// rule may block the test page or open it directly. The others are for a tunnel: the core
/// cannot see which program sent what comes out of it, so the tunnel applies the rules for
/// programs. Each keeps the port it has in `old`, because a running TUN knows it.
pub fn find_ports(
    plan: &plan::Plan,
    config: &mut AppConfig,
    for_tun: bool,
    old: &InboundConfig,
) -> Result<()> {
    let inbound = &config.inbound;
    let first = inbound.socks_port;
    let taken = [
        first,
        inbound.http_port,
        inbound.lan_port,
        config.core.stats_api_port,
    ];
    let own = own_ports();
    let is_free = |port: &u16| {
        !taken.contains(port) && (own.contains(port) || ensure_port_is_free(*port).is_ok())
    };
    let known: Vec<u16> = old.past_rules().iter().map(|(_, port, _)| *port).collect();
    let mut others = (first..=u16::MAX)
        .chain((1024..first).rev())
        .filter(|port| !known.contains(port) && is_free(port));
    let mut find = |old: Option<u16>| {
        let port = old.filter(is_free).or_else(|| others.next());
        port.context("There is no free local port")
    };
    if config.routing.routing_mode != RoutingMode::Direct {
        config.inbound.check_port = Some(find(old.check_port)?);
    }
    if for_tun && plan.route.for_routing().any(|r| r.process.is_some()) {
        let ports = plan.exits().map(|exit| {
            let port = find(old.tunnel_ports.get(&exit.tag).copied())?;
            Ok((exit.tag, port))
        });
        config.inbound.tunnel_ports = ports.collect::<Result<_>>()?;
    }
    Ok(())
}

/// Ports that are taken now, but free again once the running core ends.
fn own_ports() -> Vec<u16> {
    let session = get_running_core().and_then(|_| SessionInfo::load());
    session.map_or(Vec::new(), |s| s.ports())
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
    for port in info.ports() {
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

/// Starts the guard of the kill switch again, for the monitor. It never ends by itself.
pub fn restart_tun(info: &SessionInfo) -> Result<()> {
    let _lock = session::lock()?;
    let singbox = find_binary(CoreType::Singbox, &info.config)?;
    tun::start_again(&singbox)
}

/// Moves the running connection to another server, for the monitor. `instead_of` is the 1st
/// server when `profile` only stands in for it. The next connection then begins with the 1st
/// one again.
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
    let old_order = storage::load_config()?.general;
    let old_servers = tun::servers();
    if new.tun {
        // While the old core still works. Its servers stay, because it may be needed again.
        tun::add_servers(servers)?;
    }
    write_config(&new.config_path, core_config)?;

    let start_new = || {
        // Before the old process is gone, or other windows take this for a crash
        new.save()?;
        process::stop(&paths::pid_file())?;
        // Before the new process appears, because other windows then look at this
        make_first(new)?;
        start_core(new)
    };
    let go_back = || {
        paths::write_atomic(&old.config_path, &old_config)?;
        if new.instead_of.is_none() {
            storage::modify_config(|c| {
                c.general.active_server_id = old_order.active_server_id.clone();
                c.general.fallback_servers = old_order.fallback_servers.clone();
                Ok(())
            })?;
        }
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

/// Makes the server of this connection the 1st one, unless it only stands in for that.
fn make_first(info: &SessionInfo) -> Result<()> {
    if info.instead_of.is_some() {
        return Ok(());
    }
    let servers = storage::load_servers()?;
    storage::modify_config(|c| {
        fallback::make_first(&mut c.general, &servers, &info.server_id);
        Ok(())
    })
}

/// The connection in use, also while the monitor starts its core again.
fn running_session() -> Option<SessionInfo> {
    SessionInfo::load().filter(|_| get_running_core().is_some() || monitor::is_running())
}

/// Whether the kill switch still keeps programs from going past a connection, also one that
/// crashed. A restart of the computer ends that, except for the system proxy.
fn is_protected() -> bool {
    SessionInfo::load().is_some_and(|s| s.has_kill_switch())
        && (is_active() || system_proxy::left_traces())
}

/// Whether the kill switch is on for the connection, or still blocks something after it.
pub fn has_kill_switch() -> bool {
    kill_switch::is_on() || SessionInfo::load().is_some_and(|s| s.has_kill_switch())
}

/// What the kill switch means for people right now, while the connection is down.
pub fn blocked() -> Option<&'static str> {
    let is_down = |s: &SessionInfo| get_running_core().is_none() || s.waits_for_tun();
    // On Windows the block around TUN ends with the guard
    let is_blocked = |s: &SessionInfo| !s.tun || tun::is_running() || kill_switch::is_on();
    match SessionInfo::load() {
        Some(session) => {
            (is_down(&session) && is_protected() && is_blocked(&session)).then(|| session.blocked())
        }
        // Lifting it needed a password that nobody could enter
        None => kill_switch::is_on().then_some("The kill switch still blocks the internet"),
    }
}

/// Whether there is something to disconnect.
pub fn is_active() -> bool {
    get_running_core().is_some()
        || monitor::is_running()
        || tun::is_running()
        || kill_switch::is_on()
}

/// Undoes everything `connect` did. Returns whether something was running, and a warning
/// if the system proxy stayed as it was.
pub fn disconnect() -> Result<(bool, Option<String>)> {
    let _lock = session::lock()?;
    let (stopped, proxy) = stop_everything(false)?;
    Problem::clear();
    let warning = proxy.err().map(|e| {
        format!(
            "The system proxy could not be cleared, browsers may need it turned off by hand: {:#}",
            e
        )
    });
    Ok((stopped, warning))
}

/// Returns whether something was running, and the result of clearing the system proxy. With
/// `stay_closed` that stays as it is, like the block around TUN.
fn stop_everything(stay_closed: bool) -> Result<(bool, Result<bool>)> {
    if tun::is_running() || kill_switch::is_on() {
        tun::ensure_authorized()?;
    }
    // On Windows a core that the monitor restarted ends together with the monitor
    let was_active = is_active();
    // First, or it would take the stopped core for a crash
    monitor::stop()?;
    let proxy = match stay_closed {
        true => Ok(false),
        false => system_proxy::disable_if_ours(),
    };
    let tun = tun::stop().and_then(|_| match stay_closed {
        true => Ok(()),
        false => kill_switch::lift(),
    });
    if process::stop(&paths::pid_file())? {
        app_logger::info("core_stop", "Core stopped");
    }
    if !stay_closed {
        SessionInfo::remove();
    }
    tun?;
    Ok((was_active, proxy))
}

/// Clears the system proxy and TUN if the core died without being disconnected.
/// Best effort: stopping TUN may need a password nobody can enter right now.
/// With the kill switch the connection is brought back instead.
pub fn cleanup_after_crash() {
    let nothing_to_do = || {
        // The monitor is about to restart the core
        monitor::is_running()
            || !is_protected()
                && (get_running_core().is_some()
                    || SessionInfo::load().is_none()
                        && !system_proxy::left_traces()
                        && !is_active())
    };
    if nothing_to_do() {
        return;
    }
    let _lock = session::lock();
    // Another program may have connected while this one waited
    if nothing_to_do() {
        return;
    }
    if !is_protected() {
        clean_up();
    } else if let Err(e) = monitor::start() {
        app_logger::error("monitor", &format!("{:#}", e));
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
    let tun = tun::stop().and_then(|_| kill_switch::lift());
    let results = [system_proxy::disable_if_ours().map(|_| ()), tun];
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
            let answer = TcpStream::connect_timeout(&address, Duration::from_millis(200));
            if let Ok(stream) = &answer {
                if stream.local_addr().ok() == stream.peer_addr().ok() {
                    OWN_ANSWERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
            answer.is_ok()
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
    // The guard of the kill switch is this program itself, see `main`
    let line = line.trim_start_matches("Error: ");
    // Xray chains causes with " > "; the last ones are what matters
    let parts: Vec<&str> = line.split(" > ").collect();
    Some(parts[parts.len().saturating_sub(2)..].join(": "))
}

pub fn failure_reason(log: &Path) -> String {
    fatal_error(log).unwrap_or_else(|| format!("See {}", log.display()))
}
