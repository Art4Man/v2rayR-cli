mod cli;
mod core;
#[cfg(test)]
mod docs;
mod models;
mod services;
mod tui;
mod utils;

use clap::{CommandFactory, Parser};
use cli::app::{Cli, Commands};
use cli::output;
use futures_util::FutureExt;
use models::app_config::OutputFormat;
use serde_json::json;
use std::any::Any;
use std::io::IsTerminal;
use std::panic::AssertUnwindSafe;
use std::process::ExitCode;
use utils::fail::Fail;

/// `v2rayr status | head -1` closes the pipe early, which is no reason to panic.
fn is_closed_pipe(panic: &(dyn Any + Send)) -> bool {
    let message = panic.downcast_ref::<String>();
    message.is_some_and(|m| m.starts_with("failed printing to std"))
}

fn stay_quiet_on_closed_pipe() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !is_closed_pipe(info.payload()) {
            default(info);
        } else if std::thread::current().name() != Some("main") {
            std::process::exit(0);
        }
        // The main thread unwinds first, which ends the test cores it runs
    }));
}

#[tokio::main]
async fn main() -> ExitCode {
    stay_quiet_on_closed_pipe();
    let cli = Cli::parse();
    match AssertUnwindSafe(run_and_report(cli)).catch_unwind().await {
        Ok(code) => code,
        Err(panic) if is_closed_pipe(&*panic) => std::process::exit(0),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

async fn run_and_report(cli: Cli) -> ExitCode {
    if matches!(cli.output, OutputFormat::Json) {
        output::use_json();
    }
    let error = match run(cli).await {
        Ok(()) => {
            if output::is_json() && !output::is_done() {
                output::print_json(&json!({ "ok": true }));
            }
            return ExitCode::SUCCESS;
        }
        Err(e) => e,
    };
    let message = format!("{:#}", error);
    services::app_logger::error("command", &message);
    let fail = error.downcast_ref::<Fail>();
    let hint = fail.map_or("", |f| &f.hint);
    if output::is_json() && !output::is_done() {
        output::print_json(&json!({ "error": {
            "code": fail.map_or("error", |f| f.code),
            "message": message,
            "hint": Some(hint).filter(|h| !h.is_empty()),
            "matches": fail.map(|f| &f.matches).filter(|m| !m.is_empty()),
        }}));
    } else {
        eprintln!("Error: {}", output::clean(&message));
        if !hint.is_empty() {
            eprintln!("Try: {}", hint);
        }
    }
    ExitCode::from(fail.map_or(1, |f| f.exit))
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    // It runs with administrator rights, and must not make files that the user cannot change
    if let Some(Commands::Guard {
        lift,
        singbox,
        config,
        ssh_port,
        stay,
    }) = cli.command
    {
        return match singbox.zip(config).filter(|_| !lift) {
            Some((singbox, config)) => {
                services::kill_switch::run(&singbox, &config, ssh_port, stay).await
            }
            None => services::kill_switch::lift_now(),
        };
    }
    utils::paths::init()?;
    if let Err(e) = services::core_updater::install_bundled() {
        eprintln!("Warning: the bundled cores were not installed: {:#}", e);
    }
    services::speed_test::remove_leftovers();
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

        Commands::Status { watch: true, .. } => {
            cli::handlers::connect::handle_watch().await?;
        }

        Commands::Status { check, .. } => {
            cli::handlers::connect::handle_status(check).await?;
        }

        Commands::Reconnect => {
            cli::handlers::connect::handle_reconnect().await?;
        }

        Commands::Switch { server } => {
            cli::handlers::connect::handle_switch(server).await?;
        }

        Commands::Fallback { command } => {
            cli::handlers::fallback::handle(command).await?;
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

        Commands::Guard { .. } => unreachable!("handled above"),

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
            tui::run().await?;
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
            say!("Checking IP via {}...", label);
            let info = ip_check::check_ip(proxy_port).await?;
            say!("{}", info.display());
            output::result(json!({
                "ip": info.ip,
                "country": info.country,
                "city": info.city,
                "organization": info.organization,
            }));
        }
    }

    Ok(())
}
