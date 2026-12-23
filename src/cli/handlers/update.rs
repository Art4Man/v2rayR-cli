use crate::cli::app::Toggle;
use crate::cli::handlers::core::print_progress;
use crate::cli::output;
use crate::say;
use crate::services::{self_update, storage};
use anyhow::Result;
use serde_json::json;

pub async fn handle(auto: Option<Toggle>) -> Result<()> {
    let Some(toggle) = auto else {
        say!("Looking for a new version...");
        let updated = self_update::update(print_progress).await?;
        output::result(json!({ "updated_to": updated, "version": env!("CARGO_PKG_VERSION") }));
        match updated {
            Some(version) => say!("\nUpdated to {}", version),
            None => say!("v{} is the newest version", env!("CARGO_PKG_VERSION")),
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
    say!("Automatic updates: {}", if enabled { "on" } else { "off" });
    output::result(json!({ "auto_update": enabled }));
    Ok(())
}
