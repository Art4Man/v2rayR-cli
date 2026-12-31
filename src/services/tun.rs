//! System-wide TUN, provided by a sing-box process on every OS.
//! Creating the network interface needs administrator rights, the core itself does not.

use crate::core::manager;
use crate::services::kill_switch;
use crate::utils::{paths, process};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddrV4, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// This computer's own addresses in the tunnel. The next one of each stands for the internet.
pub const ADDRESS: Ipv4Addr = Ipv4Addr::new(172, 18, 0, 1);
pub const ADDRESS6: Ipv6Addr = Ipv6Addr::new(0xfdfe, 0xdcba, 0x9876, 0, 0, 0, 0, 1);
/// In a network that only exists for examples. Shows which way the system sends something.
pub const NOWHERE: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), 9);
/// sing-box sets up the interface and routes right after launch, or exits
const START_TIME: Duration = Duration::from_millis(1500);

/// The servers in use by address and by name, as rule sets in files. sing-box reads them again
/// when they change, so TUN can keep running while another server takes over.
pub const SERVER_SETS: [&str; 2] = ["server-ips", "server-names"];
/// sing-box waits 100 ms for further changes before it reads a file again
const RELOAD_TIME: Duration = Duration::from_millis(300);

#[cfg(unix)]
fn is_admin() -> bool {
    // SAFETY: geteuid() cannot fail and touches no memory
    unsafe { libc::geteuid() == 0 }
}

#[cfg(windows)]
fn is_admin() -> bool {
    // Only succeeds in an elevated session
    Command::new("net")
        .arg("session")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Whether starting or stopping TUN would prompt for a sudo password right now.
pub fn needs_password() -> bool {
    cfg!(unix)
        && !is_admin()
        && !Command::new("sudo")
            .args(["-n", "true"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
}

/// Asks for the sudo password if needed. Must not be called while the TUI owns the terminal.
pub fn ensure_authorized() -> Result<()> {
    authorize("TUN mode needs administrator rights")
}

pub fn authorize(reason: &str) -> Result<()> {
    if is_admin() {
        return Ok(());
    }
    if cfg!(windows) {
        bail!("{}. Start the terminal with 'Run as administrator'", reason);
    }
    if needs_password() {
        println!("{}.", reason);
        let status = Command::new("sudo")
            .arg("-v")
            .status()
            .with_context(|| format!("{}, but sudo is not available", reason))?;
        if !status.success() {
            bail!("{}", reason);
        }
    }
    Ok(())
}

/// Runs a program with administrator rights, once `ensure_authorized` has asked for them.
pub fn as_admin(program: &Path) -> Command {
    if is_admin() {
        return Command::new(program);
    }
    let mut sudo = Command::new("sudo");
    sudo.arg("-n").arg(program);
    sudo
}

/// What a new network card gets from the system.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ipv6 {
    On,
    /// No address, although other cards may have one
    Off,
    /// The kernel has none
    Missing,
}

/// Only Linux is asked, other systems are taken to have it.
pub fn ipv6() -> Ipv6 {
    if !cfg!(target_os = "linux") {
        return Ipv6::On;
    }
    // The first socket loads IPv6 where it is a module. If sing-box opened it, the tunnel would
    // already be set up for a system without IPv6
    let _ = UdpSocket::bind("[::1]:0");
    ipv6_of_new_cards(Path::new("/proc/sys/net/ipv6"))
}

fn ipv6_of_new_cards(settings: &Path) -> Ipv6 {
    // Turning it off for `all` changes this as well
    match std::fs::read_to_string(settings.join("conf/default/disable_ipv6")) {
        Ok(disabled) if disabled.trim() != "0" => Ipv6::Off,
        Err(e) if e.kind() == ErrorKind::NotFound => Ipv6::Missing,
        _ => Ipv6::On,
    }
}

/// The process that provides TUN. With the kill switch this is its guard, which also runs while
/// it has to start TUN again.
pub fn is_running() -> bool {
    paths::tun_pid_file().exists() && process::running(&paths::tun_pid_file()).is_some()
}

pub fn server_set_file(set: &str) -> PathBuf {
    let dir = paths::config_dir().join("rule-sets");
    dir.join(format!("{}.json", set))
}

/// Hosts by the key that sing-box has for them, in the order of `SERVER_SETS`.
pub fn sort_hosts(hosts: &[String]) -> [(&'static str, Vec<&String>); 2] {
    let is_ip = |host: &&String| host.parse::<IpAddr>().is_ok();
    let (ips, names) = hosts.iter().partition(is_ip);
    [("ip_cidr", ips), ("domain", names)]
}

/// Hosts that the core may reach past TUN. Only the monitor and those who stopped it change
/// them, so two never do at the same time.
pub fn servers() -> Vec<String> {
    let hosts = SERVER_SETS.into_iter().filter_map(|set| {
        let json = std::fs::read(server_set_file(set)).ok()?;
        let json: Value = serde_json::from_slice(&json).ok()?;
        let rule = json["rules"][0].as_object()?.values().next()?;
        serde_json::from_value::<Vec<String>>(rule.clone()).ok()
    });
    hosts.flatten().collect()
}

/// Returns whether that changed something.
pub fn set_servers(hosts: &[String]) -> Result<bool> {
    let mut changed = false;
    for (set, (key, mut hosts)) in SERVER_SETS.into_iter().zip(sort_hosts(hosts)) {
        hosts.sort();
        hosts.dedup();
        let rules = match hosts.is_empty() {
            true => json!([]),
            false => json!([{ key: hosts }]),
        };
        let json = json!({ "version": 3, "rules": rules }).to_string();
        let path = server_set_file(set);
        if std::fs::read_to_string(&path).is_ok_and(|old| old == json) {
            continue;
        }
        paths::write_atomic(&path, json.as_bytes())?;
        changed = true;
    }
    Ok(changed)
}

/// A running TUN knows the new hosts when this returns.
pub fn add_servers(hosts: &[String]) -> Result<()> {
    if set_servers(&[&servers(), hosts].concat())? && is_running() {
        std::thread::sleep(RELOAD_TIME);
    }
    Ok(())
}

fn config_file() -> PathBuf {
    paths::config_dir().join("tun_config.json")
}

/// Whether TUN runs with exactly this config.
pub fn runs_with(config: &Value) -> bool {
    let json = std::fs::read(config_file()).unwrap_or_default();
    is_running() && serde_json::from_slice::<Value>(&json).is_ok_and(|c| c == *config)
}

/// A TUN process that was just launched.
pub struct Launch {
    at: Instant,
    log: PathBuf,
    /// Its other end is gone when the process is
    alive: Receiver<()>,
    is_guarded: bool,
}

/// What happens when TUN ends by itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Protection {
    /// Programs use the normal internet again
    None,
    /// The kill switch blocks the internet and starts TUN again, once it has worked
    Guard,
    /// Also when it does not start now, because there was a connection before
    Stay,
}

/// Has sing-box provide TUN.
pub fn command(mut singbox: Command, config: &Path) -> Command {
    singbox
        .args(["--disable-color", "run", "-c"])
        .arg(config)
        .stdin(Stdio::null());
    singbox
}

/// Returns once programs use the tunnel. The core must not start before: in the moment when the
/// tunnel opens, sing-box does not see yet which program sends something. It would take the
/// core's connection to the server for one of the others, and hand it back to the core.
pub fn start(singbox: &Path, config: &Value, protection: Protection) -> Result<Launch> {
    let config_path = config_file();
    manager::write_config(&config_path, config)?;

    let log = paths::log_dir().join("tun-start.log");
    std::fs::create_dir_all(paths::log_dir())?;
    let output = std::fs::File::create(&log)?;
    let is_guarded = protection != Protection::None;
    let mut command = match is_guarded {
        true => kill_switch::guard(singbox, &config_path, protection == Protection::Stay)?,
        false => {
            wait_for_old_card();
            command(as_admin(singbox), &config_path)
        }
    };
    let program = command.get_program().to_owned();
    command
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(output);
    process::detach(&mut command);
    let mut child = command.spawn().context("Failed to start the TUN process")?;
    process::write_pid_file(
        &paths::tun_pid_file(),
        "tun",
        child.id(),
        Path::new(&program),
    )?;

    let (end, alive) = channel();
    std::thread::spawn(move || {
        let _ = child.wait();
        drop(end);
    });
    let launch = Launch {
        at: Instant::now(),
        log,
        alive,
        is_guarded,
    };
    if is_guarded {
        launch.wait_for_guard()?;
        return Ok(launch);
    }
    while !is_open() && launch.at.elapsed() < START_TIME {
        launch.watch(Duration::from_millis(10))?;
    }
    // Then sing-box sees programs after 5 ms, on a busy computer after 30 ms
    launch.watch(Duration::from_millis(50))?;
    Ok(launch)
}

/// Runs the guard of the kill switch once more, for a connection that is still there.
pub fn start_again(singbox: &Path) -> Result<()> {
    let config = serde_json::from_slice(&std::fs::read(config_file())?)?;
    start(singbox, &config, Protection::Stay).map(|_| ())
}

impl Launch {
    /// Fails when the process ends within `time`.
    fn watch(&self, time: Duration) -> Result<()> {
        if self.alive.recv_timeout(time) == Err(RecvTimeoutError::Timeout) {
            return Ok(());
        }
        let _ = std::fs::remove_file(paths::tun_pid_file());
        bail!("{}", failure_reason(&self.log))
    }

    /// The guard tells when TUN is open, or that it did not start.
    fn wait_for_guard(&self) -> Result<()> {
        loop {
            self.watch(Duration::from_millis(10))?;
            match kill_switch::has_opened(&self.log) {
                Some(true) => return Ok(()),
                Some(false) => bail!("{}", failure_reason(&self.log)),
                None => {}
            }
        }
    }

    /// Fails when TUN does not stay.
    pub fn finish(self) -> Result<()> {
        match self.is_guarded {
            true => Ok(()),
            false => self.watch(START_TIME.saturating_sub(self.at.elapsed())),
        }
    }
}

fn failure_reason(log: &Path) -> String {
    let reason = manager::failure_reason(log);
    // Older versions do not know this part of the config, and call it an unknown field
    match reason.contains("udp_mapping") {
        true => "The kill switch needs sing-box 1.14 or newer. Install it with: \
                 v2rayr core install-singbox"
            .to_string(),
        false => reason,
    }
}

/// Windows removes the network card of a TUN process a moment after its end. Before that, sing-box
/// fails because the address is in use, and `is_open` is about the old tunnel.
pub fn wait_for_old_card() {
    #[cfg(windows)]
    {
        const LIMIT: Duration = Duration::from_secs(10);
        let started = Instant::now();
        while has_card([ADDRESS.into(), ADDRESS6.into()]) && started.elapsed() < LIMIT {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Whether a network card has one of these addresses, also one that is not connected.
#[cfg(windows)]
fn has_card(addresses: [IpAddr; 2]) -> bool {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        FreeMibTable, GetUnicastIpAddressTable, MIB_UNICASTIPADDRESS_ROW,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC};
    let is_wanted = |row: &MIB_UNICASTIPADDRESS_ROW| {
        // SAFETY: the family says which address is there
        let address: IpAddr = unsafe {
            match row.Address.si_family {
                AF_INET => {
                    let address = row.Address.Ipv4.sin_addr.S_un.S_addr;
                    Ipv4Addr::from(address.to_ne_bytes()).into()
                }
                AF_INET6 => Ipv6Addr::from(row.Address.Ipv6.sin6_addr.u.Byte).into(),
                _ => return false,
            }
        };
        addresses.contains(&address)
    };
    let mut table = std::ptr::null_mut();
    // SAFETY: on success there is a table with `NumEntries` rows, which is freed once
    unsafe {
        if GetUnicastIpAddressTable(AF_UNSPEC, &mut table) != 0 {
            return false;
        }
        let rows = std::ptr::addr_of!((*table).Table).cast();
        let rows = std::slice::from_raw_parts(rows, (*table).NumEntries as usize);
        let has_card = rows.iter().any(is_wanted);
        FreeMibTable(table.cast());
        has_card
    }
}

/// Whether the system sends what programs send into the tunnel.
pub fn is_open() -> bool {
    let route = || {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        // Sends nothing, but picks the address to send from
        socket.connect(NOWHERE)?;
        socket.local_addr()
    };
    route().is_ok_and(|from| from.ip() == ADDRESS)
}

/// Name of the tunnel's network interface.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn device() -> Option<String> {
    use std::ffi::CStr;
    // The first network that somebody adds to Docker has the same address. Not on macOS, which
    // also cuts masks short.
    const MASK: Ipv4Addr = Ipv4Addr::new(255, 255, 255, 252);
    let has_mask = cfg!(target_os = "linux");
    // SAFETY: only called with pointers from getifaddrs(), which are null or valid
    let ip = |address: *const libc::sockaddr| unsafe {
        let is_ip = !address.is_null() && i32::from((*address).sa_family) == libc::AF_INET;
        is_ip.then(|| {
            Ipv4Addr::from(u32::from_be(
                (*address.cast::<libc::sockaddr_in>()).sin_addr.s_addr,
            ))
        })
    };
    let mut list = std::ptr::null_mut();
    // SAFETY: the list is read before it is freed, once, and only if there is one
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return None;
        }
        let mut next = list;
        let mut name = None;
        while let Some(entry) = next.as_ref() {
            let is_ours = ip(entry.ifa_addr) == Some(ADDRESS);
            if is_ours && (!has_mask || ip(entry.ifa_netmask) == Some(MASK)) {
                name = Some(
                    CStr::from_ptr(entry.ifa_name)
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            next = entry.ifa_next;
        }
        libc::freeifaddrs(list);
        name
    }
}

pub fn stop() -> Result<bool> {
    if !is_running() {
        return Ok(false);
    }
    process::stop(&paths::tun_pid_file()).context("Failed to stop TUN mode")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn cards_are_found_by_their_address() {
        let nowhere = IpAddr::from(*NOWHERE.ip());
        assert!(has_card([nowhere, Ipv4Addr::LOCALHOST.into()]));
        let has_ipv6 = UdpSocket::bind((Ipv6Addr::LOCALHOST, 0)).is_ok();
        assert_eq!(has_card([nowhere, Ipv6Addr::LOCALHOST.into()]), has_ipv6);
        assert!(!has_card([nowhere, Ipv6Addr::UNSPECIFIED.into()]));
    }

    #[test]
    fn an_old_singbox_is_named_as_the_reason() {
        let log = tempfile::NamedTempFile::new().unwrap();
        let reason = |text: &str| {
            std::fs::write(log.path(), text).unwrap();
            failure_reason(log.path())
        };
        let old = "FATAL[0000] decode config at tun_config.json: inbounds[0].udp_mapping: \
                   json: unknown field \"udp_mapping\"";
        assert!(reason(old).contains("needs sing-box 1.14"));
        assert_eq!(reason("FATAL[0000] broken"), "FATAL[0000] broken");
    }

    #[test]
    fn new_cards_can_be_without_ipv6() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(ipv6_of_new_cards(dir.path()), Ipv6::Missing);
        let new_cards = dir.path().join("conf/default");
        std::fs::create_dir_all(&new_cards).unwrap();
        for (disabled, expected) in [("0\n", Ipv6::On), ("1\n", Ipv6::Off)] {
            std::fs::write(new_cards.join("disable_ipv6"), disabled).unwrap();
            assert_eq!(ipv6_of_new_cards(dir.path()), expected);
        }
    }
}
