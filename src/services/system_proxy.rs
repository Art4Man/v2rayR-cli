use anyhow::{bail, Result};
use std::process::Command;

/// Set system proxy (macOS and Linux).
pub fn set_system_proxy(socks_port: u16, http_port: u16) -> Result<()> {
    if cfg!(target_os = "macos") {
        set_macos_proxy(socks_port, http_port)
    } else if cfg!(target_os = "linux") {
        set_linux_proxy(socks_port, http_port)
    } else {
        bail!("System proxy not supported on this platform")
    }
}

/// Unset system proxy.
pub fn unset_system_proxy() -> Result<()> {
    if cfg!(target_os = "macos") {
        unset_macos_proxy()
    } else if cfg!(target_os = "linux") {
        unset_linux_proxy()
    } else {
        bail!("System proxy not supported on this platform")
    }
}

// --- macOS ---

fn get_active_network_service() -> Result<String> {
    let output = Command::new("networksetup")
        .args(["-listallnetworkservices"])
        .output()?;
    let text = String::from_utf8_lossy(&output.stdout);

    // Try common names in order
    for candidate in &["Wi-Fi", "Ethernet", "USB 10/100/1000 LAN"] {
        if text.contains(candidate) {
            return Ok(candidate.to_string());
        }
    }

    // Fall back to first non-asterisk service
    for line in text.lines().skip(1) {
        let line = line.trim();
        if !line.is_empty() && !line.starts_with('*') {
            return Ok(line.to_string());
        }
    }

    bail!("Could not detect active network service")
}

fn set_macos_proxy(socks_port: u16, http_port: u16) -> Result<()> {
    let service = get_active_network_service()?;

    // SOCKS proxy
    Command::new("networksetup")
        .args([
            "-setsocksfirewallproxy",
            &service,
            "127.0.0.1",
            &socks_port.to_string(),
        ])
        .output()?;
    Command::new("networksetup")
        .args(["-setsocksfirewallproxystate", &service, "on"])
        .output()?;

    // HTTP proxy
    Command::new("networksetup")
        .args([
            "-setwebproxy",
            &service,
            "127.0.0.1",
            &http_port.to_string(),
        ])
        .output()?;
    Command::new("networksetup")
        .args(["-setwebproxystate", &service, "on"])
        .output()?;

    // HTTPS proxy
    Command::new("networksetup")
        .args([
            "-setsecurewebproxy",
            &service,
            "127.0.0.1",
            &http_port.to_string(),
        ])
        .output()?;
    Command::new("networksetup")
        .args(["-setsecurewebproxystate", &service, "on"])
        .output()?;

    Ok(())
}

fn unset_macos_proxy() -> Result<()> {
    let service = get_active_network_service()?;

    Command::new("networksetup")
        .args(["-setsocksfirewallproxystate", &service, "off"])
        .output()?;
    Command::new("networksetup")
        .args(["-setwebproxystate", &service, "off"])
        .output()?;
    Command::new("networksetup")
        .args(["-setsecurewebproxystate", &service, "off"])
        .output()?;

    Ok(())
}

// --- Linux ---

fn set_linux_proxy(socks_port: u16, http_port: u16) -> Result<()> {
    // Try GNOME gsettings
    if Command::new("which")
        .arg("gsettings")
        .output()?
        .status
        .success()
    {
        Command::new("gsettings")
            .args(["set", "org.gnome.system.proxy", "mode", "manual"])
            .output()?;
        Command::new("gsettings")
            .args(["set", "org.gnome.system.proxy.socks", "host", "127.0.0.1"])
            .output()?;
        Command::new("gsettings")
            .args([
                "set",
                "org.gnome.system.proxy.socks",
                "port",
                &socks_port.to_string(),
            ])
            .output()?;
        Command::new("gsettings")
            .args(["set", "org.gnome.system.proxy.http", "host", "127.0.0.1"])
            .output()?;
        Command::new("gsettings")
            .args([
                "set",
                "org.gnome.system.proxy.http",
                "port",
                &http_port.to_string(),
            ])
            .output()?;
        Command::new("gsettings")
            .args(["set", "org.gnome.system.proxy.https", "host", "127.0.0.1"])
            .output()?;
        Command::new("gsettings")
            .args([
                "set",
                "org.gnome.system.proxy.https",
                "port",
                &http_port.to_string(),
            ])
            .output()?;
        return Ok(());
    }

    // Fallback: print env vars for user to source
    eprintln!("No supported proxy manager found. Set these environment variables manually:");
    eprintln!("  export http_proxy=http://127.0.0.1:{}", http_port);
    eprintln!("  export https_proxy=http://127.0.0.1:{}", http_port);
    eprintln!("  export all_proxy=socks5://127.0.0.1:{}", socks_port);
    Ok(())
}

fn unset_linux_proxy() -> Result<()> {
    if Command::new("which")
        .arg("gsettings")
        .output()?
        .status
        .success()
    {
        Command::new("gsettings")
            .args(["set", "org.gnome.system.proxy", "mode", "none"])
            .output()?;
        return Ok(());
    }

    eprintln!("Unset these environment variables:");
    eprintln!("  unset http_proxy https_proxy all_proxy");
    Ok(())
}
