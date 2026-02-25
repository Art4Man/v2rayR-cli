use crate::utils::paths;
use anyhow::{bail, Context, Result};
use std::path::PathBuf;

const XRAY_REPO: &str = "XTLS/Xray-core";
const GITHUB_API: &str = "https://api.github.com/repos/XTLS/Xray-core/releases";

const GEO_REPO: &str = "Loyalsoldier/v2ray-rules-dat";
const GEO_GITHUB_API: &str = "https://api.github.com/repos/Loyalsoldier/v2ray-rules-dat/releases/latest";

/// Detect the platform-specific asset name for xray-core.
fn asset_name() -> Result<String> {
    let os = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        bail!("Unsupported OS for auto-install")
    };

    let arch = if cfg!(target_arch = "x86_64") {
        "64"
    } else if cfg!(target_arch = "aarch64") {
        "arm64-v8a"
    } else {
        bail!("Unsupported architecture for auto-install")
    };

    Ok(format!("Xray-{}-{}.zip", os, arch))
}

/// Fetch release info from GitHub API.
async fn fetch_release(version: Option<&str>) -> Result<(String, String)> {
    let client = reqwest::Client::builder()
        .user_agent("v2rayr-cli")
        .build()?;

    let url = match version {
        Some(tag) => format!("{}/tags/{}", GITHUB_API, tag),
        None => format!("{}/latest", GITHUB_API),
    };

    let resp: serde_json::Value = client
        .get(&url)
        .send()
        .await
        .context("Failed to reach GitHub API")?
        .json()
        .await
        .context("Failed to parse GitHub API response")?;

    let tag = resp["tag_name"]
        .as_str()
        .context("Missing tag_name in release")?
        .to_string();

    let asset = asset_name()?;
    let download_url = resp["assets"]
        .as_array()
        .context("Missing assets in release")?
        .iter()
        .find(|a| a["name"].as_str() == Some(&asset))
        .and_then(|a| a["browser_download_url"].as_str())
        .context(format!(
            "Asset '{}' not found in release {}. Check https://github.com/{}/releases",
            asset, tag, XRAY_REPO
        ))?
        .to_string();

    Ok((tag, download_url))
}

/// Download a file from URL to a path.
async fn download_file(url: &str, dest: &std::path::Path) -> Result<()> {
    let client = reqwest::Client::builder()
        .user_agent("v2rayr-cli")
        .build()?;

    let resp = client
        .get(url)
        .send()
        .await
        .context("Failed to download")?;

    if !resp.status().is_success() {
        bail!("Download failed with status: {}", resp.status());
    }

    let bytes = resp.bytes().await.context("Failed to read download")?;
    std::fs::write(dest, &bytes).context("Failed to write downloaded file")?;

    Ok(())
}

/// Extract xray binary and .dat files from zip archive.
fn extract_xray_from_zip(zip_path: &std::path::Path, dest_dir: &std::path::Path) -> Result<PathBuf> {
    let file = std::fs::File::open(zip_path).context("Failed to open zip")?;
    let mut archive = zip::ZipArchive::new(file).context("Failed to read zip archive")?;

    let xray_dest = dest_dir.join("xray");
    let mut found_xray = false;
    let mut extracted_dats: Vec<String> = Vec::new();

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry.name().to_string();

        // Skip directories
        if entry.is_dir() {
            continue;
        }

        // Extract xray binary
        if name == "xray" || name == "xray.exe" {
            let mut outfile = std::fs::File::create(&xray_dest)?;
            std::io::copy(&mut entry, &mut outfile)?;

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&xray_dest, std::fs::Permissions::from_mode(0o755))?;
            }

            found_xray = true;
        }

        // Extract .dat files (geosite.dat, geoip.dat, etc.)
        if name.ends_with(".dat") {
            let dat_name = std::path::Path::new(&name)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&name);
            let dat_dest = dest_dir.join(dat_name);
            let mut outfile = std::fs::File::create(&dat_dest)?;
            std::io::copy(&mut entry, &mut outfile)?;
            extracted_dats.push(dat_name.to_string());
        }
    }

    if !found_xray {
        bail!("'xray' binary not found inside the zip archive");
    }

    for dat in &extracted_dats {
        println!("  Extracted: {}", dat);
    }

    Ok(xray_dest)
}

/// Get the installed xray-core version string.
pub fn get_installed_version() -> Option<String> {
    let config = crate::services::storage::load_config().ok()?;
    let xray_bin = crate::core::process::find_xray_binary(config.core.xray_path.as_deref()).ok()?;
    let output = std::process::Command::new(&xray_bin)
        .arg("version")
        .output()
        .ok()?;
    if output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout);
        text.lines().next().map(|s| s.to_string())
    } else {
        None
    }
}

/// Fetch the latest release tag from GitHub without downloading.
pub async fn fetch_latest_version() -> Result<String> {
    let (tag, _) = fetch_release(None).await?;
    Ok(tag)
}

/// Check whether geo data files exist in the asset directory.
pub fn get_geo_files_status() -> bool {
    let bin_dir = paths::bin_dir();
    bin_dir.join("geoip.dat").exists() && bin_dir.join("geosite.dat").exists()
}

/// Fetch the latest geo files release tag from GitHub.
pub async fn fetch_latest_geo_version() -> Result<String> {
    let client = reqwest::Client::builder()
        .user_agent("v2rayr-cli")
        .build()?;

    let resp: serde_json::Value = client
        .get(GEO_GITHUB_API)
        .send()
        .await
        .context("Failed to reach GitHub API for geo files")?
        .json()
        .await
        .context("Failed to parse geo release response")?;

    let tag = resp["tag_name"]
        .as_str()
        .context("Missing tag_name in geo release")?
        .to_string();

    Ok(tag)
}

/// Download geoip.dat and geosite.dat from the latest Loyalsoldier release.
pub async fn update_geo_files() -> Result<String> {
    let bin_dir = paths::bin_dir();
    std::fs::create_dir_all(&bin_dir)?;

    let tag = fetch_latest_geo_version().await?;
    let base_url = format!(
        "https://github.com/{}/releases/latest/download",
        GEO_REPO
    );

    println!("Downloading geoip.dat...");
    download_file(&format!("{}/geoip.dat", base_url), &bin_dir.join("geoip.dat")).await?;

    println!("Downloading geosite.dat...");
    download_file(&format!("{}/geosite.dat", base_url), &bin_dir.join("geosite.dat")).await?;

    println!("Geo files updated to {}", tag);
    Ok(tag)
}

/// Install xray-core: download and extract to bin directory.
pub async fn install(version: Option<&str>) -> Result<String> {
    println!("Fetching release info...");
    let (tag, download_url) = fetch_release(version).await?;
    println!("Latest release: {}", tag);

    let bin_dir = paths::bin_dir();
    std::fs::create_dir_all(&bin_dir)?;

    let zip_path = bin_dir.join("xray-download.zip");

    println!("Downloading {}...", asset_name()?);
    download_file(&download_url, &zip_path).await?;

    println!("Extracting...");
    let xray_path = extract_xray_from_zip(&zip_path, &bin_dir)?;

    // Clean up zip
    let _ = std::fs::remove_file(&zip_path);

    println!("Installed to: {}", xray_path.display());

    // Verify it works
    let output = std::process::Command::new(&xray_path)
        .arg("version")
        .output()
        .context("Failed to run installed xray-core")?;

    if output.status.success() {
        let version_str = String::from_utf8_lossy(&output.stdout);
        let first_line = version_str.lines().next().unwrap_or("unknown");
        println!("{}", first_line);
    }

    Ok(tag)
}
