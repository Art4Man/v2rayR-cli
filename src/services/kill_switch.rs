//! Keeps programs from going past TUN, also while it is down.
//!
//! `v2rayr guard` runs with administrator rights. It has the system block whatever does not go
//! through the tunnel, and starts TUN again when that stops. The block outlives the guard, so
//! that nothing gets out during a reconnect or after a crash. `lift` removes it, and so does a
//! restart of the computer. On Windows it ends with the guard, because it could survive a
//! shutdown there, and nobody would know why a computer has no internet.

use crate::services::tun::{self, ADDRESS, ADDRESS6};
use crate::utils::{paths, process};
use anyhow::{bail, Context, Result};
use platform::Block;
use std::io::Write;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use tokio::process::Child;
use tokio::time::{sleep, timeout};

/// By this the block knows what sing-box itself sends: a mark on Linux, a group on macOS
pub const MARK: u32 = 0x7632;

/// Local networks, where the internet is not. Broadcast and multicast stay in them, too.
const LOCAL: [(Ipv4Addr, u8); 6] = [
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(224, 0, 0, 0), 4),
    (Ipv4Addr::BROADCAST, 32),
];
const LOCAL6: [(Ipv6Addr, u8); 3] = [
    (Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0), 10),
    (Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0), 7),
    (Ipv6Addr::new(0xff00, 0, 0, 0, 0, 0, 0, 0), 8),
];

/// Lines of the guard for the program that started it
const OPEN: &str = "TUN is open";
const FAILED: &str = "TUN did not start, trying again";

/// Seconds before TUN is started again, the last one for all further attempts
const PAUSES: [u64; 3] = [0, 2, 10];
/// TUN that ran this long does not stop in a loop
const STABLE_AFTER: Duration = Duration::from_secs(60);
/// Loading large rules can take a while on slow machines
const START_TIMEOUT: Duration = Duration::from_secs(15);
/// Until sing-box sees which program sends something, see `tun::start`
const BLIND_TIME: Duration = Duration::from_millis(100);
/// Between two looks whether the system still uses the tunnel
const LOOK: Duration = Duration::from_secs(1);

/// Present while the system may block what goes past TUN. Holds an id of the time since the
/// computer started, because a restart lifts the block.
fn marker() -> PathBuf {
    paths::config_dir().join("kill_switch.active")
}

/// Whether there may be a block, also without a guard.
pub fn is_on() -> bool {
    std::fs::read_to_string(marker()).is_ok_and(|id| platform::boot_id() == Some(id))
}

/// Fails when this computer lacks something for the block.
pub fn check() -> Result<()> {
    platform::check()
}

/// The guard as a command. With `stay` it goes on when TUN does not start at once, because
/// there already was a connection to protect.
pub fn guard(singbox: &Path, config: &Path, stay: bool) -> Result<Command> {
    if let Some(id) = platform::boot_id() {
        paths::write_atomic(&marker(), id.as_bytes())?;
    }
    let mut command = tun::as_admin(&process::current_exe()?);
    command.arg("guard").arg("--singbox").arg(singbox);
    command.arg("--config").arg(config);
    if let Some(port) = ssh_port() {
        command.args(["--ssh-port", &port.to_string()]);
    }
    if stay {
        command.arg("--stay");
    }
    Ok(command)
}

/// Whoever is logged in from far away must not be cut off.
fn ssh_port() -> Option<u16> {
    let login = std::env::var("SSH_CONNECTION").ok()?;
    login.split(' ').nth(3)?.parse().ok()
}

/// Keeps everything blocked from one guard to the next, as long as the result exists. Only
/// needed where the block ends with the guard.
pub fn hold() -> Result<Option<impl Sized>> {
    if platform::boot_id().is_some() {
        return Ok(None);
    }
    let mut block = Block::new(ssh_port())?;
    block.close()?;
    Ok(Some(block))
}

/// Whether TUN opened, from the log of the guard. `None` while it is not decided.
pub fn has_opened(log: &Path) -> Option<bool> {
    let log = std::fs::read(log).unwrap_or_default();
    let log = String::from_utf8_lossy(&log);
    log.lines().find_map(|line| match line {
        OPEN => Some(true),
        FAILED => Some(false),
        _ => None,
    })
}

/// Lets everything out again. Needs `tun::ensure_authorized`.
pub fn lift() -> Result<()> {
    if is_on() {
        let guard = process::current_exe()?;
        process::run(tun::as_admin(&guard).args(["guard", "--lift"]))
            .context("The kill switch still blocks the internet")?;
    }
    let _ = std::fs::remove_file(marker());
    Ok(())
}

/// `lift` in the process with administrator rights.
pub fn lift_now() -> Result<()> {
    platform::lift()
}

/// Body of the guard. It ends when it is asked to, and leaves everything blocked.
pub async fn run(singbox: &Path, config: &Path, ssh_port: Option<u16>, stay: bool) -> Result<()> {
    let mut stop = std::pin::pin!(process::stop_requested());
    let mut block = Block::new(ssh_port)?;
    block.close()?;
    platform::take_over()?;
    let mut failures = 0;
    let mut has_opened = false;
    loop {
        let started = Instant::now();
        let mut tun = launch(singbox, config)?;
        let reason = tokio::select! {
            biased;
            _ = &mut stop => None,
            reason = watch(&mut tun, &mut block, &mut has_opened) => Some(reason),
        };
        // Not after TUN ended: another program may get an interface with the same name
        let closed = block.close();
        end(&mut tun).await;
        let Some(reason) = reason else {
            return closed;
        };
        say(&reason);
        if let Err(e) = closed {
            say(&format!("{:#}", e));
        }
        if !has_opened {
            if !stay {
                bail!("TUN did not start");
            }
            say(FAILED);
        }
        if has_opened && started.elapsed() > STABLE_AFTER {
            failures = 0;
        }
        let pause = PAUSES[failures.min(PAUSES.len() - 1)];
        failures += 1;
        tokio::select! {
            _ = &mut stop => return Ok(()),
            _ = sleep(Duration::from_secs(pause)) => {}
        }
    }
}

/// Into the log. A full disk is no reason to end.
fn say(text: &str) {
    let _ = writeln!(std::io::stdout(), "{}", text);
}

fn launch(singbox: &Path, config: &Path) -> Result<Child> {
    tun::wait_for_old_card();
    let mut command = tun::command(Command::new(singbox), config);
    platform::prepare(&mut command);
    tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("Failed to run {}", singbox.display()))
}

/// Lets programs into the tunnel once it is there. Returns why TUN has to be started again.
async fn watch(tun: &mut Child, block: &mut Block, has_opened: &mut bool) -> String {
    let started = Instant::now();
    let ended = |status: std::io::Result<std::process::ExitStatus>| match status {
        Ok(status) => format!("TUN stopped ({})", status),
        Err(e) => format!("TUN stopped ({})", e),
    };
    while !tun::is_open() {
        if let Ok(status) = timeout(Duration::from_millis(10), tun.wait()).await {
            return ended(status);
        }
        if started.elapsed() > START_TIMEOUT {
            return "TUN takes too long to open".to_string();
        }
    }
    if let Ok(status) = timeout(BLIND_TIME, tun.wait()).await {
        return ended(status);
    }
    if let Err(e) = block.open() {
        return format!("{:#}", e);
    }
    *has_opened = true;
    say(OPEN);

    // Other programs may remove the routes that TUN needs. It does not notice that.
    let mut misses = 0;
    while misses < 3 {
        if let Ok(status) = timeout(LOOK, tun.wait()).await {
            return ended(status);
        }
        misses = if tun::is_open() { 0 } else { misses + 1 };
    }
    "The system does not use the tunnel any more".to_string()
}

/// Asks first, so that TUN can remove its routes.
async fn end(tun: &mut Child) {
    if let Some(pid) = tun.id() {
        let _ = process::terminate(pid, false);
        let _ = timeout(Duration::from_secs(2), tun.wait()).await;
    }
    let _ = tun.kill().await;
}

/// Runs a command that reads its rules from the input. Returns all that it says.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn feed(command: &mut Command, input: &str) -> Result<String> {
    use std::process::Stdio;
    let program = Path::new(command.get_program()).file_name();
    let program = program.unwrap_or_default().to_string_lossy().into_owned();
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Failed to run {}", program))?;
    if let Some(mut stdin) = child.stdin.take() {
        // What is wrong with the input is told below
        let _ = stdin.write_all(input.as_bytes());
    }
    let output = child.wait_with_output()?;
    let text = [output.stdout, output.stderr].concat();
    let text = String::from_utf8_lossy(&text).trim().to_string();
    if !output.status.success() {
        // In one line, because only that one gets from the log into the error. macOS always
        // begins with two lines about something that it lacks.
        let lines = text.lines().map(str::trim);
        let text: Vec<_> = lines.filter(|l| !l.contains("ALTQ")).collect();
        bail!(
            "Failed to block the internet. {}: {}",
            program,
            text.join(" ")
        );
    }
    Ok(text)
}

/// Networks as the firewalls of Linux and macOS want them.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn list<A: std::fmt::Display>(networks: &[(A, u8)]) -> String {
    let networks = networks.iter().map(|(a, bits)| format!("{}/{}", a, bits));
    networks.collect::<Vec<_>>().join(", ")
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    /// A table of its own, so that the rules of firewalls stay as they are.
    pub struct Block {
        nft: PathBuf,
        ssh_port: Option<u16>,
    }

    impl Block {
        pub fn new(ssh_port: Option<u16>) -> Result<Self> {
            let nft = find_nft()?;
            Ok(Self { nft, ssh_port })
        }

        /// Only sing-box and the local network, for as long as there is no tunnel.
        pub fn close(&mut self) -> Result<()> {
            self.load(&rules(None, self.ssh_port))
        }

        /// The tunnel as well.
        pub fn open(&mut self) -> Result<()> {
            let tunnel = tun::device().context("The tunnel is gone")?;
            self.load(&rules(Some(&tunnel), self.ssh_port))
        }

        fn load(&self, rules: &str) -> Result<()> {
            feed(Command::new(&self.nft).args(["-f", "-"]), rules).map(|_| ())
        }
    }

    pub fn check() -> Result<()> {
        find_nft().map(|_| ())
    }

    /// Users often do not have the folders for administrators in their `PATH`.
    fn find_nft() -> Result<PathBuf> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path)
            .chain(["/usr/sbin", "/sbin", "/usr/local/sbin"].map(PathBuf::from))
            .map(|dir| dir.join("nft"))
            .find(|nft| nft.is_file())
            .context("The kill switch needs the program 'nft'. Install the package 'nftables'")
    }

    /// `delete` fails without a table, so it is always made first. All of it happens at once.
    const REMOVE: &str = "table inet v2rayr\ndelete table inet v2rayr\n";

    /// What is not listed fails at once, instead of waiting for an answer that never comes. The
    /// local network gets neither the names of sites nor what was on its way through the tunnel.
    pub(super) fn rules(tunnel: Option<&str>, ssh_port: Option<u16>) -> String {
        let tunnel = tunnel.map_or(String::new(), |t| format!(r#"oifname "{}" accept"#, t));
        let ssh_port = ssh_port.unwrap_or(22);
        let (local, local6) = (list(&LOCAL), list(&LOCAL6));
        format!(
            r#"{REMOVE}table inet v2rayr {{
    chain check {{
        oifname "lo" accept
        meta mark {MARK} accept
        {tunnel}
        ip daddr {ADDRESS}/30 reject
        ip6 daddr {ADDRESS6}/126 reject
        tcp sport {{ 22, {ssh_port} }} tcp flags & (syn | ack) != syn accept
        udp sport 68 udp dport 67 accept
        udp sport 546 udp dport 547 accept
        meta l4proto {{ tcp, udp }} th dport 53 reject
        icmpv6 type {{ nd-router-solicit, nd-neighbor-solicit, nd-neighbor-advert }} accept
        ip daddr {{ {local} }} accept
        ip6 daddr {{ {local6} }} accept
        reject with icmpx type admin-prohibited
    }}
    chain output {{ type filter hook output priority 0; policy accept; jump check; }}
    chain forward {{ type filter hook forward priority 0; policy accept; jump check; }}
}}
"#
        )
    }

    pub fn lift() -> Result<()> {
        let nft = find_nft()?;
        let result = feed(Command::new(&nft).args(["-f", "-"]), REMOVE);
        let show = ["list", "table", "inet", "v2rayr"];
        // A kernel that knows no tables never blocked anything either
        if result.is_err() && !Command::new(&nft).args(show).output()?.status.success() {
            return Ok(());
        }
        result.map(|_| ())
    }

    pub fn take_over() -> Result<()> {
        Ok(())
    }

    /// TUN must not go on without its guard.
    pub fn prepare(command: &mut Command) {
        use std::os::unix::process::CommandExt;
        // SAFETY: prctl() is a plain system call, which is allowed between fork and exec
        unsafe {
            command.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            })
        };
    }

    pub fn boot_id() -> Option<String> {
        Some(std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::sync::OnceLock;

    /// The rules of macOS look into everything below "com.apple", and can stay as they are
    const ANCHOR: &str = "com.apple/v2rayr";
    /// pf runs as long as anybody holds a token. Like pf, this folder starts empty.
    const TOKEN: &str = "/var/run/v2rayr.pf";

    fn pfctl(args: &[&str]) -> Command {
        let mut command = Command::new("/sbin/pfctl");
        command.args(args);
        command
    }

    pub struct Block {
        ssh_port: Option<u16>,
    }

    impl Block {
        pub fn new(ssh_port: Option<u16>) -> Result<Self> {
            let rules = process::run(&mut pfctl(&["-s", "rules"]))?;
            let line = r#"anchor "com.apple/*""#;
            if !rules.lines().any(|rule| rule.starts_with(line)) {
                bail!("Failed to block the internet. /etc/pf.conf has no {}", line);
            }
            Ok(Self { ssh_port })
        }

        pub fn close(&mut self) -> Result<()> {
            self.load(None)
        }

        pub fn open(&mut self) -> Result<()> {
            let tunnel = tun::device().context("The tunnel is gone")?;
            self.load(Some(&tunnel))
        }

        fn load(&self, tunnel: Option<&str>) -> Result<()> {
            let rules = rules(tunnel, self.ssh_port);
            feed(&mut pfctl(&["-a", ANCHOR, "-f", "-"]), &rules)?;
            turn_on()
        }
    }

    /// pf is off on most computers, and other programs may turn it off again.
    fn turn_on() -> Result<()> {
        let info = process::run(&mut pfctl(&["-s", "info"]))?;
        if info.contains("Status: Enabled") && Path::new(TOKEN).exists() {
            return Ok(());
        }
        let answer = feed(&mut pfctl(&["-E"]), "")?;
        let token = answer.lines().find_map(|l| l.strip_prefix("Token : "));
        std::fs::write(TOKEN, token.unwrap_or_default())?;
        Ok(())
    }

    /// Like the rules on Linux, but macOS always asks the router itself for the names of sites,
    /// if that is where they come from. TUN cannot change that.
    pub(super) fn rules(tunnel: Option<&str>, ssh_port: Option<u16>) -> String {
        let names = "proto { tcp, udp } from any to any port 53";
        let tunnel = match tunnel {
            Some(tunnel) => format!("pass out quick on {} all no state", tunnel),
            None => format!("block return out quick {}", names),
        };
        let ssh_port = ssh_port.unwrap_or(22);
        let (local, local6) = (list(&LOCAL), list(&LOCAL6));
        format!(
            "\
pass out quick on lo0 all no state
pass out quick proto {{ tcp, udp }} all group {MARK} no state
{tunnel}
block return out quick inet from any to {ADDRESS}/30
block return out quick inet6 from any to {ADDRESS6}/126
pass out quick proto tcp from any port {{ 22, {ssh_port} }} to any flags A/A no state
pass out quick inet proto udp from any port 68 to any port 67 no state
pass out quick inet6 proto udp from any port 546 to any port 547 no state
pass out quick inet6 proto 58 all icmp6-type {{ 133, 135, 136 }} no state
pass out quick inet from any to {{ {local} }} no state
pass out quick inet6 from any to {{ {local6} }} no state
block return out quick all
"
        )
    }

    pub fn check() -> Result<()> {
        Ok(())
    }

    pub fn lift() -> Result<()> {
        take_over()?;
        process::run(&mut pfctl(&["-a", ANCHOR, "-F", "rules"]))?;
        if let Ok(token) = std::fs::read_to_string(TOKEN) {
            // Fails when somebody turned pf off, which ends all tokens
            let _ = process::run(&mut pfctl(&["-X", &token]));
            let _ = std::fs::remove_file(TOKEN);
        }
        Ok(())
    }

    /// Ends the sing-box of a guard that was killed. Nobody else runs in this group.
    pub fn take_over() -> Result<()> {
        for signal in ["-TERM", "-KILL"] {
            let group = MARK.to_string();
            let mut pkill = Command::new("/usr/bin/pkill");
            if process::run(pkill.args([signal, "-G", &group])).is_err() {
                // There is none
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(())
    }

    pub fn prepare(command: &mut Command) {
        use std::os::unix::process::CommandExt;
        command.gid(MARK);
    }

    pub fn boot_id() -> Option<String> {
        static ID: OnceLock<String> = OnceLock::new();
        let read = || {
            let mut sysctl = Command::new("/usr/sbin/sysctl");
            process::run(sysctl.args(["-n", "kern.bootsessionuuid"])).unwrap_or_default()
        };
        Some(ID.get_or_init(read).clone())
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::services::tun::NOWHERE;
    use std::os::windows::io::AsRawHandle;
    use wfp::{ActionType, Condition, FilterBuilder, FilterEngine, FilterEngineBuilder};
    use wfp::{Guid, Layer, SubLayerBuilder, Transaction, WeightRange};
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform as windows;

    const NAME: &str = "v2rayr kill switch";
    const FAILED_TO_BLOCK: &str = "Failed to block the internet";
    /// Weight of the filter that is asked first, in its group
    const FIRST: u8 = 15;

    /// Filters of the Windows Filtering Platform, which end with the process that made them.
    pub struct Block {
        engine: FilterEngine,
        /// The filters in here do not mix with those of other programs
        group: Guid,
        filters: Vec<u64>,
        /// Ports for logins from far away
        logins: Vec<u16>,
    }

    impl Block {
        pub fn new(ssh_port: Option<u16>) -> Result<Self> {
            // Two blocks can exist at the same time, see `hold`
            let group = Guid::from_u128(uuid::Uuid::new_v4().as_u128());
            let engine = engine_with(group).context(FAILED_TO_BLOCK)?;
            let mut logins = vec![22, ssh_port.unwrap_or(22), desktop_port()];
            logins.sort();
            logins.dedup();
            Ok(Self {
                engine,
                group,
                filters: Vec::new(),
                logins,
            })
        }

        pub fn close(&mut self) -> Result<()> {
            self.load(&[]).context(FAILED_TO_BLOCK)
        }

        pub fn open(&mut self) -> Result<()> {
            let programs = process::job::programs()?;
            if programs.is_empty() {
                bail!("The tunnel is gone");
            }
            self.load(&programs).context(FAILED_TO_BLOCK)
        }

        /// Replaces all filters at once.
        fn load(&mut self, programs: &[PathBuf]) -> Result<()> {
            let rules = rules(programs, &self.logins)?;
            let engine = self.engine.as_raw_handle();
            let change = Transaction::new(&mut self.engine)?;
            for old in &self.filters {
                wfp::delete_filter(&change, *old)?;
            }
            let mut filters = match programs.is_empty() || !process::explores("firm") {
                true => Vec::new(),
                false => let_tunnel_in(engine, self.group)?,
            };
            for (weight, rule) in (0..=FIRST).rev().zip(rules) {
                for layer in rule.layers {
                    let filter = FilterBuilder::default().name(NAME).action(rule.action);
                    let filter = filter.layer(layer).sublayer(self.group);
                    let filter = filter.weight(WeightRange::try_from(weight)?);
                    let conditions = rule.conditions.iter().cloned();
                    let filter = conditions.fold(filter, |filter, c| filter.condition(c));
                    filters.push(filter.add(&change)?);
                }
            }
            change.commit()?;
            self.filters = filters;
            Ok(())
        }
    }

    /// Windows removes everything that is made with this engine when the process ends.
    fn engine_with(group: Guid) -> std::io::Result<FilterEngine> {
        let mut engine = FilterEngineBuilder::default().dynamic().open()?;
        let change = Transaction::new(&mut engine)?;
        let layer = SubLayerBuilder::default().name(NAME).guid(group);
        layer.weight(u16::MAX).add(&change)?;
        change.commit()?;
        Ok(engine)
    }

    /// Every connection of a program comes back out of the tunnel, as if its other end had made it
    /// to sing-box. Windows Firewall drops what comes in at a network card that is new to it, until
    /// it has looked at the network, and the program would hang for seconds. No firewall overrules
    /// these filters, which `wfp` cannot make.
    fn let_tunnel_in(engine: HANDLE, group: Guid) -> std::io::Result<Vec<u64>> {
        use windows::*;
        let mut name: Vec<u16> = NAME.encode_utf16().chain([0]).collect();
        let mut add = |layer: Layer, kind, own, other| {
            let is = |field, address| FWPM_FILTER_CONDITION0 {
                fieldKey: field,
                matchType: FWP_MATCH_EQUAL,
                conditionValue: FWP_CONDITION_VALUE0 {
                    r#type: kind,
                    Anonymous: address,
                },
            };
            let mut conditions = [
                is(FWPM_CONDITION_IP_LOCAL_ADDRESS, own),
                is(FWPM_CONDITION_IP_REMOTE_ADDRESS, other),
            ];
            let mut filter = FWPM_FILTER0 {
                flags: FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT,
                layerKey: layer.guid().into(),
                subLayerKey: group.into(),
                numFilterConditions: 2,
                filterCondition: conditions.as_mut_ptr(),
                ..Default::default()
            };
            filter.displayData.name = name.as_mut_ptr();
            filter.action.r#type = FWP_ACTION_PERMIT;
            filter.weight.r#type = FWP_UINT8;
            filter.weight.Anonymous.uint8 = FIRST;
            let mut id = 0;
            // SAFETY: Windows copies what the filter points to, and all of it still exists
            match unsafe { FwpmFilterAdd0(engine, &filter, std::ptr::null_mut(), &mut id) } {
                0 => Ok(id),
                error => Err(std::io::Error::from_raw_os_error(error as i32)),
            }
        };
        let [own, other] = [0, 1].map(|n| FWP_CONDITION_VALUE0_0 {
            uint32: ADDRESS.to_bits() + n,
        });
        let v4 = add(Layer::AcceptV4, FWP_UINT32, own, other)?;
        let mut bytes = [0, 1].map(|n| FWP_BYTE_ARRAY16 {
            byteArray16: Ipv6Addr::from_bits(ADDRESS6.to_bits() + n).octets(),
        });
        let [own, other] = bytes.each_mut().map(|address| FWP_CONDITION_VALUE0_0 {
            byteArray16: address,
        });
        let v6 = add(Layer::AcceptV6, FWP_BYTE_ARRAY16_TYPE, own, other)?;
        Ok(vec![v4, v6])
    }

    pub(super) struct Rule {
        pub action: ActionType,
        pub layers: Vec<Layer>,
        /// Of several conditions about the same thing, one has to be true
        pub conditions: Vec<Condition>,
    }

    /// The first rule that fits decides. TUN is open when there are `programs` that provide it.
    pub(super) fn rules(programs: &[PathBuf], logins: &[u16]) -> Result<Vec<Rule>> {
        use wfp::AppIdConditionBuilder as Program;
        use wfp::IcmpConditionBuilder as Icmp;
        use wfp::IpAddressConditionBuilder as Address;
        use wfp::PortConditionBuilder as Port;
        use wfp::ProtocolConditionBuilder as Protocol;
        use ActionType::{Block, Permit};

        let v4 = vec![Layer::ConnectV4, Layer::AcceptV4];
        let v6 = vec![Layer::ConnectV6, Layer::AcceptV6];
        let all = [&v4[..], &v6[..]].concat();
        let (outgoing, incoming) = (vec![v4[0], v6[0]], vec![v4[1], v6[1]]);
        let (tcp, udp) = (Protocol::tcp().build(), Protocol::udp().build());
        let ports = |from, to| {
            let ports = [Port::local().equal(from), Port::remote().equal(to)];
            [vec![udp.clone()], ports.map(|p| p.build()).to_vec()].concat()
        };
        let to_v4 = |(address, bits)| Address::remote().subnet_v4(address, bits).build();
        let to_v6 = |(address, bits)| Address::remote().subnet_v6(address, bits).build();
        let rule = |action, layers: &Vec<Layer>, conditions| Rule {
            action,
            layers: layers.clone(),
            conditions,
        };

        let loopback = wfp::LoopbackConditionBuilder::new().build();
        // What `tun::is_open` does sends nothing, but Windows checks it as if it did
        let nowhere = vec![
            Address::remote().host_v4(*NOWHERE.ip()).build(),
            Port::remote().equal(NOWHERE.port()).build(),
        ];
        let mut rules = vec![
            rule(Permit, &all, vec![loopback]),
            rule(Permit, &v4, nowhere),
        ];
        if !programs.is_empty() {
            let mut ids = Vec::new();
            for program in programs {
                ids.push(Program::new().equal(program)?.build());
            }
            let address = Address::local().host_v4(ADDRESS).build();
            let address6 = Address::local().host_v6(ADDRESS6).build();
            rules.extend([
                rule(Permit, &all, ids),
                rule(Permit, &v4, vec![address]),
                rule(Permit, &v6, vec![address6]),
            ]);
        }
        let login = logins.iter().map(|port| Port::local().equal(*port).build());
        let login = [tcp.clone(), udp.clone()].into_iter().chain(login);
        // How computers find each other and their router
        let neighbours = (133..=137).map(|kind| Icmp::r#type().equal(kind).build());
        let neighbours = [Protocol::icmpv6().build()].into_iter().chain(neighbours);
        let tunnel = Ipv4Addr::from_bits(ADDRESS.to_bits() & !0b11);
        let tunnel6 = Ipv6Addr::from_bits(ADDRESS6.to_bits() & !0b11);
        let names = vec![tcp, udp.clone(), Port::remote().equal(53).build()];
        rules.extend([
            rule(Block, &v4, vec![to_v4((tunnel, 30))]),
            rule(Block, &v6, vec![to_v6((tunnel6, 126))]),
            rule(Permit, &incoming, login.collect()),
            rule(Permit, &v4, ports(68, 67)),
            rule(Permit, &v6, ports(546, 547)),
            rule(Block, &outgoing, names),
            rule(Permit, &v6, neighbours.collect()),
            rule(Permit, &v4, LOCAL.map(to_v4).to_vec()),
            rule(Permit, &v6, LOCAL6.map(to_v6).to_vec()),
            rule(Block, &all, Vec::new()),
        ]);
        Ok(rules)
    }

    /// Remote Desktop, which some move to another port.
    fn desktop_port() -> u16 {
        const KEY: &str =
            r"HKLM\SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations\RDP-Tcp";
        let mut query = Command::new("reg");
        let text = process::run(query.args(["query", KEY, "/v", "PortNumber"]));
        // "PortNumber    REG_DWORD    0xd3d"
        let text = text.unwrap_or_default();
        let hex = text.rsplit("0x").next().unwrap_or_default();
        u16::from_str_radix(hex.trim(), 16).unwrap_or(3389)
    }

    pub fn check() -> Result<()> {
        Ok(())
    }

    pub fn lift() -> Result<()> {
        Ok(())
    }

    /// TUN must not go on without its guard.
    pub fn take_over() -> Result<()> {
        process::job::start()
    }

    pub fn prepare(_command: &mut Command) {}

    /// There is no block without a guard.
    pub fn boot_id() -> Option<String> {
        None
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod platform {
    use super::*;

    const UNSUPPORTED: &str = "The kill switch does not work with TUN on this operating system";

    pub struct Block;

    impl Block {
        pub fn new(_ssh_port: Option<u16>) -> Result<Self> {
            bail!(UNSUPPORTED)
        }

        pub fn close(&mut self) -> Result<()> {
            Ok(())
        }

        pub fn open(&mut self) -> Result<()> {
            Ok(())
        }
    }

    pub fn check() -> Result<()> {
        bail!(UNSUPPORTED)
    }

    pub fn lift() -> Result<()> {
        Ok(())
    }

    pub fn take_over() -> Result<()> {
        Ok(())
    }

    pub fn prepare(_command: &mut Command) {}

    pub fn boot_id() -> Option<String> {
        Some(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn programs_get_out_only_through_an_open_tunnel() {
        let [name, own, tunnel] = match cfg!(target_os = "linux") {
            true => [
                "oifname",
                r#"oifname "lo" accept"#,
                r#"oifname "tun0" accept"#,
            ],
            false => [
                " on ",
                "pass out quick on lo0 all no state",
                "pass out quick on tun0 all no state",
            ],
        };
        let ways = |tunnel| -> Vec<String> {
            let rules = platform::rules(tunnel, None);
            let ways = rules.lines().filter(|l| l.contains(name));
            ways.map(|l| l.trim().to_string()).collect()
        };
        assert_eq!(ways(None), [own]);
        assert_eq!(ways(Some("tun0")), [own, tunnel]);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn logins_from_far_away_stay_possible() {
        assert!(platform::rules(None, None).contains("port { 22, 22 }"));
        assert!(platform::rules(None, Some(2222)).contains("port { 22, 2222 }"));
    }

    /// Has them read, not used.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_understands_the_rules() {
        for tunnel in [None, Some("utun9")] {
            let rules = platform::rules(tunnel, Some(2222));
            let mut pfctl = Command::new("/sbin/pfctl");
            if let Err(e) = feed(pfctl.args(["-n", "-f", "-"]), &rules) {
                // It may want administrator rights even for that
                assert!(e.to_string().contains("Permission denied"), "{e}");
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn everything_is_blocked_after_all_exceptions() {
        use wfp::{ActionType, Layer};
        let program = std::env::current_exe().unwrap();
        for programs in [&[][..], &[program][..]] {
            let rules = platform::rules(programs, &[22, 3389]).unwrap();
            // Windows knows 16 weights
            assert!(rules.len() <= 16, "{}", rules.len());
            let last = rules.last().unwrap();
            assert!(last.conditions.is_empty());
            assert_eq!(last.action, ActionType::Block);
            for layer in [Layer::ConnectV4, Layer::ConnectV6] {
                assert!(last.layers.contains(&layer));
            }
        }
    }

    #[test]
    fn the_guard_tells_whether_tun_is_open() {
        let log = tempfile::NamedTempFile::new().unwrap();
        let after = |text: &str| {
            std::fs::write(log.path(), text).unwrap();
            has_opened(log.path())
        };
        assert_eq!(after("WARN something else\n"), None);
        let failed = format!("FATAL broken\nTUN stopped\n{}\n", FAILED);
        assert_eq!(after(&failed), Some(false));
        assert_eq!(after(&format!("{}\nTUN stopped\n", OPEN)), Some(true));
    }
}
