use crate::cli::app::Toggle;
use crate::cli::output;
use crate::core::manager;
use crate::models::app_config::{AppConfig, OutputFormat};
use crate::models::profile::ProfileItem;
use crate::services::{autostart, storage, system_proxy, tun};
use anyhow::{bail, Context, Result};

pub fn handle_connect(
    server: Option<String>,
    socks_port: Option<u16>,
    http_port: Option<u16>,
    allow_lan: bool,
    set_system_proxy: bool,
) -> Result<()> {
    let mut config = storage::load_config()?;
    let profile = match server {
        Some(query) => find(&query)?,
        None => active_server(&config)?,
    };

    // These apply to this connection only
    if let Some(port) = socks_port {
        config.inbound.socks_port = port;
    }
    if let Some(port) = http_port {
        config.inbound.http_port = port;
    }
    config.inbound.allow_lan |= allow_lan;
    config.general.system_proxy_enabled |= set_system_proxy;
    config.validate()?;

    connect(&profile, &config)?;

    if set_system_proxy {
        storage::modify_config(|c| {
            c.general.system_proxy_enabled = true;
            Ok(())
        })?;
    }
    Ok(())
}

pub fn handle_reconnect() -> Result<()> {
    let config = storage::load_config()?;
    connect(&active_server(&config)?, &config)
}

pub fn handle_switch(server: String) -> Result<()> {
    connect(&find(&server)?, &storage::load_config()?)
}

pub fn handle_disconnect() -> Result<()> {
    if manager::disconnect()? {
        println!("Disconnected");
    } else {
        println!("Not connected");
    }
    Ok(())
}

pub fn handle_status(format: &OutputFormat) -> Result<()> {
    manager::cleanup_after_crash();
    let config = storage::load_config()?;
    let running = manager::get_running_core();
    let server = match &config.general.active_server_id {
        Some(id) => storage::find_server(id)?,
        None => None,
    };

    if matches!(format, OutputFormat::Json) {
        output::print_json(&serde_json::json!({
            "connected": running.is_some(),
            "core": running.map(|r| r.0),
            "pid": running.map(|r| r.1),
            "server": server.map(|s| s.label()),
            "socks_port": config.inbound.socks_port,
            "http_port": config.inbound.http_port,
            "system_proxy": system_proxy::is_active(),
            "tun": tun::is_running(),
        }));
        return Ok(());
    }

    let Some((core, pid)) = running else {
        println!("Status:  Disconnected");
        return Ok(());
    };
    println!("Status:  Connected");
    println!("Core:    {}", core);
    println!("PID:     {}", pid);
    println!("SOCKS:   127.0.0.1:{}", config.inbound.socks_port);
    println!("HTTP:    127.0.0.1:{}", config.inbound.http_port);
    println!("Proxy:   {}", on_off(system_proxy::is_active()));
    println!("TUN:     {}", on_off(tun::is_running()));
    if let Some(server) = server {
        println!("Server:  {}", server.label());
    }
    Ok(())
}

/// The setting is remembered and applied again on every connect.
pub fn handle_proxy(action: Toggle) -> Result<()> {
    let wanted = match action {
        Toggle::On => true,
        Toggle::Off => false,
        Toggle::Status => {
            println!("System proxy: {}", on_off(system_proxy::is_active()));
            return Ok(());
        }
    };
    let config = storage::modify_config(|c| {
        c.general.system_proxy_enabled = wanted;
        Ok(c.clone())
    })?;
    if !wanted {
        system_proxy::disable_if_ours()?;
        println!("System proxy: off");
    } else if manager::get_running_core().is_some() {
        system_proxy::enable(config.inbound.socks_port, config.inbound.http_port)?;
        println!("System proxy: on");
    } else {
        println!("The system proxy will be set when you connect");
    }
    Ok(())
}

pub fn handle_autostart(action: Toggle) -> Result<()> {
    match action {
        Toggle::On => {
            let config = storage::load_config()?;
            active_server(&config)?;
            autostart::enable()?;
            if config.general.tun_mode {
                eprintln!(
                    "Warning: TUN mode asks for administrator rights, which is not possible at \
                     login. Turn it off for autostart: v2rayr config set general.tun_mode false"
                );
            }
        }
        Toggle::Off => autostart::disable()?,
        Toggle::Status => {}
    }
    println!("Autostart: {}", on_off(autostart::is_enabled()));
    Ok(())
}

fn connect(profile: &ProfileItem, config: &AppConfig) -> Result<()> {
    println!("Connecting to '{}'...", profile.label());
    let session = manager::connect(profile, config)?;
    storage::modify_config(|c| {
        c.general.active_server_id = Some(profile.id.clone());
        Ok(())
    })?;

    println!("Connected (PID: {}, Core: {})", session.pid, session.core);
    println!("  SOCKS: 127.0.0.1:{}", config.inbound.socks_port);
    println!("  HTTP:  127.0.0.1:{}", config.inbound.http_port);
    if system_proxy::is_active() {
        println!("  System proxy: on");
    }
    if config.general.tun_mode {
        println!("  TUN:   on");
    }
    for warning in session.warnings {
        eprintln!("Warning: {}", warning);
    }
    Ok(())
}

fn find(query: &str) -> Result<ProfileItem> {
    storage::find_server(query)?.with_context(|| format!("Server not found: {}", query))
}

fn active_server(config: &AppConfig) -> Result<ProfileItem> {
    let Some(id) = &config.general.active_server_id else {
        bail!("No server specified and no active server set. Use: v2rayr server select <server>");
    };
    storage::find_server(id)?
        .context("The active server no longer exists. Select one with: v2rayr server select")
}

fn on_off(value: bool) -> &'static str {
    if value {
        "on"
    } else {
        "off"
    }
}
