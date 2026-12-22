//! Runs `v2rayr connect` when the user logs in.

use anyhow::{Context, Result};
#[cfg(unix)]
use std::path::Path;

fn current_exe() -> Result<String> {
    let exe = std::env::current_exe().context("Cannot locate the v2rayr binary")?;
    exe.into_os_string()
        .into_string()
        .map_err(|p| anyhow::anyhow!("The path of v2rayr is not valid UTF-8: {:?}", p))
}

pub fn enable() -> Result<()> {
    platform::enable(&current_exe()?)
}

pub use platform::{disable, is_enabled};

#[cfg(unix)]
fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| format!("Failed to remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::path::PathBuf;

    fn plist() -> Result<PathBuf> {
        Ok(dirs::home_dir()
            .context("No home directory")?
            .join("Library/LaunchAgents/com.v2rayr.cli.plist"))
    }

    fn xml_escape(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    /// launchd loads agents from this directory at login, so nothing has to be started now.
    pub fn enable(exe: &str) -> Result<()> {
        let body = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>com.v2rayr.cli</string>
    <key>ProgramArguments</key>
    <array><string>{}</string><string>connect</string></array>
    <key>RunAtLoad</key><true/>
    <key>AbandonProcessGroup</key><true/>
</dict>
</plist>
"#,
            xml_escape(exe)
        );
        crate::utils::paths::write_atomic(&plist()?, body.as_bytes())
    }

    pub fn disable() -> Result<()> {
        remove(&plist()?)
    }

    pub fn is_enabled() -> bool {
        plist().is_ok_and(|p| p.exists())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use super::*;
    use crate::utils::process::run;
    use std::path::PathBuf;
    use std::process::Command;

    const UNIT: &str = "v2rayr.service";

    fn unit() -> Result<PathBuf> {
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

    pub fn enable(exe: &str) -> Result<()> {
        // systemd expands % and $ inside ExecStart and allows quoted paths
        let exe = exe
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$");
        let body = format!(
            "[Unit]\nDescription=v2rayR proxy\nAfter=network-online.target\n\n\
             [Service]\nType=oneshot\nRemainAfterExit=yes\n\
             ExecStart=\"{exe}\" connect\nExecStop=\"{exe}\" disconnect\n\n\
             [Install]\nWantedBy=default.target\n"
        );
        crate::utils::paths::write_atomic(&unit()?, body.as_bytes())?;
        let result = systemctl(&["daemon-reload"]).and_then(|_| systemctl(&["enable", UNIT]));
        if result.is_err() {
            remove(&unit()?)?;
        }
        result
    }

    pub fn disable() -> Result<()> {
        if !is_enabled() {
            return Ok(());
        }
        let result = systemctl(&["disable", UNIT]);
        remove(&unit()?)?;
        result
    }

    pub fn is_enabled() -> bool {
        unit().is_ok_and(|p| p.exists())
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::utils::process::run;
    use std::process::Command;

    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "v2rayR";

    pub fn enable(exe: &str) -> Result<()> {
        let command = format!("\"{}\" connect", exe);
        run(Command::new("reg")
            .args(["add", KEY, "/v", NAME, "/t", "REG_SZ", "/d", &command, "/f"]))
        .map(|_| ())
    }

    pub fn disable() -> Result<()> {
        if !is_enabled() {
            return Ok(());
        }
        run(Command::new("reg").args(["delete", KEY, "/v", NAME, "/f"])).map(|_| ())
    }

    pub fn is_enabled() -> bool {
        run(Command::new("reg").args(["query", KEY, "/v", NAME])).is_ok()
    }
}
