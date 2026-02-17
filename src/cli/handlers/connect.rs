use crate::core::{config_gen, process};
use crate::services::{storage, system_proxy, tun};
use anyhow::{bail, Result};

pub fn handle_connect(
    server: Option<String>,
    socks_port: Option<u16>,
    http_port: Option<u16>,
    allow_lan: bool,
    set_system_proxy: bool,
) -> Result<()> {
    let mut config = storage::load_config()?;

    // Override ports if specified
    if let Some(port) = socks_port {
        config.inbound.socks_port = port;
    }
    if let Some(port) = http_port {
        config.inbound.http_port = port;
    }
    if allow_lan {
        config.inbound.allow_lan = true;
    }

    // Find server
    let profile = if let Some(query) = server {
        storage::find_server(&query)?
            .ok_or_else(|| anyhow::anyhow!("Server not found: {}", query))?
    } else if let Some(ref active_id) = config.general.active_server_id {
        storage::find_server(active_id)?
            .ok_or_else(|| anyhow::anyhow!("Active server not found. Select one with: v2rayr server select"))?
    } else {
        bail!("No server specified and no active server set. Use: v2rayr server select <server>");
    };

    // Generate config
    let config_path = config_gen::generate_and_write(&profile, &config)?;

    // Find xray binary
    let xray_bin = process::find_xray_binary(config.core.xray_path.as_deref())?;

    // Stop existing if running
    if process::get_running_pid().is_some() {
        println!("Stopping existing connection...");
        process::stop_background()?;
    }

    // Start xray
    println!("Connecting to '{}'...", profile.label());
    let pid = process::start_background(&config_path, &xray_bin)?;

    // Set system proxy if requested
    if set_system_proxy {
        system_proxy::set_system_proxy(config.inbound.socks_port, config.inbound.http_port)?;
        println!("System proxy enabled");
    }

    // Enable TUN mode if configured
    if config.general.tun_mode {
        if !tun::check_privileges() {
            eprintln!("Warning: TUN mode requires root privileges. Run with sudo.");
        } else {
            let tproxy_port = config.inbound.socks_port.wrapping_add(100);
            match tun::enable_tun(tproxy_port, &profile.address) {
                Ok(()) => println!("TUN mode enabled (all traffic routed through proxy)"),
                Err(e) => eprintln!("Warning: TUN setup failed: {}", e),
            }
        }
    }

    println!("Connected (PID: {})", pid);
    println!("  SOCKS: 127.0.0.1:{}", config.inbound.socks_port);
    println!("  HTTP:  127.0.0.1:{}", config.inbound.http_port);
    if config.general.tun_mode {
        println!("  TUN:   enabled");
    }

    // Update active server in saved config (don't persist port overrides)
    let mut saved_config = storage::load_config()?;
    saved_config.general.active_server_id = Some(profile.id.clone());
    if set_system_proxy {
        saved_config.general.system_proxy_enabled = true;
    }
    storage::save_config(&saved_config)?;

    Ok(())
}

pub fn handle_disconnect() -> Result<()> {
    let config = storage::load_config()?;

    // Disable TUN mode if it was enabled
    if config.general.tun_mode {
        if tun::check_privileges() {
            let _ = tun::disable_tun();
            println!("TUN mode disabled");
        }
    }

    // Unset system proxy if it was enabled
    if config.general.system_proxy_enabled {
        system_proxy::unset_system_proxy()?;
        let mut config = config;
        config.general.system_proxy_enabled = false;
        storage::save_config(&config)?;
        println!("System proxy disabled");
    }

    if process::get_running_pid().is_some() {
        process::stop_background()?;
        println!("Disconnected");
    } else {
        println!("Not connected");
    }
    Ok(())
}

pub fn handle_status() -> Result<()> {
    let status = process::get_status();
    let config = storage::load_config()?;

    if status.running {
        let pid = status.pid.unwrap();
        println!("Status:  Connected");
        println!("PID:     {}", pid);
        println!("SOCKS:   127.0.0.1:{}", config.inbound.socks_port);
        println!("HTTP:    127.0.0.1:{}", config.inbound.http_port);

        if let Some(ref active_id) = config.general.active_server_id {
            if let Ok(Some(server)) = storage::find_server(active_id) {
                println!("Server:  {}", server.label());
            }
        }
    } else {
        println!("Status:  Disconnected");
    }

    Ok(())
}

pub fn handle_reconnect() -> Result<()> {
    let config = storage::load_config()?;
    let active_id = config
        .general
        .active_server_id
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("No active server to reconnect to"))?;

    let profile = storage::find_server(active_id)?
        .ok_or_else(|| anyhow::anyhow!("Active server not found"))?;

    // Stop if running
    if process::get_running_pid().is_some() {
        process::stop_background()?;
    }

    // Regenerate and restart
    let config_path = config_gen::generate_and_write(&profile, &config)?;
    let xray_bin = process::find_xray_binary(config.core.xray_path.as_deref())?;

    println!("Reconnecting to '{}'...", profile.label());
    let pid = process::start_background(&config_path, &xray_bin)?;
    println!("Connected (PID: {})", pid);

    Ok(())
}

pub fn handle_switch(server: String) -> Result<()> {
    let profile = storage::find_server(&server)?
        .ok_or_else(|| anyhow::anyhow!("Server not found: {}", server))?;

    let config = storage::load_config()?;

    // Stop if running
    if process::get_running_pid().is_some() {
        process::stop_background()?;
    }

    // Generate and start
    let config_path = config_gen::generate_and_write(&profile, &config)?;
    let xray_bin = process::find_xray_binary(config.core.xray_path.as_deref())?;

    println!("Switching to '{}'...", profile.label());
    let pid = process::start_background(&config_path, &xray_bin)?;

    // Update active server
    let mut config = config;
    config.general.active_server_id = Some(profile.id.clone());
    storage::save_config(&config)?;

    println!("Connected (PID: {})", pid);
    println!("  SOCKS: 127.0.0.1:{}", config.inbound.socks_port);
    println!("  HTTP:  127.0.0.1:{}", config.inbound.http_port);

    Ok(())
}
