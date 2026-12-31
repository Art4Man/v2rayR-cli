//! Keeps programs from going past TUN, also while it is down.
//!
//! `v2rayr guard` runs with administrator rights. It has the system block whatever does not go
//! through the tunnel, and starts TUN again when that stops. The block outlives the guard, so
//! that nothing gets out during a reconnect or after a crash. `lift` removes it, and so does a
//! restart of the computer. On Windows it ends with the guard, because it would survive there.

use crate::services::tun;
use crate::utils::{paths, process};
use anyhow::{bail, Context, Result};
use platform::Block;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use tokio::process::Child;
use tokio::time::{sleep, timeout};

/// By this the block knows what sing-box itself sends: a mark on Linux, a group on macOS
pub const MARK: u32 = 0x7632;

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
    std::fs::read_to_string(marker()).is_ok_and(|id| id == platform::boot_id())
}

/// Fails when this computer lacks something for the block.
pub fn check() -> Result<()> {
    platform::check()
}

/// The guard as a command. With `stay` it goes on when TUN does not start at once, because
/// there already was a connection to protect.
pub fn guard(singbox: &Path, config: &Path, stay: bool) -> Result<Command> {
    paths::write_atomic(&marker(), platform::boot_id().as_bytes())?;
    let mut command = tun::as_admin(&process::current_exe()?);
    command.arg("guard").arg("--singbox").arg(singbox);
    command.arg("--config").arg(config);
    // Whoever is logged in from far away must not be cut off
    let login = std::env::var("SSH_CONNECTION").unwrap_or_default();
    if let Some(port) = login.split(' ').nth(3) {
        command.args(["--ssh-port", port]);
    }
    if stay {
        command.arg("--stay");
    }
    Ok(command)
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
    let mut block = Block::new(singbox, ssh_port)?;
    block.close()?;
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
    #[cfg(unix)]
    if let Some(pid) = tun.id().and_then(|pid| libc::pid_t::try_from(pid).ok()) {
        // SAFETY: kill() has no memory-safety requirements, and the child was not waited for yet
        unsafe { libc::kill(pid, libc::SIGTERM) };
        let _ = timeout(Duration::from_secs(2), tun.wait()).await;
    }
    let _ = tun.kill().await;
}

/// Runs a command that reads its rules from the input.
#[cfg(target_os = "linux")]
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
        bail!("Failed to block the internet. {}: {}", program, text);
    }
    Ok(text)
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use crate::services::tun::{ADDRESS, ADDRESS6};

    /// Local networks, where the internet is not. Broadcast and multicast stay in them, too.
    const LOCAL: &str = "10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 169.254.0.0/16, \
                         224.0.0.0/4, 255.255.255.255";
    const LOCAL6: &str = "fe80::/10, fc00::/7, ff00::/8";

    /// A table of its own, so that the rules of firewalls stay as they are.
    pub struct Block {
        nft: PathBuf,
        ssh_port: Option<u16>,
    }

    impl Block {
        pub fn new(_singbox: &Path, ssh_port: Option<u16>) -> Result<Self> {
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
        ip daddr {{ {LOCAL} }} accept
        ip6 daddr {{ {LOCAL6} }} accept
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

    pub fn boot_id() -> String {
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default()
    }
}

#[cfg(not(any(target_os = "linux")))]
mod platform {
    use super::*;

    const UNSUPPORTED: &str = "The kill switch does not work with TUN on this operating system";

    pub struct Block;

    impl Block {
        pub fn new(_singbox: &Path, _ssh_port: Option<u16>) -> Result<Self> {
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

    pub fn prepare(_command: &mut Command) {}

    pub fn boot_id() -> String {
        String::new()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn programs_get_out_only_through_an_open_tunnel() {
        let ways = |tunnel| -> Vec<String> {
            let rules = platform::rules(tunnel, None);
            let ways = rules.lines().filter(|l| l.contains("oifname"));
            ways.map(|l| l.trim().to_string()).collect()
        };
        assert_eq!(ways(None), [r#"oifname "lo" accept"#]);
        assert_eq!(
            ways(Some("tun0")),
            [r#"oifname "lo" accept"#, r#"oifname "tun0" accept"#]
        );
    }

    #[test]
    fn logins_from_far_away_stay_possible() {
        assert!(platform::rules(None, None).contains("tcp sport { 22, 22 }"));
        assert!(platform::rules(None, Some(2222)).contains("tcp sport { 22, 2222 }"));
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
