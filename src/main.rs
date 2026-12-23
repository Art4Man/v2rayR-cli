mod cli;
mod core;
mod models;
mod services;
mod tui;
mod utils;

use clap::{CommandFactory, Parser};
use cli::app::{Cli, Commands};
use std::io::IsTerminal;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let result = run(cli).await;
    if let Err(e) = &result {
        services::app_logger::error("command", &format!("{:#}", e));
    }
    result
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    utils::paths::init()?;
    if let Err(e) = services::core_updater::install_bundled() {
        eprintln!("Warning: the bundled cores were not installed: {:#}", e);
    }
    if let Ok(config) = services::storage::load_config() {
        services::app_logger::set_enabled(config.logging.app_log);
    }

    let command = match cli.command {
        Some(command) => command,
        None if std::io::stdout().is_terminal() && std::io::stdin().is_terminal() => Commands::Tui,
        None => return Ok(Cli::command().print_help()?),
    };
    match command {
        Commands::Server { command } => {
            cli::handlers::server::handle(command, &cli.output).await?;
        }

        Commands::Sub { command } => {
            cli::handlers::sub::handle(command, &cli.output).await?;
        }

        Commands::Connect {
            server,
            fastest,
            sub,
            socks_port,
            http_port,
            allow_lan,
            system_proxy,
            follow,
        } => {
            let server = match fastest {
                true => Some(cli::handlers::connect::find_fastest(sub).await?),
                false => server,
            };
            cli::handlers::connect::handle_connect(
                server,
                socks_port,
                http_port,
                allow_lan,
                system_proxy,
            )
            .await?;
            if follow {
                cli::handlers::connect::follow().await?;
            }
        }

        Commands::Disconnect => {
            cli::handlers::connect::handle_disconnect()?;
        }

        Commands::Status { watch: true } => {
            cli::handlers::connect::handle_watch().await?;
        }

        Commands::Status { watch: false } => {
            cli::handlers::connect::handle_status(&cli.output).await?;
        }

        Commands::Reconnect => {
            cli::handlers::connect::handle_reconnect().await?;
        }

        Commands::Switch { server } => {
            cli::handlers::connect::handle_switch(server).await?;
        }

        Commands::Import {
            uris,
            clipboard,
            file,
        } => {
            cli::handlers::import_export::handle_import(uris, clipboard, file)?;
        }

        Commands::Export { servers, all, qr } => {
            cli::handlers::import_export::handle_export(servers, all, qr)?;
        }

        Commands::Core { command } => {
            cli::handlers::core::handle(command).await?;
        }

        Commands::Proxy { action } => {
            cli::handlers::connect::handle_proxy(action)?;
        }

        Commands::Update { auto } => {
            cli::handlers::update::handle(auto).await?;
        }

        Commands::Monitor => {
            services::monitor::run().await?;
        }

        Commands::Autostart { action } => {
            cli::handlers::connect::handle_autostart(action)?;
        }

        Commands::Config { command } => {
            cli::handlers::config::handle(command)?;
        }

        Commands::Routing { command } => {
            cli::handlers::routing::handle(command, &cli.output).await?;
        }

        Commands::Tui => {
            tui::run()?;
        }

        Commands::Speed { command } => {
            cli::handlers::speed::handle(command).await?;
        }

        Commands::Logs { app, lines, follow } => {
            cli::handlers::logs::handle(app, lines, follow, &cli.output).await?;
        }

        Commands::Ip { direct } => {
            use crate::services::{ip_check, storage};
            let proxy_port = if direct {
                None
            } else {
                let config = storage::load_config()?;
                Some(config.inbound.socks_port)
            };
            let label = if direct { "direct" } else { "proxy" };
            println!("Checking IP via {}...", label);
            let info = ip_check::check_ip(proxy_port).await?;
            println!("{}", info.display());
        }
    }

    Ok(())
}
