mod cli;
mod core;
mod error;
mod models;
mod services;
mod tui;
mod utils;

use clap::Parser;
use cli::app::{Cli, Commands};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Ensure config directories exist
    utils::paths::config_dir();

    let cli = Cli::parse();

    match cli.command {
        Commands::Server { command } => {
            cli::handlers::server::handle(command, &cli.output)?;
        }

        Commands::Sub { command } => {
            cli::handlers::sub::handle(command, &cli.output).await?;
        }

        Commands::Connect {
            server,
            socks_port,
            http_port,
            allow_lan,
            system_proxy,
        } => {
            cli::handlers::connect::handle_connect(
                server,
                socks_port,
                http_port,
                allow_lan,
                system_proxy,
            )?;
        }

        Commands::Disconnect => {
            cli::handlers::connect::handle_disconnect()?;
        }

        Commands::Status => {
            cli::handlers::connect::handle_status()?;
        }

        Commands::Reconnect => {
            cli::handlers::connect::handle_reconnect()?;
        }

        Commands::Switch { server } => {
            cli::handlers::connect::handle_switch(server)?;
        }

        Commands::Import {
            uris,
            clipboard,
            file,
        } => {
            cli::handlers::import_export::handle_import(uris, clipboard, file)?;
        }

        Commands::Export { servers, all } => {
            cli::handlers::import_export::handle_export(servers, all)?;
        }

        Commands::Core { command } => {
            match command {
                cli::app::CoreCommands::Version => {
                    let config = services::storage::load_config()?;
                    match core::process::find_xray_binary(config.core.xray_path.as_deref()) {
                        Ok(path) => {
                            let output = std::process::Command::new(&path)
                                .arg("version")
                                .output()?;
                            print!("{}", String::from_utf8_lossy(&output.stdout));
                        }
                        Err(e) => eprintln!("{}", e),
                    }
                }
                cli::app::CoreCommands::Path => {
                    let config = services::storage::load_config()?;
                    match core::process::find_xray_binary(config.core.xray_path.as_deref()) {
                        Ok(path) => println!("{}", path.display()),
                        Err(e) => eprintln!("{}", e),
                    }
                }
                cli::app::CoreCommands::Install { tag } => {
                    services::core_updater::install(tag.as_deref(), |msg| {
                        use std::io::Write;
                        print!("\r{:<80}", msg);
                        let _ = std::io::stdout().flush();
                    })
                    .await?;
                    println!();
                }
                cli::app::CoreCommands::UpdateGeo => {
                    services::core_updater::update_geo_files(|msg| {
                        use std::io::Write;
                        print!("\r{:<80}", msg);
                        let _ = std::io::stdout().flush();
                    })
                    .await?;
                    println!();
                }
                cli::app::CoreCommands::SingboxVersion => {
                    match services::singbox_updater::get_installed_version() {
                        Some(ver) => println!("{}", ver),
                        None => eprintln!("sing-box not found. Install with: v2rayr core install-singbox"),
                    }
                }
                cli::app::CoreCommands::SingboxPath => {
                    let config = services::storage::load_config()?;
                    match core::manager::find_binary(models::profile::CoreType::Singbox, &config) {
                        Ok(path) => println!("{}", path.display()),
                        Err(e) => eprintln!("{}", e),
                    }
                }
                cli::app::CoreCommands::InstallSingbox { tag } => {
                    services::singbox_updater::install(tag.as_deref(), |msg| {
                        use std::io::Write;
                        print!("\r{:<80}", msg);
                        let _ = std::io::stdout().flush();
                    })
                    .await?;
                    println!();
                }
            }
        }

        Commands::Config { command } => {
            cli::handlers::config::handle(command)?;
        }

        Commands::Routing { command } => {
            cli::handlers::routing::handle(command, &cli.output)?;
        }

        Commands::Tui => {
            tui::run()?;
        }

        Commands::Speed { command } => {
            cli::handlers::speed::handle(command).await?;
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
