//! Runs `v2rayr connect` when the user logs in or when the computer boots, always as the user.

use anyhow::{bail, Context, Result};
use clap::ValueEnum;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, ValueEnum)]
pub enum Autostart {
    Off,
    Login,
    Boot,
}

impl fmt::Display for Autostart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Off => "off",
            Self::Login => "login",
            Self::Boot => "boot",
        })
    }
}

const BOOT_NEEDS_ADMIN: &str = "Changing the start at boot needs administrator rights";

/// The choice as the operating system has it.
pub use platform::state;

/// May ask for the sudo password, so it must not be called while the TUI owns the terminal.
pub fn set(wanted: Autostart) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid() cannot fail and touches no memory
        if std::fs::metadata(crate::utils::paths::config_dir())?.uid() != unsafe { libc::geteuid() }
        {
            bail!("The configuration belongs to another user. Run this without sudo");
        }
    }
    match wanted {
        Autostart::Off => platform::disable(),
        Autostart::Login => platform::enable_login(&current_exe()?),
        Autostart::Boot => platform::enable_boot(&current_exe()?),
    }
}

fn current_exe() -> Result<String> {
    let exe = crate::utils::process::current_exe()?
        .into_os_string()
        .into_string()
        .map_err(|p| anyhow::anyhow!("The path of v2rayr is not valid UTF-8: {:?}", p))?;
    if exe.contains(char::is_control) {
        bail!("The path of v2rayr contains control characters: {:?}", exe);
    }
    if cfg!(target_os = "linux") && exe.contains(['"', '\\']) {
        bail!("systemd does not run programs with quotes or backslashes in their path");
    }
    Ok(exe)
}

/// What the shell of the user has and a job of the operating system lacks: where the
/// configuration is, and where installed cores are found.
#[cfg(unix)]
fn environment() -> Result<Vec<(&'static str, String)>> {
    let config_dir = crate::utils::paths::config_dir();
    let mut variables = vec![(
        "V2RAYR_CONFIG_DIR",
        config_dir
            .to_str()
            .context("The path of the configuration is not valid UTF-8")?
            .to_string(),
    )];
    for name in ["HOME", "PATH"] {
        variables.extend(std::env::var(name).ok().map(|value| (name, value)));
    }
    if let Some((name, _)) = variables.iter().find(|v| v.1.contains(char::is_control)) {
        bail!("{} contains control characters", name);
    }
    Ok(variables)
}

#[cfg(unix)]
fn remove(path: &std::path::Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| format!("Failed to remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// Runs a command as root. The caller has made sure that sudo has the password.
#[cfg(unix)]
fn sudo(args: &[&str]) -> Result<()> {
    crate::utils::process::run(std::process::Command::new("sudo").arg("--").args(args)).map(|_| ())
}

#[cfg(any(target_os = "macos", windows, test))]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A daemon has a `user` to run as, an agent runs as the one who logs in.
#[cfg(any(target_os = "macos", test))]
fn plist(label: &str, user: Option<&str>, exe: &str, environment: &[(&str, String)]) -> String {
    let user = user.map_or(String::new(), |user| {
        format!(
            "\n    <key>UserName</key><string>{}</string>",
            xml_escape(user)
        )
    });
    let environment: String = environment
        .iter()
        .map(|(name, value)| {
            format!(
                "\n        <key>{}</key><string>{}</string>",
                name,
                xml_escape(value)
            )
        })
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>{label}</string>{user}
    <key>ProgramArguments</key>
    <array><string>{}</string><string>connect</string></array>
    <key>EnvironmentVariables</key>
    <dict>{environment}
    </dict>
    <key>RunAtLoad</key><true/>
    <key>AbandonProcessGroup</key><true/>
</dict>
</plist>
"#,
        xml_escape(exe)
    )
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use crate::services::tun;
    use crate::utils::{paths, process};
    use std::path::PathBuf;
    use std::process::Command;

    const AGENT: &str = "com.v2rayr.cli";

    fn agent() -> Result<PathBuf> {
        Ok(dirs::home_dir()
            .context("No home directory")?
            .join("Library/LaunchAgents")
            .join(format!("{AGENT}.plist")))
    }

    /// The directory is shared by all users of the computer, so each has an own label.
    fn daemon_label() -> String {
        // SAFETY: geteuid() cannot fail and touches no memory
        format!("{AGENT}.boot.{}", unsafe { libc::geteuid() })
    }

    fn daemon() -> String {
        format!("/Library/LaunchDaemons/{}.plist", daemon_label())
    }

    fn remove_daemon() -> Result<()> {
        if state() != Autostart::Boot {
            return Ok(());
        }
        tun::authorize(BOOT_NEEDS_ADMIN)?;
        sudo(&["/bin/rm", "-f", &daemon()])
    }

    /// launchd reads both directories by itself, so nothing has to be started now.
    pub fn enable_login(exe: &str) -> Result<()> {
        let body = plist(AGENT, None, exe, &environment()?);
        remove_daemon()?;
        paths::write_atomic(&agent()?, body.as_bytes())
    }

    pub fn enable_boot(exe: &str) -> Result<()> {
        let user = process::run(Command::new("/usr/bin/id").arg("-un"))?;
        let body = plist(&daemon_label(), Some(&user), exe, &environment()?);
        tun::authorize(BOOT_NEEDS_ADMIN)?;
        // launchd ignores a file that is not owned by root or that others can write to
        const INSTALL: &str =
            r#"umask 022; printf %s "$1" > "$0.new" && chmod 644 "$0.new" && mv -f "$0.new" "$0""#;
        sudo(&["/bin/sh", "-c", INSTALL, &daemon(), &body])?;
        remove(&agent()?)
    }

    pub fn disable() -> Result<()> {
        remove_daemon()?;
        remove(&agent()?)
    }

    pub fn state() -> Autostart {
        if std::path::Path::new(&daemon()).exists() {
            Autostart::Boot
        } else if agent().is_ok_and(|p| p.exists()) {
            Autostart::Login
        } else {
            Autostart::Off
        }
    }
}

/// Says in the unit that lingering has to be turned off with it.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
const OUR_LINGER: &str = "# v2rayr turned on lingering for this user\n";

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn unit(exe: &str, environment: &[(&str, String)], our_linger: bool) -> String {
    // systemd expands % here; $ only in arguments, not in the path of the program
    let quote = |s: &str| {
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
    };
    let exe = quote(exe);
    let environment: String = environment
        .iter()
        .map(|(name, value)| format!("Environment=\"{}={}\"\n", name, quote(value)))
        .collect();
    let note = if our_linger { OUR_LINGER } else { "" };
    format!(
        "{note}[Unit]\nDescription=v2rayR proxy\n\n\
         [Service]\nType=oneshot\nRemainAfterExit=yes\n\
         SuccessExitStatus=4 6\n{environment}\
         ExecStart=\"{exe}\" connect\nExecStop=\"{exe}\" disconnect\n\n\
         [Install]\nWantedBy=default.target\n"
    )
}

/// The same user unit serves both: it starts with the first login, or at boot if the user
/// is lingering.
#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use super::*;
    use crate::services::tun;
    use crate::utils::process::run;
    use std::path::PathBuf;
    use std::process::Command;

    const UNIT: &str = "v2rayr.service";

    fn path() -> Result<PathBuf> {
        Ok(dirs::config_dir()
            .context("No config directory")?
            .join("systemd/user")
            .join(UNIT))
    }

    fn systemctl(args: &[&str]) -> Result<()> {
        run(Command::new("systemctl").arg("--user").args(args))
            .map(|_| ())
            .context("Autostart needs a systemd user session")
    }

    fn uid() -> String {
        // SAFETY: geteuid() cannot fail and touches no memory
        unsafe { libc::geteuid() }.to_string()
    }

    fn lingers() -> bool {
        // Fails for a user who is neither logged in nor lingering
        run(Command::new("loginctl").args(["show-user", &uid(), "--property=Linger"]))
            .is_ok_and(|out| out == "Linger=yes")
    }

    /// Many distributions let users change this for themselves.
    fn set_linger(verb: &str) -> Result<()> {
        let args = ["loginctl", "--no-ask-password", verb, &uid()];
        if run(Command::new(args[0]).args(&args[1..])).is_ok() {
            return Ok(());
        }
        tun::authorize(BOOT_NEEDS_ADMIN)?;
        sudo(&args)
    }

    fn linger_is_ours() -> bool {
        path()
            .and_then(|p| Ok(std::fs::read_to_string(p)?))
            .is_ok_and(|unit| unit.starts_with(OUR_LINGER))
    }

    fn install(exe: &str, our_linger: bool) -> Result<()> {
        let body = unit(exe, &environment()?, our_linger);
        crate::utils::paths::write_atomic(&path()?, body.as_bytes())?;
        let result = systemctl(&["daemon-reload"]).and_then(|_| systemctl(&["enable", UNIT]));
        if result.is_err() {
            remove(&path()?)?;
        }
        result
    }

    pub fn enable_login(exe: &str) -> Result<()> {
        if linger_is_ours() {
            set_linger("disable-linger")?;
        } else if lingers() {
            bail!(
                "Lingering is on for this user, so services start at boot already. \
                 Choose boot, or first run: loginctl disable-linger"
            );
        }
        install(exe, false)
    }

    pub fn enable_boot(exe: &str) -> Result<()> {
        let turn_on = !lingers();
        if turn_on {
            set_linger("enable-linger")?;
        }
        let our_linger = turn_on || linger_is_ours();
        let result = install(exe, our_linger);
        if result.is_err() && our_linger {
            set_linger("disable-linger")?;
        }
        result
    }

    pub fn disable() -> Result<()> {
        if state() == Autostart::Off {
            return Ok(());
        }
        if linger_is_ours() {
            set_linger("disable-linger")?;
        }
        let result = systemctl(&["disable", UNIT]);
        remove(&path()?)?;
        result
    }

    pub fn state() -> Autostart {
        if !path().is_ok_and(|p| p.exists()) {
            Autostart::Off
        } else if lingers() {
            Autostart::Boot
        } else {
            Autostart::Login
        }
    }
}

/// S4U runs the task as the user without storing the password. The priority is the normal
/// one, tasks get a lower one by default and the core would inherit it.
#[cfg(any(windows, test))]
fn task(sid: &str, exe: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers><BootTrigger><Enabled>true</Enabled></BootTrigger></Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{}</UserId>
      <LogonType>S4U</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec><Command>"{}"</Command><Arguments>connect</Arguments></Exec>
  </Actions>
</Task>
"#,
        xml_escape(sid),
        xml_escape(exe)
    )
}

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::services::tun;
    use crate::utils::paths;
    use crate::utils::process::run;
    use std::process::Command;

    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "v2rayR";

    /// Tasks are shared by all users of the computer, so each has an own name.
    fn task_name() -> String {
        let user = std::env::var("USERNAME").unwrap_or_default();
        format!("{NAME} {user}")
    }

    fn sid() -> Result<String> {
        // "computer\user","S-1-5-21-..."
        let user = run(Command::new("whoami").args(["/user", "/fo", "csv", "/nh"]))?;
        user.trim_end_matches('"')
            .rsplit('"')
            .next()
            .filter(|sid| sid.starts_with("S-1-"))
            .map(str::to_string)
            .context("Cannot find out the ID of the current user")
    }

    /// Neither the task nor the Run key can carry a variable that only this terminal has.
    fn check_config_dir() -> Result<()> {
        const NAME: &str = "V2RAYR_CONFIG_DIR";
        const KEYS: [&str; 2] = [
            r"HKCU\Environment",
            r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ];
        let stored =
            |key: &&str| run(Command::new("reg").args(["query", *key, "/v", NAME])).is_ok();
        if std::env::var_os(NAME).is_some() && !KEYS.iter().any(stored) {
            bail!("{NAME} is only set in this terminal. Store it first with: setx {NAME} <path>");
        }
        Ok(())
    }

    fn has_task() -> bool {
        run(Command::new("schtasks").args(["/Query", "/TN", &task_name()])).is_ok()
    }

    fn has_run_key() -> bool {
        run(Command::new("reg").args(["query", KEY, "/v", NAME])).is_ok()
    }

    fn remove_task() -> Result<()> {
        if !has_task() {
            return Ok(());
        }
        tun::authorize(BOOT_NEEDS_ADMIN)?;
        run(Command::new("schtasks").args(["/Delete", "/TN", &task_name(), "/F"])).map(|_| ())
    }

    fn remove_run_key() -> Result<()> {
        if !has_run_key() {
            return Ok(());
        }
        run(Command::new("reg").args(["delete", KEY, "/v", NAME, "/f"])).map(|_| ())
    }

    pub fn enable_login(exe: &str) -> Result<()> {
        check_config_dir()?;
        remove_task()?;
        let command = format!("\"{}\" connect", exe);
        run(Command::new("reg")
            .args(["add", KEY, "/v", NAME, "/t", "REG_SZ", "/d", &command, "/f"]))
        .map(|_| ())
    }

    pub fn enable_boot(exe: &str) -> Result<()> {
        check_config_dir()?;
        tun::authorize(BOOT_NEEDS_ADMIN)?;
        // schtasks wants the encoding that Task Scheduler itself exports
        let xml: Vec<u8> = format!("\u{feff}{}", task(&sid()?, exe))
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let file = paths::config_dir().join("autostart.xml");
        paths::write_atomic(&file, &xml)?;
        let result = run(Command::new("schtasks")
            .args(["/Create", "/TN", &task_name(), "/F", "/XML"])
            .arg(&file));
        let _ = std::fs::remove_file(&file);
        result?;
        remove_run_key()
    }

    pub fn disable() -> Result<()> {
        remove_task()?;
        remove_run_key()
    }

    pub fn state() -> Autostart {
        if has_task() {
            Autostart::Boot
        } else if has_run_key() {
            Autostart::Login
        } else {
            Autostart::Off
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r#"/a b/$x/100%/"q"/<&>/v2rayr"#;

    #[test]
    fn names_are_read_back() {
        for state in Autostart::value_variants() {
            assert_eq!(
                Autostart::from_str(&state.to_string(), false).as_ref(),
                Ok(state)
            );
        }
    }

    #[test]
    fn a_daemon_runs_as_the_user() {
        let environment = [("HOME", "/Users/a&b".to_string())];
        let daemon = plist("x.501", Some("a&b"), EXE, &environment);
        assert!(daemon.contains("<key>UserName</key><string>a&amp;b</string>"));
        assert!(daemon.contains("<key>HOME</key><string>/Users/a&amp;b</string>"));
        assert!(daemon.contains(r#"/"q"/&lt;&amp;&gt;/v2rayr</string><string>connect</string>"#));
        let agent = plist("x", None, EXE, &environment);
        assert!(!agent.contains("UserName"));

        #[cfg(target_os = "macos")]
        for text in [daemon, agent] {
            let file = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(file.path(), text).unwrap();
            crate::utils::process::run(
                std::process::Command::new("plutil")
                    .arg("-lint")
                    .arg(file.path()),
            )
            .unwrap();
        }
    }

    #[test]
    fn a_unit_quotes_paths_and_remembers_lingering() {
        let environment = [("PATH", r#"/$x:/100%:/"q""#.to_string())];
        let text = unit("/a b/$x/100%/v2rayr", &environment, true);
        assert!(text.contains(r#"ExecStart="/a b/$x/100%%/v2rayr" connect"#));
        assert!(text.contains(r#"Environment="PATH=/$x:/100%%:/\"q\"""#));
        assert!(text.starts_with(OUR_LINGER));
        assert!(unit(EXE, &environment, false).starts_with("[Unit]"));
    }

    #[test]
    fn a_task_starts_at_boot_without_a_password() {
        let text = task("S-1-5-21-1", r"C:\a & b\v2rayr.exe");
        assert!(text.contains("<BootTrigger>"));
        assert!(text.contains("<UserId>S-1-5-21-1</UserId>"));
        assert!(text.contains("<LogonType>S4U</LogonType>"));
        assert!(text.contains(r#"<Command>"C:\a &amp; b\v2rayr.exe"</Command>"#));
    }
}
