use crate::cli::app::Toggle;
use crate::cli::handlers::core::print_progress;
use crate::services::{self_update, storage};
use anyhow::Result;

pub async fn handle(auto: Option<Toggle>) -> Result<()> {
    let Some(toggle) = auto else {
        println!("Looking for a new version...");
        match self_update::update(print_progress).await? {
            Some(version) => println!("\nUpdated to {}", version),
            None => println!("v{} is the newest version", env!("CARGO_PKG_VERSION")),
        }
        return Ok(());
    };
    let wanted = match toggle {
        Toggle::On => Some(true),
        Toggle::Off => Some(false),
        Toggle::Status => None,
    };
    let enabled = match wanted {
        Some(wanted) => storage::modify_config(|c| {
            c.general.auto_update = wanted;
            Ok(wanted)
        })?,
        None => storage::load_config()?.general.auto_update,
    };
    println!("Automatic updates: {}", if enabled { "on" } else { "off" });
    Ok(())
}
