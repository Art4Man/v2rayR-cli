use crate::services::storage;
use crate::utils::paths;
use crate::utils::process::run;
use anyhow::{Context, Result};
use std::path::PathBuf;
use std::process::Command;

/// Marker text while it is unknown whether the system proxy was really set.
const UNSURE: &[u8] = b"unsure";

/// Present while the system proxy may point at us, so it can be undone even after a crash.
fn marker() -> PathBuf {
    paths::config_dir().join("system_proxy.active")
}

pub fn enable(socks_port: u16, http_port: u16) -> Result<()> {
    paths::write_atomic(&marker(), UNSURE)?;
    if let Err(e) = platform::enable(socks_port, http_port) {
        let _ = disable();
        return Err(e);
    }
    paths::write_atomic(&marker(), b"")
}

/// Changes it while connected, and remembers the choice for the next connection.
pub fn switch(on: bool, socks_port: u16, http_port: u16) -> Result<()> {
    let result = match on {
        true => enable(socks_port, http_port),
        false => disable_if_ours().map(|_| ()),
    };
    storage::modify_config(|c| {
        c.general.system_proxy_enabled = on && result.is_ok();
        Ok(())
    })?;
    result
}

pub fn disable() -> Result<()> {
    platform::disable()?;
    match std::fs::remove_file(marker()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).context("Failed to clear the system proxy marker")
        }
        _ => Ok(()),
    }
}

pub fn is_active() -> bool {
    std::fs::read(marker()).is_ok_and(|text| text != UNSURE)
}

/// Whether there may be something to clear.
pub fn left_traces() -> bool {
    marker().exists()
}

/// Clears the system proxy only if this program set it.
pub fn disable_if_ours() -> Result<bool> {
    if !left_traces() {
        return Ok(false);
    }
    disable().map(|_| true)
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use anyhow::bail;

    /// Every enabled service, so switching between Wi-Fi and Ethernet keeps working.
    fn services() -> Result<Vec<String>> {
        let list = run(Command::new("networksetup").arg("-listallnetworkservices"))?;
        let services: Vec<String> = list
            .lines()
            .skip(1)
            .filter(|l| !l.is_empty() && !l.starts_with('*'))
            .map(str::to_string)
            .collect();
        if services.is_empty() {
            bail!("No active network service found");
        }
        Ok(services)
    }

    fn networksetup(args: &[&str]) -> Result<()> {
        let output = run(Command::new("networksetup").args(args))?;
        // Some failures are only reported on stdout
        if output.contains("** Error") {
            bail!("{}", output);
        }
        Ok(())
    }

    pub fn enable(socks_port: u16, http_port: u16) -> Result<()> {
        let (socks, http) = (socks_port.to_string(), http_port.to_string());
        for service in services()? {
            networksetup(&["-setwebproxy", &service, "127.0.0.1", &http])?;
            networksetup(&["-setsecurewebproxy", &service, "127.0.0.1", &http])?;
            networksetup(&["-setsocksfirewallproxy", &service, "127.0.0.1", &socks])?;
        }
        Ok(())
    }

    pub fn disable() -> Result<()> {
        for service in services()? {
            networksetup(&["-setwebproxystate", &service, "off"])?;
            networksetup(&["-setsecurewebproxystate", &service, "off"])?;
            networksetup(&["-setsocksfirewallproxystate", &service, "off"])?;
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use anyhow::bail;

    fn is_kde() -> bool {
        std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_uppercase().contains("KDE"))
    }

    fn gsettings(schema: &str, key: &str, value: &str) -> Result<()> {
        let schema = format!("org.gnome.system.proxy{}", schema);
        run(Command::new("gsettings").args(["set", &schema, key, value])).map(|_| ())
    }

    fn kde(settings: &[(&str, String)]) -> Result<()> {
        let tool = ["kwriteconfig6", "kwriteconfig5"]
            .into_iter()
            .find(|t| Command::new(t).arg("--help").output().is_ok())
            .context("kwriteconfig was not found")?;
        for (key, value) in settings {
            run(Command::new(tool).args([
                "--file",
                "kioslaverc",
                "--group",
                "Proxy Settings",
                "--key",
                key,
                value,
            ]))?;
        }
        // Running applications pick the change up from this signal; without it they need a restart
        let _ = Command::new("dbus-send")
            .args([
                "--type=signal",
                "/KIO/Scheduler",
                "org.kde.KIO.Scheduler.reparseSlaveConfiguration",
                "string:",
            ])
            .output();
        Ok(())
    }

    pub fn enable(socks_port: u16, http_port: u16) -> Result<()> {
        if is_kde() {
            return kde(&[
                ("httpProxy", format!("http://127.0.0.1 {}", http_port)),
                ("httpsProxy", format!("http://127.0.0.1 {}", http_port)),
                ("socksProxy", format!("socks://127.0.0.1 {}", socks_port)),
                ("ProxyType", "1".into()),
            ]);
        }
        let http = http_port.to_string();
        let gnome = || -> Result<()> {
            for (schema, port) in [
                (".http", &http),
                (".https", &http),
                (".socks", &socks_port.to_string()),
            ] {
                gsettings(schema, "host", "127.0.0.1")?;
                gsettings(schema, "port", port)?;
            }
            gsettings("", "mode", "manual")
        };
        if let Err(e) = gnome() {
            bail!(
                "no supported desktop ({:#}). For terminal programs run:\n  \
                 export http_proxy=http://127.0.0.1:{} https_proxy=http://127.0.0.1:{} \
                 all_proxy=socks5h://127.0.0.1:{}",
                e,
                http_port,
                http_port,
                socks_port
            );
        }
        Ok(())
    }

    pub fn disable() -> Result<()> {
        if is_kde() {
            return kde(&[("ProxyType", "0".into())]);
        }
        gsettings("", "mode", "none")
    }
}

#[cfg(windows)]
mod platform {
    use super::*;

    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    const BYPASS: &str = "localhost;127.*;10.*;172.16.*;172.17.*;172.18.*;172.19.*;172.20.*;\
        172.21.*;172.22.*;172.23.*;172.24.*;172.25.*;172.26.*;172.27.*;172.28.*;172.29.*;\
        172.30.*;172.31.*;192.168.*;<local>";

    #[link(name = "wininet")]
    extern "system" {
        fn InternetSetOptionW(
            internet: *mut std::ffi::c_void,
            option: u32,
            buffer: *mut std::ffi::c_void,
            length: u32,
        ) -> i32;
    }

    fn set(name: &str, kind: &str, value: &str) -> Result<()> {
        run(Command::new("reg").args(["add", KEY, "/v", name, "/t", kind, "/d", value, "/f"]))
            .map(|_| ())
    }

    /// Tells running programs to reload the proxy settings.
    fn refresh() {
        const SETTINGS_CHANGED: u32 = 39;
        const REFRESH: u32 = 37;
        for option in [SETTINGS_CHANGED, REFRESH] {
            // SAFETY: both options take no handle and no buffer
            unsafe {
                InternetSetOptionW(std::ptr::null_mut(), option, std::ptr::null_mut(), 0);
            }
        }
    }

    pub fn enable(_socks_port: u16, http_port: u16) -> Result<()> {
        set("ProxyServer", "REG_SZ", &format!("127.0.0.1:{}", http_port))?;
        set("ProxyOverride", "REG_SZ", BYPASS)?;
        set("ProxyEnable", "REG_DWORD", "1")?;
        refresh();
        Ok(())
    }

    pub fn disable() -> Result<()> {
        set("ProxyEnable", "REG_DWORD", "0")?;
        refresh();
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    use super::*;

    pub fn enable(_socks_port: u16, _http_port: u16) -> Result<()> {
        anyhow::bail!("not supported on this operating system")
    }

    pub fn disable() -> Result<()> {
        Ok(())
    }
}
