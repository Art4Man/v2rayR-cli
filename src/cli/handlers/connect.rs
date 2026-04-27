use crate::core::manager;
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
        storage::find_server(active_id)?.ok_or_else(|| {
            anyhow::anyhow!("Active server not found. Select one with: v2rayr server select")
        })?
    } else {
        bail!("No server specified and no active server set. Use: v2rayr server select <server>");
    };

    let core_type = profile.effective_core(config.core.default_core);

    // Start core via manager (handles stop + config gen + spawn)
    println!("Connecting to '{}' via {}...", profile.label(), core_type);
    let (_core, pid) = manager::start(&profile, &config, core_type)?;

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

    println!("Connected (PID: {}, Core: {})", pid, core_type);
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

    if manager::get_running_core().is_some() {
        manager::stop()?;
        println!("Disconnected");
    } else {
        println!("Not connected");
    }
    Ok(())
}

pub fn handle_status() -> Result<()> {
    let config = storage::load_config()?;

    if let Some((core_type, pid)) = manager::get_running_core() {
        println!("Status:  Connected");
        println!("Core:    {}", core_type);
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

    let core_type = profile.effective_core(config.core.default_core);

    println!("Reconnecting to '{}' via {}...", profile.label(), core_type);
    let (_core, pid) = manager::start(&profile, &config, core_type)?;
    println!("Connected (PID: {})", pid);

    Ok(())
}

pub fn handle_switch(server: String) -> Result<()> {
    let profile = storage::find_server(&server)?
        .ok_or_else(|| anyhow::anyhow!("Server not found: {}", server))?;

    let config = storage::load_config()?;
    let core_type = profile.effective_core(config.core.default_core);

    println!("Switching to '{}' via {}...", profile.label(), core_type);
    let (_core, pid) = manager::start(&profile, &config, core_type)?;

    // Update active server
    let mut config = config;
    config.general.active_server_id = Some(profile.id.clone());
    storage::save_config(&config)?;

    println!("Connected (PID: {})", pid);
    println!("  SOCKS: 127.0.0.1:{}", config.inbound.socks_port);
    println!("  HTTP:  127.0.0.1:{}", config.inbound.http_port);

    Ok(())
}
