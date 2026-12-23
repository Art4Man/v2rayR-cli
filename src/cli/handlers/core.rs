use crate::cli::app::CoreCommands;
use crate::core::manager;
use crate::models::profile::CoreType;
use crate::services::{core_updater, storage};
use anyhow::{Context, Result};
use std::io::{IsTerminal, Write};

pub async fn handle(cmd: CoreCommands) -> Result<()> {
    let config = storage::load_config()?;
    match cmd {
        CoreCommands::Version => print_version(CoreType::Xray, &config)?,
        CoreCommands::SingboxVersion => print_version(CoreType::Singbox, &config)?,
        CoreCommands::Path => {
            println!(
                "{}",
                manager::find_binary(CoreType::Xray, &config)?.display()
            )
        }
        CoreCommands::SingboxPath => {
            println!(
                "{}",
                manager::find_binary(CoreType::Singbox, &config)?.display()
            )
        }
        CoreCommands::Install { tag } => install(CoreType::Xray, tag).await?,
        CoreCommands::InstallSingbox { tag } => install(CoreType::Singbox, tag).await?,
        CoreCommands::UpdateGeo => {
            core_updater::update_geo_files(print_progress).await?;
            println!();
        }
    }
    Ok(())
}

async fn install(core: CoreType, tag: Option<String>) -> Result<()> {
    core_updater::install(core, tag.as_deref(), print_progress).await?;
    println!();
    Ok(())
}

fn print_version(core: CoreType, config: &crate::models::app_config::AppConfig) -> Result<()> {
    manager::find_binary(core, config)?;
    let version = core_updater::get_installed_version(core, config)
        .with_context(|| format!("{} did not report its version", core))?;
    println!("{}", version);
    Ok(())
}

pub fn print_progress(message: String) {
    let mut out = std::io::stdout();
    if out.is_terminal() {
        print!("\r{:<80}", message);
        let _ = out.flush();
    } else if !message.contains('%') {
        println!("{}", message);
    }
}
