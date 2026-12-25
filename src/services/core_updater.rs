use crate::core::{manager, plan};
use crate::models::app_config::AppConfig;
use crate::models::profile::{CoreType, ProfileItem};
use crate::models::subscription::SubItem;
use crate::services::{app_logger, storage};
use crate::utils::{http, paths, process, text::printable, text::progress_bar, text::truncate};
use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use ring::digest::{digest, SHA256};
use std::io::Read;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// Releases the config generators are tested against. Cores remove config options between
/// releases, so a plain install uses these rather than whatever is newest.
const TESTED_XRAY: &str = "v26.12.22";
const TESTED_SINGBOX: &str = "v1.14.10";

const GEO_REPO: &str = "Loyalsoldier/v2ray-rules-dat";
const GEO_FILES: [&str; 2] = ["geoip.dat", "geosite.dat"];
const GEO_INTERVAL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Pause before a failed automatic update is tried again.
const GEO_RETRY: Duration = Duration::from_secs(60 * 60);

fn repo(core: CoreType) -> Result<&'static str> {
    match core {
        CoreType::Xray => Ok("XTLS/Xray-core"),
        CoreType::Singbox => Ok("SagerNet/sing-box"),
        CoreType::Mihomo => bail!("The mihomo core is not supported"),
    }
}

pub fn recommended_version(core: CoreType) -> &'static str {
    match core {
        CoreType::Singbox => TESTED_SINGBOX,
        _ => TESTED_XRAY,
    }
}

fn asset_name(core: CoreType, tag: &str) -> Result<String> {
    use std::env::consts::{ARCH, OS};
    let version = tag.trim_start_matches('v');
    let unsupported = || format!("No prebuilt {} for {} {}", core, OS, ARCH);
    if core == CoreType::Singbox {
        let os = match OS {
            "macos" => "darwin",
            "linux" | "windows" => OS,
            _ => bail!("{}", unsupported()),
        };
        let arch = match ARCH {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            "x86" => "386",
            "arm" => "armv7",
            _ => bail!("{}", unsupported()),
        };
        let suffix = match OS {
            "windows" => ".zip",
            // The only static build, it also runs where there is no glibc
            "linux" => "-musl.tar.gz",
            _ => ".tar.gz",
        };
        Ok(format!("sing-box-{}-{}-{}{}", version, os, arch, suffix))
    } else {
        if !matches!(OS, "macos" | "linux" | "windows") {
            bail!("{}", unsupported());
        }
        let arch = match ARCH {
            "x86_64" => "64",
            "aarch64" => "arm64-v8a",
            "x86" => "32",
            "arm" => "arm32-v7a",
            _ => bail!("{}", unsupported()),
        };
        Ok(format!("Xray-{}-{}.zip", OS, arch))
    }
}

/// GitHub is blocked in some networks, so downloads go through the proxy while connected.
pub fn client() -> Result<reqwest::Client> {
    Ok(http::client(manager::socks_port())?
        .read_timeout(Duration::from_secs(30))
        .build()?)
}

pub struct Release {
    pub tag: String,
    assets: Vec<serde_json::Value>,
}

pub async fn fetch_release(
    client: &reqwest::Client,
    repo: &str,
    tag: Option<&str>,
) -> Result<Release> {
    let url = match tag {
        Some(tag) => format!(
            "https://api.github.com/repos/{}/releases/tags/{}",
            repo, tag
        ),
        None => format!("https://api.github.com/repos/{}/releases/latest", repo),
    };
    let mut request = client.get(&url);
    // GitHub allows few requests per address, which CI machines and VPN users share
    if let Ok(token) = std::env::var("V2RAYR_GITHUB_TOKEN") {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.context("Failed to reach GitHub")?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        bail!(
            "Release {} of {} does not exist",
            tag.unwrap_or("latest"),
            repo
        );
    }
    let release: serde_json::Value = response
        .error_for_status()
        .context("GitHub refused the request")?
        .json()
        .await
        .context("Unexpected answer from GitHub")?;
    Ok(Release {
        tag: release["tag_name"]
            .as_str()
            .context("Release has no tag")?
            .to_string(),
        assets: release["assets"].as_array().cloned().unwrap_or_default(),
    })
}

impl Release {
    /// Downloads an asset into memory and checks it against the SHA-256 published by GitHub.
    pub async fn download(
        &self,
        client: &reqwest::Client,
        name: &str,
        on_progress: &impl Fn(String),
    ) -> Result<Vec<u8>> {
        let asset = self
            .assets
            .iter()
            .find(|a| a["name"] == name)
            .with_context(|| format!("{} is not part of release {}", name, self.tag))?;
        let url = asset["browser_download_url"]
            .as_str()
            .context("Asset has no download URL")?;
        let expected = asset["digest"]
            .as_str()
            .and_then(|d| d.strip_prefix("sha256:"))
            .with_context(|| format!("GitHub published no checksum for {}", name))?;

        let response = client
            .get(url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .with_context(|| format!("Failed to download {}", name))?;
        let total = response.content_length().filter(|t| *t > 0);
        let mut stream = response.bytes_stream();
        let mut data = Vec::new();
        let mut reported = u64::MAX;
        while let Some(chunk) = stream.next().await {
            data.extend_from_slice(
                &chunk.with_context(|| format!("Download of {} broke off", name))?,
            );
            let size = data.len() as u64;
            let step = total.map_or(size >> 20, |t| size * 100 / t);
            if step != reported {
                reported = step;
                on_progress(download_text(name, size, total));
            }
        }

        let actual: String = digest(&SHA256, &data)
            .as_ref()
            .iter()
            .map(|b| format!("{:02x}", b))
            .collect();
        if !actual.eq_ignore_ascii_case(expected) {
            bail!("Checksum mismatch for {}, the download was discarded", name);
        }
        Ok(data)
    }
}

fn download_text(asset: &str, size: u64, total: Option<u64>) -> String {
    let products = [
        ("Xray-", "Xray"),
        ("sing-box-", "sing-box"),
        ("v2rayr-", "v2rayr"),
    ];
    let product = products.iter().find(|(start, _)| asset.starts_with(start));
    let name = product.map_or(asset, |(_, name)| name);
    let mb = |bytes: u64| bytes as f64 / 1048576.0;
    match total {
        Some(total) => format!(
            "Downloading {}  {}  {:.1} of {:.1} MB, {}%",
            name,
            progress_bar(size, total),
            mb(size),
            mb(total),
            size * 100 / total
        ),
        None => format!("Downloading {}  {:.0} MB", name, mb(size)),
    }
}

/// Returns the contents of the archive members named in `wanted`, ignoring their directories.
pub fn extract(archive: &[u8], is_zip: bool, wanted: &[&str]) -> Result<Vec<(String, Vec<u8>)>> {
    let mut found = Vec::new();
    let mut keep = |path: &Path, reader: &mut dyn Read| -> Result<()> {
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if wanted.contains(&name) {
                let mut data = Vec::new();
                reader.read_to_end(&mut data)?;
                found.push((name.to_string(), data));
            }
        }
        Ok(())
    };
    if is_zip {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive))
            .context("Downloaded archive is damaged")?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            if entry.is_file() {
                let path = std::path::PathBuf::from(entry.name()?.into_owned());
                keep(&path, &mut entry)?;
            }
        }
    } else {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
        for entry in tar.entries().context("Downloaded archive is damaged")? {
            let mut entry = entry.context("Downloaded archive is damaged")?;
            if entry.header().entry_type().is_file() {
                let path = entry.path()?.to_path_buf();
                keep(&path, &mut entry)?;
            }
        }
    }
    Ok(found)
}

/// Takes over cores and geo files from a `cores` directory next to the program, as found in
/// the offline archives. Files that are already installed stay.
pub fn install_bundled() -> Result<()> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let source = exe.with_file_name("cores");
    if !source.is_dir() {
        return Ok(());
    }
    let bin_dir = paths::bin_dir();
    std::fs::create_dir_all(&bin_dir)?;
    let binaries = ["xray", "sing-box"].map(|n| format!("{}{}", n, std::env::consts::EXE_SUFFIX));
    for name in binaries.iter().map(String::as_str).chain(GEO_FILES) {
        let file = source.join(name);
        if !file.is_file() || bin_dir.join(name).exists() {
            continue;
        }
        let data =
            std::fs::read(&file).with_context(|| format!("Failed to read {}", file.display()))?;
        if GEO_FILES.contains(&name) {
            paths::write_atomic(&bin_dir.join(name), &data)?;
        } else {
            replace_binary(&bin_dir, name, &data, "version")?;
        }
    }
    Ok(())
}

/// A core that has to be downloaded before some servers can be used.
#[derive(Debug, PartialEq)]
pub struct Missing {
    pub core: CoreType,
    /// The first server that needs it, and why
    pub reason: String,
    pub server_ids: Vec<String>,
}

/// The cores that are not installed. A configured path is the user's own choice, so a wrong
/// one stays an error.
pub fn absent_cores(config: &AppConfig) -> Vec<CoreType> {
    let is_absent = |core: &CoreType| {
        let path = match core {
            CoreType::Singbox => &config.core.singbox_path,
            _ => &config.core.xray_path,
        };
        path.as_deref().is_none_or(str::is_empty) && manager::find_binary(*core, config).is_err()
    };
    let cores = [CoreType::Xray, CoreType::Singbox];
    cores.into_iter().filter(is_absent).collect()
}

/// Which of the `absent` cores these servers need. `stored` holds the servers that chains and
/// groups refer to.
pub fn missing_cores(
    absent: &[CoreType],
    servers: &[ProfileItem],
    stored: &[ProfileItem],
    subs: &[SubItem],
    config: &AppConfig,
) -> Vec<Missing> {
    let mut missing: Vec<Missing> = Vec::new();
    if absent.is_empty() {
        return missing;
    }
    for server in servers {
        // A server without a usable core fails later, with the reason
        let Ok((core, nodes)) = plan::resolve(server, stored, subs, config.core.default_core)
        else {
            continue;
        };
        if !absent.contains(&core) {
            continue;
        }
        match missing.iter_mut().find(|m| m.core == core) {
            Some(known) => known.server_ids.push(server.id.clone()),
            None => {
                let mut profiles = nodes.iter().flat_map(plan::Node::hops);
                let reason = profiles.find_map(|p| p.required_core().filter(|r| r.0 == core));
                let reason = reason.map_or("it is the default core", |(_, reason)| reason);
                let name = printable(&truncate(&server.label(), 30));
                missing.push(Missing {
                    core,
                    reason: format!("'{}' needs {}: {}", name, core, reason),
                    server_ids: vec![server.id.clone()],
                })
            }
        }
    }
    missing
}

/// The same for connecting, where TUN needs sing-box beside the core of the server.
pub fn missing_for_connection(
    absent: &[CoreType],
    server: &ProfileItem,
    stored: &[ProfileItem],
    subs: &[SubItem],
    config: &AppConfig,
    route: Option<&plan::Route>,
) -> Vec<Missing> {
    let configured = config.core.default_core;
    let mut config = config.clone();
    let mut for_programs = false;
    if let Some(route) = route {
        let default_core = plan::default_core(&config, route);
        let core = plan::preferred_core(server, stored, subs, default_core, route);
        for_programs = core == default_core;
        config.core.default_core = core;
    }
    let mut missing = missing_cores(absent, std::slice::from_ref(server), stored, subs, &config);
    if config.core.default_core != configured {
        for m in &mut missing {
            m.reason = match for_programs {
                true => "rules for programs need sing-box on Linux".to_string(),
                false => format!("a server in the route needs {}", m.core),
            };
        }
    }
    let has_singbox = missing.iter().any(|m| m.core == CoreType::Singbox);
    if config.general.tun_mode && absent.contains(&CoreType::Singbox) && !has_singbox {
        missing.push(Missing {
            core: CoreType::Singbox,
            reason: "TUN mode needs sing-box".to_string(),
            server_ids: Vec::new(),
        });
    }
    missing
}

/// Installs a core. `tag` is a release tag, `latest`, or `None` for the tested version.
pub async fn install(
    core: CoreType,
    tag: Option<&str>,
    on_progress: impl Fn(String),
) -> Result<String> {
    on_progress(format!("Fetching {} release info...", core));
    let client = client()?;
    let tag = match tag {
        None => Some(recommended_version(core)),
        Some("latest") => None,
        Some(tag) => Some(tag),
    };
    let release = fetch_release(&client, repo(core)?, tag).await?;
    let asset = asset_name(core, &release.tag)?;
    let archive = release.download(&client, &asset, &on_progress).await?;

    on_progress(format!("Installing {}...", core));
    let suffix = std::env::consts::EXE_SUFFIX;
    let binary = match core {
        CoreType::Singbox => format!("sing-box{}", suffix),
        _ => format!("xray{}", suffix),
    };
    let files = extract(
        &archive,
        asset.ends_with(".zip"),
        &[&binary, GEO_FILES[0], GEO_FILES[1]],
    )?;

    let bin_dir = paths::bin_dir();
    std::fs::create_dir_all(&bin_dir)?;
    let mut version = None;
    for (name, data) in files {
        if name == binary {
            version = Some(replace_binary(&bin_dir, &name, &data, "version")?);
        } else if !bin_dir.join(&name).exists() {
            paths::write_atomic(&bin_dir.join(&name), &data)?;
        }
    }
    let version = version.with_context(|| format!("{} was not found in {}", binary, asset))?;
    if !get_geo_files_status() {
        update_geo_files(&on_progress).await?;
    }
    on_progress(format!("Installed: {}", version));
    Ok(release.tag)
}

/// Checks that the new binary runs before it replaces the old one.
pub fn replace_binary(dir: &Path, name: &str, data: &[u8], version_arg: &str) -> Result<String> {
    // The name keeps its extension because Windows only runs *.exe
    let fresh = dir.join(format!("new-{}", name));
    let _ = std::fs::remove_file(&fresh);
    std::fs::write(&fresh, data).context("Failed to write the new binary")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o755))?;
    }
    let version = match binary_version(&fresh, version_arg) {
        Ok(version) => version,
        Err(e) => {
            let _ = std::fs::remove_file(&fresh);
            return Err(e.context("The downloaded program does not run on this system"));
        }
    };

    let target = dir.join(name);
    if cfg!(windows) && target.exists() {
        // A running .exe can be renamed but not overwritten
        let old = dir.join(format!("old-{}", name));
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&target, &old).context("Failed to move the old program aside")?;
    }
    std::fs::rename(&fresh, &target).context("Failed to install the new program")?;
    Ok(version)
}

pub fn binary_version(binary: &Path, arg: &str) -> Result<String> {
    let output = process::run(Command::new(binary).arg(arg))?;
    Ok(output.lines().next().unwrap_or("unknown").to_string())
}

pub fn get_installed_version(core: CoreType, config: &AppConfig) -> Option<String> {
    binary_version(&manager::find_binary(core, config).ok()?, "version").ok()
}

pub fn get_geo_files_status() -> bool {
    GEO_FILES.iter().all(|f| paths::bin_dir().join(f).exists())
}

fn geo_version_file() -> std::path::PathBuf {
    paths::bin_dir().join("geo.version")
}

/// Release the geo files came from; `None` when they are missing.
pub fn get_geo_version() -> Option<String> {
    get_geo_files_status().then(|| {
        std::fs::read_to_string(geo_version_file()).unwrap_or_else(|_| "unknown".to_string())
    })
}

pub async fn fetch_latest_geo_version() -> Result<String> {
    Ok(fetch_release(&client()?, GEO_REPO, None).await?.tag)
}

pub async fn update_geo_files(on_progress: impl Fn(String)) -> Result<String> {
    let client = client()?;
    let release = fetch_release(&client, GEO_REPO, None).await?;
    for name in GEO_FILES {
        let data = release.download(&client, name, &on_progress).await?;
        paths::write_atomic(&paths::bin_dir().join(name), &data)?;
    }
    paths::write_atomic(&geo_version_file(), release.tag.as_bytes())?;
    on_progress(format!("Geo files updated to {}", release.tag));
    Ok(release.tag)
}

/// Updates the geo files once a week while connected, if the user turned it on. Runs in the
/// monitor. The core has read its files already and gets the new ones on the next connect.
pub async fn update_geo_automatically() {
    loop {
        // The connection should be up before the first request
        tokio::time::sleep(Duration::from_secs(60)).await;
        let enabled = storage::load_config().is_ok_and(|c| c.general.auto_update_geo);
        if !enabled || !is_older(&geo_version_file(), GEO_INTERVAL) {
            continue;
        }
        match refresh_geo_files().await {
            Ok(tag) => app_logger::info("geo_update", &format!("Geo files are at {}", tag)),
            Err(e) => {
                app_logger::warn("geo_update", &format!("{:#}", e));
                tokio::time::sleep(GEO_RETRY).await;
            }
        }
    }
}

async fn refresh_geo_files() -> Result<String> {
    let latest = fetch_latest_geo_version().await?;
    if get_geo_version().as_ref() != Some(&latest) {
        return update_geo_files(|_| ()).await;
    }
    // Its age tells when the version was last checked
    paths::write_atomic(&geo_version_file(), latest.as_bytes())?;
    Ok(latest)
}

/// Whether a file is missing or was last written longer ago than `age`.
pub fn is_older(path: &Path, age: Duration) -> bool {
    let modified = std::fs::metadata(path).and_then(|m| m.modified());
    modified.map_or(true, |t| t.elapsed().is_ok_and(|e| e >= age))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::profile::ConfigType;

    #[test]
    fn only_needed_cores_are_missing() {
        let xray = ProfileItem::new(ConfigType::VMess, "example.com".into(), 443);
        let singbox = ProfileItem::new(ConfigType::Tuic, "example.com".into(), 443);
        let mut config = AppConfig::default();
        config.general.tun_mode = true;
        let absent = [CoreType::Singbox];
        let test = |servers: &[ProfileItem]| missing_cores(&absent, servers, &[], &[], &config);

        assert_eq!(test(std::slice::from_ref(&xray)), []);
        let missing = test(&[xray.clone(), singbox.clone()]);
        assert_eq!(missing.len(), 1);
        assert!(missing[0].reason.ends_with("Xray cannot use its protocol"));
        assert_eq!(missing[0].server_ids, vec![singbox.id.clone()]);
        assert_eq!(missing_cores(&[], &[singbox], &[], &[], &config), []);

        let connect = missing_for_connection(&absent, &xray, &[], &[], &config, None);
        assert_eq!(connect[0].core, CoreType::Singbox);
        config.general.tun_mode = false;
        assert_eq!(
            missing_for_connection(&absent, &xray, &[], &[], &config, None),
            []
        );
    }
    use std::io::Write;

    #[test]
    fn age_of_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("geo.version");
        assert!(is_older(&path, GEO_INTERVAL));
        let file = std::fs::File::create(&path).unwrap();
        assert!(!is_older(&path, GEO_INTERVAL));
        file.set_modified(std::time::SystemTime::now() - GEO_INTERVAL)
            .unwrap();
        assert!(is_older(&path, GEO_INTERVAL));
    }

    #[test]
    fn extracts_only_wanted_files_from_both_formats() {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for name in ["dir/xray", "../evil", "README.md"] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"data").unwrap();
        }
        let zip = zip.finish().unwrap().into_inner();
        let files = extract(&zip, true, &["xray"]).unwrap();
        assert_eq!(files, vec![("xray".to_string(), b"data".to_vec())]);

        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        let mut header = tar::Header::new_gnu();
        header.set_size(4);
        tar.append_data(&mut header, "sing-box-1/sing-box", &b"data"[..])
            .unwrap();
        let tar = tar.into_inner().unwrap().finish().unwrap();
        assert_eq!(extract(&tar, false, &["sing-box"]).unwrap().len(), 1);
        assert!(extract(b"junk", false, &["sing-box"]).is_err());
    }
}
