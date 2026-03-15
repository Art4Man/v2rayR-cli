use crate::models::app_config::AppConfig;
use crate::models::profile::ProfileItem;
use anyhow::Result;

/// Generate a sing-box config from a ProfileItem and AppConfig.
pub fn generate(profile: &ProfileItem, config: &AppConfig) -> Result<serde_json::Value> {
    generate_singbox_config(profile, config)
}

fn generate_singbox_config(
    _profile: &ProfileItem,
    _config: &AppConfig,
) -> Result<serde_json::Value> {
    anyhow::bail!("sing-box config generation not yet implemented")
}
