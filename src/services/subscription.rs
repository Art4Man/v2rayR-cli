use crate::models::profile::ProfileItem;
use crate::models::subscription::SubItem;
use crate::services::{share_link, storage};
use crate::utils::base64_util;
use anyhow::{Context, Result};

/// Fetch and parse servers from a subscription URL.
/// If `proxy_port` is Some, route the request through a local SOCKS5 proxy.
pub async fn fetch_subscription(
    sub: &SubItem,
    proxy_port: Option<u16>,
) -> Result<Vec<ProfileItem>> {
    let mut builder = reqwest::Client::builder().user_agent(
        sub.user_agent
            .as_deref()
            .unwrap_or("v2rayr-cli/0.1.0"),
    );

    if let Some(port) = proxy_port {
        let proxy = reqwest::Proxy::all(format!("socks5://127.0.0.1:{}", port))
            .context("Failed to configure SOCKS5 proxy")?;
        builder = builder.proxy(proxy);
    }

    let client = builder.build()?;

    let response = client
        .get(&sub.url)
        .send()
        .await
        .context("Failed to fetch subscription")?
        .text()
        .await
        .context("Failed to read subscription response")?;

    parse_subscription_content(&response, &sub.id, sub.filter.as_deref())
}

/// Parse subscription content (base64-encoded or plain text with share links).
pub fn parse_subscription_content(
    content: &str,
    subscription_id: &str,
    filter: Option<&str>,
) -> Result<Vec<ProfileItem>> {
    // Try base64 decode first
    let text = base64_util::decode_flexible(content.trim())
        .unwrap_or_else(|| content.to_string());

    let filter_regex = filter
        .map(|f| regex::Regex::new(f))
        .transpose()
        .context("Invalid filter regex")?;

    let mut profiles: Vec<ProfileItem> = Vec::new();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match share_link::parse(line) {
            Ok(mut profile) => {
                // Apply filter
                if let Some(ref re) = filter_regex {
                    if !re.is_match(&profile.remarks) {
                        continue;
                    }
                }
                profile.subscription_id = Some(subscription_id.to_string());
                profiles.push(profile);
            }
            Err(_) => continue, // Skip unparseable lines
        }
    }

    Ok(profiles)
}

/// Update subscription: fetch, parse, and upsert servers.
/// If `proxy_port` is Some, route through local SOCKS5 proxy.
pub async fn update_subscription(
    sub: &mut SubItem,
    proxy_port: Option<u16>,
) -> Result<usize> {
    let new_profiles = fetch_subscription(sub, proxy_port).await?;
    let count = new_profiles.len();

    // Remove old servers from this subscription
    let mut servers = storage::load_servers()?;
    servers.retain(|s| s.subscription_id.as_deref() != Some(&sub.id));

    // Add new servers
    servers.extend(new_profiles);
    storage::save_servers(&servers)?;

    // Update subscription metadata
    sub.last_updated = Some(chrono::Utc::now().timestamp());
    sub.profile_count = count;

    Ok(count)
}
