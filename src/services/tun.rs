use anyhow::{bail, Context, Result};
use std::process::Command;

/// Enable TUN mode: redirect all system traffic through the transparent proxy.
///
/// On macOS: uses pf (packet filter) to redirect TCP/UDP to the dokodemo-door port.
/// On Linux: uses iptables REDIRECT rules.
///
/// Requires root/sudo privileges.
pub fn enable_tun(tproxy_port: u16, server_ip: &str) -> Result<()> {
    // The address is embedded in firewall rules running as root; reject anything
    // that isn't a plain IP/hostname (e.g. whitespace could inject extra pf rules).
    if !is_safe_address(server_ip) {
        bail!(
            "Refusing to use server address {:?} in firewall rules",
            server_ip
        );
    }
    if cfg!(target_os = "macos") {
        enable_macos_tun(tproxy_port, server_ip)
    } else if cfg!(target_os = "linux") {
        enable_linux_tun(tproxy_port, server_ip)
    } else {
        bail!("TUN mode not supported on this platform")
    }
}

/// Disable TUN mode: restore normal routing.
pub fn disable_tun() -> Result<()> {
    if cfg!(target_os = "macos") {
        disable_macos_tun()
    } else if cfg!(target_os = "linux") {
        disable_linux_tun()
    } else {
        bail!("TUN mode not supported on this platform")
    }
}

fn is_safe_address(addr: &str) -> bool {
    !addr.is_empty()
        && addr
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '_' | '[' | ']'))
}

/// Check if we have the privileges needed for TUN mode.
pub fn check_privileges() -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::geteuid() == 0 }
    }

    #[cfg(windows)]
    {
        false
    }

    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

// --- macOS: pf (packet filter) ---

const PF_ANCHOR: &str = "com.v2rayr";
const PF_RULES_PATH: &str = "/tmp/v2rayr-pf.conf";

fn enable_macos_tun(tproxy_port: u16, server_ip: &str) -> Result<()> {
    // Generate pf rules that redirect all traffic except:
    // - Traffic to the real V2Ray server IP (avoid loop)
    // - Traffic to localhost
    // - Traffic from the proxy itself
    let rules = format!(
        r#"# v2rayR TUN mode rules
rdr pass on lo0 proto tcp from any to any -> 127.0.0.1 port {port}
rdr pass on lo0 proto udp from any to !127.0.0.0/8 -> 127.0.0.1 port {port}
pass out on en0 route-to lo0 proto tcp from any to any no state
pass out on en0 route-to lo0 proto udp from any to any no state
pass out proto tcp from any to {server_ip}
pass out proto udp from any to {server_ip}
pass out proto tcp from any to 127.0.0.0/8
pass out proto udp from any to 127.0.0.0/8
"#,
        port = tproxy_port,
        server_ip = server_ip,
    );

    // Write rules file
    std::fs::write(PF_RULES_PATH, &rules)
        .context("Failed to write pf rules (try running with sudo)")?;

    // Load the anchor rules
    let output = Command::new("pfctl")
        .args(["-a", PF_ANCHOR, "-f", PF_RULES_PATH])
        .output()
        .context("Failed to run pfctl")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("pfctl failed to load rules: {}", stderr);
    }

    // Enable pf
    let _ = Command::new("pfctl").args(["-e"]).output();

    // Set up routing: redirect DNS to prevent leaks
    // Route all traffic through loopback for pf to intercept
    let _ = Command::new("route")
        .args(["add", "-net", "0.0.0.0/1", "127.0.0.1"])
        .output();
    let _ = Command::new("route")
        .args(["add", "-net", "128.0.0.0/1", "127.0.0.1"])
        .output();

    // Exclude the real server IP from being redirected
    let _ = Command::new("route")
        .args(["add", "-host", server_ip, "-interface", "en0"])
        .output();

    Ok(())
}

fn disable_macos_tun() -> Result<()> {
    // Remove pf anchor rules
    let _ = Command::new("pfctl")
        .args(["-a", PF_ANCHOR, "-F", "all"])
        .output();

    // Remove routing rules
    let _ = Command::new("route")
        .args(["delete", "-net", "0.0.0.0/1"])
        .output();
    let _ = Command::new("route")
        .args(["delete", "-net", "128.0.0.0/1"])
        .output();

    // Clean up rules file
    let _ = std::fs::remove_file(PF_RULES_PATH);

    Ok(())
}

// --- Linux: iptables ---

fn enable_linux_tun(tproxy_port: u16, server_ip: &str) -> Result<()> {
    let port = tproxy_port.to_string();

    // Create iptables chain for v2rayr
    let _ = Command::new("iptables")
        .args(["-t", "nat", "-N", "V2RAYR"])
        .output();

    // Exclude server IP, localhost, and private networks
    for exclude in &[
        server_ip,
        "127.0.0.0/8",
        "10.0.0.0/8",
        "172.16.0.0/12",
        "192.168.0.0/16",
    ] {
        Command::new("iptables")
            .args(["-t", "nat", "-A", "V2RAYR", "-d", exclude, "-j", "RETURN"])
            .output()
            .context("Failed to run iptables")?;
    }

    // Redirect TCP traffic
    Command::new("iptables")
        .args([
            "-t",
            "nat",
            "-A",
            "V2RAYR",
            "-p",
            "tcp",
            "-j",
            "REDIRECT",
            "--to-ports",
            &port,
        ])
        .output()
        .context("Failed to add TCP redirect rule")?;

    // Redirect UDP traffic
    Command::new("iptables")
        .args([
            "-t",
            "nat",
            "-A",
            "V2RAYR",
            "-p",
            "udp",
            "-j",
            "REDIRECT",
            "--to-ports",
            &port,
        ])
        .output()
        .context("Failed to add UDP redirect rule")?;

    // Apply to OUTPUT chain
    Command::new("iptables")
        .args(["-t", "nat", "-A", "OUTPUT", "-j", "V2RAYR"])
        .output()
        .context("Failed to apply V2RAYR chain")?;

    Ok(())
}

fn disable_linux_tun() -> Result<()> {
    // Remove from OUTPUT chain
    let _ = Command::new("iptables")
        .args(["-t", "nat", "-D", "OUTPUT", "-j", "V2RAYR"])
        .output();

    // Flush and delete chain
    let _ = Command::new("iptables")
        .args(["-t", "nat", "-F", "V2RAYR"])
        .output();
    let _ = Command::new("iptables")
        .args(["-t", "nat", "-X", "V2RAYR"])
        .output();

    Ok(())
}
