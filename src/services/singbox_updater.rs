use crate::utils::paths;
use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use std::path::PathBuf;

const SINGBOX_REPO: &str = "SagerNet/sing-box";
const GITHUB_API: &str = "https://api.github.com/repos/SagerNet/sing-box/releases";

/// Detect the platform-specific asset name for sing-box.
fn asset_name(version: &str) -> Result<String> {
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        bail!("Unsupported OS for sing-box auto-install")
    };

    let arch = if cfg!(target_arch = "x86_64") {
        "amd64"
    } else if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        bail!("Unsupported architecture for sing-box auto-install")
    };

    // Strip leading 'v' from version for the filename
    let ver = version.strip_prefix('v').unwrap_or(version);
    Ok(format!("sing-box-{}-{}-{}.tar.gz", ver, os, arch))
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{} B", bytes)
    }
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

    let asset = asset_name(&tag)?;
    let download_url = resp["assets"]
        .as_array()
        .context("Missing assets in release")?
        .iter()
        .find(|a| a["name"].as_str() == Some(&asset))
        .and_then(|a| a["browser_download_url"].as_str())
        .context(format!(
            "Asset '{}' not found in release {}. Check https://github.com/{}/releases",
            asset, tag, SINGBOX_REPO
        ))?
        .to_string();

    Ok((tag, download_url))
}

/// Download a file from URL to a path, reporting progress via callback.
async fn download_file(
    url: &str,
    dest: &std::path::Path,
    label: &str,
    on_progress: &impl Fn(String),
) -> Result<()> {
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

    let content_length = resp.content_length();
    let mut stream = resp.bytes_stream();
    let mut downloaded: u64 = 0;
    let mut buf: Vec<u8> = Vec::new();

    if let Some(total) = content_length {
        buf.reserve(total as usize);
    }

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("Failed to read download chunk")?;
        downloaded += chunk.len() as u64;
        buf.extend_from_slice(&chunk);

        let msg = match content_length {
            Some(total) if total > 0 => {
                let pct = downloaded * 100 / total;
                format!(
                    "Downloading {} — {}/{} ({}%)",
                    label,
                    format_bytes(downloaded),
                    format_bytes(total),
                    pct
                )
            }
            _ => format!("Downloading {} — {}", label, format_bytes(downloaded)),
        };
        on_progress(msg);
    }

    std::fs::write(dest, &buf).context("Failed to write downloaded file")?;
    Ok(())
}

/// Extract sing-box binary from tar.gz archive.
fn extract_singbox_from_tar_gz(
    tar_path: &std::path::Path,
    dest_dir: &std::path::Path,
) -> Result<PathBuf> {
    let file = std::fs::File::open(tar_path).context("Failed to open tar.gz")?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);

    let singbox_dest = dest_dir.join("sing-box");
    let mut found = false;

    for entry in archive.entries().context("Failed to read tar archive")? {
        let mut entry = entry.context("Failed to read tar entry")?;
        let path = entry.path()?.to_path_buf();
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();

        if file_name == "sing-box" {
            let mut outfile = std::fs::File::create(&singbox_dest)?;
            std::io::copy(&mut entry, &mut outfile)?;

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&singbox_dest, std::fs::Permissions::from_mode(0o755))?;
            }

            found = true;
            break;
        }
    }

    if !found {
        bail!("'sing-box' binary not found inside the tar.gz archive");
    }

    Ok(singbox_dest)
}

/// Get the installed sing-box version string.
pub fn get_installed_version() -> Option<String> {
    let config = crate::services::storage::load_config().ok()?;
    let bin = crate::core::manager::find_binary(
        crate::models::profile::CoreType::Singbox,
        &config,
    )
    .ok()?;
    let output = std::process::Command::new(&bin)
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

/// Install sing-box: download and extract to bin directory.
pub async fn install(version: Option<&str>, on_progress: impl Fn(String)) -> Result<String> {
    on_progress("Fetching sing-box release info...".to_string());
    let (tag, download_url) = fetch_release(version).await?;
    on_progress(format!("Release: {} — starting download...", tag));

    let bin_dir = paths::bin_dir();
    std::fs::create_dir_all(&bin_dir)?;

    let tar_path = bin_dir.join("singbox-download.tar.gz");

    download_file(&download_url, &tar_path, &format!("sing-box {}", tag), &on_progress).await?;

    on_progress("Extracting sing-box...".to_string());
    let singbox_path = extract_singbox_from_tar_gz(&tar_path, &bin_dir)?;

    let _ = std::fs::remove_file(&tar_path);

    on_progress(format!("Verifying {}...", singbox_path.display()));
    let output = std::process::Command::new(&singbox_path)
        .arg("version")
        .output()
        .context("Failed to run installed sing-box")?;

    if output.status.success() {
        let version_str = String::from_utf8_lossy(&output.stdout);
        let first_line = version_str.lines().next().unwrap_or("unknown");
        on_progress(format!("Installed: {}", first_line));
    }

    Ok(tag)
}
