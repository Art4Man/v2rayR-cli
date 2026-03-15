use crate::models::profile::{ConfigType, Network, ProfileItem, StreamSecurity};
use crate::utils::base64_util;
use anyhow::{bail, Context, Result};
use serde_json::Value;

#[derive(Default)]
pub struct ImportResult {
    pub imported: Vec<ProfileItem>,
    pub duplicates: Vec<String>,
    pub errors: Vec<String>,
}

pub fn parse_from_clipboard(text: &str, existing_servers: &[ProfileItem]) -> ImportResult {
    let mut result = ImportResult::default();
    let text = text.trim();

    if text.is_empty() {
        result.errors.push("Clipboard is empty".to_string());
        return result;
    }

    let profiles = match parse_input(text) {
        Ok(p) => p,
        Err(e) => {
            result.errors.push(e.to_string());
            return result;
        }
    };

    for profile in profiles {
        let is_dup = existing_servers
            .iter()
            .any(|ex| is_same_server(&profile, ex));
        if is_dup {
            result.duplicates.push(profile.label());
        }
        result.imported.push(profile);
    }

    result
}

fn parse_input(text: &str) -> Result<Vec<ProfileItem>> {
    if text.starts_with("vmess://")
        || text.starts_with("vless://")
        || text.starts_with("ss://")
        || text.starts_with("trojan://")
        || text.starts_with("hy2://")
        || text.starts_with("hysteria2://")
        || text.starts_with("tuic://")
    {
        return parse_share_links(text);
    }

    if text.starts_with('[') || text.starts_with('{') {
        return parse_json_format(text);
    }

    if let Some(decoded) = base64_util::decode_flexible(text) {
        if !decoded.is_empty()
            && (decoded.starts_with('{')
                || decoded.starts_with('[')
                || decoded.starts_with("vmess://")
                || decoded.starts_with("vless://"))
        {
            return parse_input(&decoded);
        }
    }

    bail!("Unrecognized format. Expected share link or JSON config")
}

fn parse_share_links(text: &str) -> Result<Vec<ProfileItem>> {
    let mut profiles = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(p) = crate::services::share_link::parse(line) {
            profiles.push(p);
        }
    }
    if profiles.is_empty() {
        bail!("No valid share links found");
    }
    Ok(profiles)
}

fn parse_json_format(text: &str) -> Result<Vec<ProfileItem>> {
    let value: Value = serde_json::from_str(text).context("Invalid JSON")?;

    if is_v2rayn_export(&value) {
        return parse_v2rayn_export(&value);
    }

    parse_xray_outbounds(&value)
}

fn is_v2rayn_export(value: &Value) -> bool {
    if let Some(arr) = value.as_array() {
        if let Some(first) = arr.first() {
            return first.get("remarks").is_some()
                || first.get("address").is_some()
                || first.get("_type").is_some()
                || first.get("configType").is_some();
        }
    }
    false
}

fn parse_v2rayn_export(value: &Value) -> Result<Vec<ProfileItem>> {
    let arr = value.as_array().context("Expected JSON array")?;
    let mut profiles = Vec::new();
    for item in arr {
        match parse_v2rayn_item(item) {
            Ok(p) => profiles.push(p),
            Err(e) => eprintln!("v2rayN item parse error: {}", e),
        }
    }
    if profiles.is_empty() {
        bail!("No valid v2rayN configs found");
    }
    Ok(profiles)
}

fn parse_v2rayn_item(item: &Value) -> Result<ProfileItem> {
    let config_type = detect_config_type(item);
    let address = item["address"]
        .as_str()
        .or(item["server"].as_str())
        .context("Missing address")?
        .to_string();
    let port = parse_port(&item["port"])?;

    let mut profile = ProfileItem::new(config_type, address, port);
    profile.remarks = item["remarks"]
        .as_str()
        .or(item["name"].as_str())
        .unwrap_or("Imported")
        .to_string();
    profile.password = item["id"]
        .as_str()
        .or(item["password"].as_str())
        .unwrap_or("")
        .to_string();

    if let Some(net) = item["network"].as_str() {
        profile.network = parse_network_str(net);
    }

    if let Some(sec) = item["streamSecurity"].as_str() {
        profile.stream_security = match sec {
            "tls" => StreamSecurity::Tls,
            "reality" => StreamSecurity::Reality,
            _ => StreamSecurity::None,
        };
    }

    profile.sni = get_str(item, "sni");
    profile.host = get_str(item, "host");
    profile.path = get_str(item, "path");
    profile.alpn = get_str(item, "alpn");
    profile.fingerprint = get_str(item, "fingerprint");
    profile.public_key = get_str(item, "publicKey");
    profile.short_id = get_str(item, "shortId");
    profile.spider_x = get_str(item, "spiderX");

    Ok(profile)
}

fn parse_xray_outbounds(value: &Value) -> Result<Vec<ProfileItem>> {
    let outbounds: Vec<&Value> = match value {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(_) => vec![value],
        _ => bail!("Expected JSON object or array"),
    };

    let mut profiles = Vec::new();
    for obj in outbounds {
        match parse_xray_outbound(obj) {
            Ok(p) => profiles.push(p),
            Err(e) => eprintln!("xray outbound parse error: {}", e),
        }
    }
    if profiles.is_empty() {
        bail!("No valid xray outbound configs found");
    }
    Ok(profiles)
}

fn parse_xray_outbound(obj: &Value) -> Result<ProfileItem> {
    let protocol = obj["protocol"].as_str().context("Missing protocol")?;
    let config_type = protocol_to_config_type(protocol)?;

    let (address, port, password) = extract_outbound_credentials(obj, &config_type)?;

    let mut profile = ProfileItem::new(config_type, address, port);
    profile.remarks = obj["tag"].as_str().unwrap_or("Imported").to_string();
    profile.password = password;

    if let Some(stream) = obj.get("streamSettings") {
        apply_stream_settings(stream, &mut profile);
    }

    Ok(profile)
}

fn extract_outbound_credentials(obj: &Value, ct: &ConfigType) -> Result<(String, u16, String)> {
    match ct {
        ConfigType::VMess | ConfigType::VLESS => {
            let vnext = obj["settings"]["vnext"]
                .get(0)
                .context("Missing settings.vnext[0]")?;
            let address = vnext["address"]
                .as_str()
                .context("Missing address")?
                .to_string();
            let port = vnext["port"].as_u64().context("Missing port")? as u16;
            let password = vnext["users"][0]["id"]
                .as_str()
                .or(vnext["users"][0]["password"].as_str())
                .unwrap_or("")
                .to_string();
            Ok((address, port, password))
        }
        ConfigType::Shadowsocks | ConfigType::Trojan => {
            let servers = obj["settings"]["servers"]
                .get(0)
                .context("Missing settings.servers[0]")?;
            let address = servers["address"]
                .as_str()
                .context("Missing address")?
                .to_string();
            let port = servers["port"].as_u64().context("Missing port")? as u16;
            let password = servers["password"].as_str().unwrap_or("").to_string();
            Ok((address, port, password))
        }
        ConfigType::Socks | ConfigType::Http => {
            let servers = obj["settings"]["servers"]
                .get(0)
                .context("Missing settings.servers[0]")?;
            let address = servers["address"]
                .as_str()
                .context("Missing address")?
                .to_string();
            let port = servers["port"].as_u64().context("Missing port")? as u16;
            let password = servers["password"].as_str().unwrap_or("").to_string();
            Ok((address, port, password))
        }
        ConfigType::Hysteria2 | ConfigType::Tuic => {
            bail!("Hysteria2/TUIC outbound import not supported in xray format")
        }
    }
}

fn apply_stream_settings(stream: &Value, profile: &mut ProfileItem) {
    if let Some(net) = stream["network"].as_str() {
        profile.network = parse_network_str(net);
    }

    if let Some(sec) = stream["security"].as_str() {
        profile.stream_security = match sec {
            "tls" => StreamSecurity::Tls,
            "reality" => StreamSecurity::Reality,
            _ => StreamSecurity::None,
        };
    }

    if let Some(tls) = stream.get("tlsSettings") {
        profile.sni = get_str(tls, "serverName");
        if let Some(alpn) = tls["alpn"].as_array() {
            profile.alpn = Some(
                alpn.iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
        profile.fingerprint = get_str(tls, "fingerprint");
    }

    if let Some(reality) = stream.get("realitySettings") {
        profile.sni = get_str(reality, "serverName").or_else(|| get_str(reality, "dest"));
        profile.public_key = get_str(reality, "publicKey");
        profile.short_id = get_str(reality, "shortId");
        profile.spider_x = get_str(reality, "spiderX");
    }

    if let Some(ws) = stream.get("wsSettings") {
        profile.path = get_str(ws, "path");
        if let Some(headers) = ws.get("headers") {
            profile.host = get_str(headers, "Host");
        }
    }

    if let Some(grpc) = stream.get("grpcSettings") {
        profile.path = get_str(grpc, "serviceName");
    }

    if let Some(http) = stream
        .get("httpSettings")
        .or(stream.get("httpupgradeSettings"))
    {
        profile.path = get_str(http, "path");
        if let Some(host) = http.get("host").and_then(|h| h.get(0)) {
            profile.host = host.as_str().map(|s| s.to_string());
        }
    }
}

fn is_same_server(a: &ProfileItem, b: &ProfileItem) -> bool {
    if a.address != b.address || a.port != b.port {
        return false;
    }
    if a.config_type != b.config_type {
        return false;
    }
    if !a.password.is_empty() && !b.password.is_empty() && a.password != b.password {
        return false;
    }
    if a.network != b.network {
        return false;
    }
    if a.stream_security != b.stream_security {
        return false;
    }

    if matches!(
        a.stream_security,
        StreamSecurity::Tls | StreamSecurity::Reality
    ) {
        if a.sni != b.sni {
            return false;
        }
        if matches!(a.stream_security, StreamSecurity::Reality) && a.public_key != b.public_key {
            return false;
        }
    }

    if matches!(a.network, Network::Ws | Network::Grpc) && a.path != b.path {
        return false;
    }

    true
}

fn detect_config_type(item: &Value) -> ConfigType {
    let t = item["configType"]
        .as_str()
        .or(item["_type"].as_str())
        .or(item["type"].as_str())
        .unwrap_or("");
    match t.to_lowercase().as_str() {
        "vmess" => ConfigType::VMess,
        "vless" => ConfigType::VLESS,
        "ss" | "shadowsocks" => ConfigType::Shadowsocks,
        "trojan" => ConfigType::Trojan,
        "socks" => ConfigType::Socks,
        "http" => ConfigType::Http,
        "hysteria2" | "hy2" => ConfigType::Hysteria2,
        "tuic" => ConfigType::Tuic,
        _ => ConfigType::VMess,
    }
}

fn protocol_to_config_type(p: &str) -> Result<ConfigType> {
    match p {
        "vmess" => Ok(ConfigType::VMess),
        "vless" => Ok(ConfigType::VLESS),
        "shadowsocks" => Ok(ConfigType::Shadowsocks),
        "trojan" => Ok(ConfigType::Trojan),
        "socks" => Ok(ConfigType::Socks),
        "http" => Ok(ConfigType::Http),
        _ => bail!("Unsupported protocol: {}", p),
    }
}

fn parse_port(value: &Value) -> Result<u16> {
    match value {
        Value::Number(n) => Ok(n.as_u64().unwrap_or(0) as u16),
        Value::String(s) => s.parse().context("Invalid port"),
        _ => bail!("Invalid port"),
    }
}

fn parse_network_str(s: &str) -> Network {
    match s.to_lowercase().as_str() {
        "ws" | "websocket" => Network::Ws,
        "grpc" | "gun" => Network::Grpc,
        "h2" | "http" => Network::H2,
        "httpupgrade" => Network::HttpUpgrade,
        "kcp" | "mkcp" => Network::Kcp,
        "quic" => Network::Quic,
        _ => Network::Tcp,
    }
}

fn get_str(obj: &Value, key: &str) -> Option<String> {
    obj.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_share_link() {
        let link = "vless://uuid@example.com:443?type=ws&security=tls&sni=example.com#Test";
        let result = parse_from_clipboard(link, &[]);
        assert_eq!(result.imported.len(), 1);
        assert_eq!(result.imported[0].config_type, ConfigType::VLESS);
    }

    #[test]
    fn test_parse_v2rayn_export() {
        let json = r#"[{"_type":"vmess","remarks":"Test","address":"example.com","port":443,"id":"uuid","network":"ws"}]"#;
        let result = parse_from_clipboard(json, &[]);
        assert_eq!(result.imported.len(), 1);
        assert_eq!(result.imported[0].remarks, "Test");
    }

    #[test]
    fn test_parse_xray_outbound() {
        let json = r#"{"protocol":"vmess","settings":{"vnext":[{"address":"example.com","port":443,"users":[{"id":"uuid"}]}]}}"#;
        let result = parse_from_clipboard(json, &[]);
        assert_eq!(result.imported.len(), 1);
        assert_eq!(result.imported[0].config_type, ConfigType::VMess);
    }

    #[test]
    fn test_empty_clipboard() {
        let result = parse_from_clipboard("", &[]);
        assert!(result.errors.iter().any(|e| e.contains("empty")));
    }

    #[test]
    fn test_duplicate_detection() {
        let existing = vec![ProfileItem::new(
            ConfigType::VMess,
            "example.com".into(),
            443,
        )];
        let json = r#"[{"_type":"vmess","remarks":"Test","address":"example.com","port":443,"id":"uuid"}]"#;
        let result = parse_from_clipboard(json, &existing);
        assert_eq!(result.duplicates.len(), 1);
    }
}
