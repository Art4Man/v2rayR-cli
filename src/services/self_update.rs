//! Updates v2rayr itself from its GitHub releases.

use crate::services::core_updater::{
    binary_version, client, extract, fetch_release, is_older, replace_binary,
};
use crate::services::{app_logger, notify, storage};
use crate::utils::{paths, process};
use anyhow::{bail, Context, Result};
use std::time::Duration;

const REPO: &str = "Art4Man/v2rayR-cli";
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// Version of the program file, which is newer than the running one after an update.
pub fn installed_version() -> Option<String> {
    let version = binary_version(&process::current_exe().ok()?, "--version").ok()?;
    Some(version.trim_start_matches("v2rayr ").to_string())
}

pub async fn fetch_latest_version() -> Result<String> {
    Ok(fetch_release(&client()?, REPO, None).await?.tag)
}

/// Installs the newest release. Returns its version, or `None` when this is the newest.
pub async fn update(on_progress: impl Fn(String)) -> Result<Option<String>> {
    let exe = process::current_exe()?
        .canonicalize()
        .context("Cannot locate the v2rayr binary")?;
    if exe.components().any(|c| c.as_os_str() == "Cellar") {
        bail!("v2rayr was installed with Homebrew. Update it with: brew upgrade v2rayr-cli");
    }

    let client = client()?;
    let release = fetch_release(&client, REPO, None).await?;
    if !is_newer(&release.tag, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    let asset = asset_name()?;
    let archive = release.download(&client, &asset, &on_progress).await?;
    let binary = format!("v2rayr{}", std::env::consts::EXE_SUFFIX);
    let files = extract(&archive, asset.ends_with(".zip"), &[&binary])?;
    let (_, data) = files
        .first()
        .with_context(|| format!("{} was not found in {}", binary, asset))?;

    let name = exe.file_name().and_then(|n| n.to_str());
    let (dir, name) = exe.parent().zip(name).context("Unusual program path")?;
    replace_binary(dir, name, data, "--version")
        .with_context(|| format!("Failed to replace {}", exe.display()))?;
    Ok(Some(release.tag))
}

fn asset_name() -> Result<String> {
    use std::env::consts::{ARCH, OS};
    let (system, extension) = match OS {
        "macos" => ("apple-darwin", "tar.gz"),
        "linux" => ("unknown-linux-musl", "tar.gz"),
        "windows" => ("pc-windows-msvc", "zip"),
        _ => bail!("There are no releases for {}", OS),
    };
    Ok(format!("v2rayr-cli-{}-{}.{}", ARCH, system, extension))
}

pub fn is_newer(tag: &str, current: &str) -> bool {
    let parse = |version: &str| -> Option<Vec<u64>> {
        let version = version.trim_start_matches('v');
        version.split('.').map(|part| part.parse().ok()).collect()
    };
    // Pre-releases do not parse and are never installed
    parse(tag).is_some_and(|new| Some(new) > parse(current))
}

/// Updates once a day while connected, if the user turned it on. Runs in the monitor, so
/// it goes through the proxy where GitHub is blocked.
pub async fn run_automatically() {
    loop {
        // The connection should be up before the first request
        tokio::time::sleep(Duration::from_secs(60)).await;
        let enabled = storage::load_config().is_ok_and(|c| c.general.auto_update);
        if enabled && is_older(&paths::update_check_file(), CHECK_INTERVAL) {
            match update(|_| ()).await {
                Ok(Some(version)) => notify::send(
                    "v2rayR was updated",
                    &format!("{} is used from the next start on.", version),
                ),
                Ok(None) => {}
                Err(e) => app_logger::warn("auto_update", &format!("{:#}", e)),
            }
            // Also after a failure: an unwritable program directory stays unwritable
            if let Err(e) = paths::write_atomic(&paths::update_check_file(), b"") {
                app_logger::warn("auto_update", &format!("{:#}", e));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_stable_versions_are_installed() {
        assert!(is_newer("v0.10.0", "0.9.9"));
        assert!(is_newer("v1.0.0", "0.2.0"));
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("v0.1.9", "0.2.0"));
        assert!(!is_newer("v0.3.0-rc.1", "0.2.0"));
        assert!(!is_newer("nightly", "0.2.0"));
    }
}
