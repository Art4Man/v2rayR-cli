use crate::cli::app::CoreCommands;
use crate::cli::output;
use crate::core::manager;
use crate::models::app_config::AppConfig;
use crate::models::profile::CoreType;
use crate::say;
use crate::services::{core_updater, storage};
use anyhow::{Context, Result};
use serde_json::json;
use std::io::{IsTerminal, Write};

pub async fn handle(cmd: CoreCommands) -> Result<()> {
    let config = storage::load_config()?;
    match cmd {
        CoreCommands::Version => print_version(CoreType::Xray, &config)?,
        CoreCommands::SingboxVersion => print_version(CoreType::Singbox, &config)?,
        CoreCommands::Path => print_path(CoreType::Xray, &config)?,
        CoreCommands::SingboxPath => print_path(CoreType::Singbox, &config)?,
        CoreCommands::Install { tag } => install(CoreType::Xray, tag).await?,
        CoreCommands::InstallSingbox { tag } => install(CoreType::Singbox, tag).await?,
        CoreCommands::UpdateGeo => {
            core_updater::update_geo_files(print_progress).await?;
            say!();
        }
    }
    Ok(())
}

async fn install(core: CoreType, tag: Option<String>) -> Result<()> {
    core_updater::install(core, tag.as_deref(), print_progress).await?;
    say!();
    Ok(())
}

fn print_version(core: CoreType, config: &AppConfig) -> Result<()> {
    manager::find_binary(core, config)?;
    let version = core_updater::get_installed_version(core, config)
        .with_context(|| format!("{} did not report its version", core))?;
    say!("{}", version);
    output::result(json!({ "version": version }));
    Ok(())
}

fn print_path(core: CoreType, config: &AppConfig) -> Result<()> {
    let path = manager::find_binary(core, config)?;
    say!("{}", path.display());
    output::result(json!({ "path": path }));
    Ok(())
}

pub fn print_progress(message: String) {
    let mut out = std::io::stdout();
    if out.is_terminal() && !output::is_json() {
        print!("\r{:<80}", message);
        let _ = out.flush();
    } else if !message.contains('%') {
        say!("{}", message);
    }
}
