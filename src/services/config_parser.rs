use crate::models::profile::{ConfigType, Network, ProfileItem, StreamSecurity};
use crate::services::{share_link, wireguard};
use crate::utils::base64_util;
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::Path;

#[derive(Default)]
pub struct ImportResult {
    /// New servers only
    pub imported: Vec<ProfileItem>,
    pub duplicates: Vec<String>,
    pub errors: Vec<String>,
}

/// `path` tells where the text comes from, empty if it is no file. WireGuard files contain no
/// name for their server, so it is called like the file.
pub fn parse_file(text: &str, path: &str, existing_servers: &[ProfileItem]) -> ImportResult {
    let mut result = ImportResult::default();
    let (profiles, errors) = match parse(text) {
        Ok(parsed) => parsed,
        Err(e) => {
            result.errors.push(format!("{:#}", e));
            return result;
        }
    };
    result.errors = errors;
    let name = Path::new(path).file_stem().unwrap_or_default();
    let name = name.to_string_lossy();
    let is_one_of_many = profiles.len() > 1;
    let is_wireguard = wireguard::is_config(text);
    for mut profile in profiles {
        if is_wireguard && !name.is_empty() {
            profile.remarks = match is_one_of_many {
                true => format!("{} ({})", name, profile.address),
                false => name.to_string(),
            };
        }
        let known = existing_servers.iter().chain(&result.imported);
        if known.into_iter().any(|s| s.same_endpoint(&profile)) {
            result.duplicates.push(profile.label());
        } else {
            result.imported.push(profile);
        }
    }
    result
}

/// Parses share links, base64 lists of them, WireGuard files, and the known JSON formats.
/// Returns at least one server, plus messages about entries that were skipped.
pub fn parse(text: &str) -> Result<(Vec<ProfileItem>, Vec<String>)> {
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        bail!("Input is empty");
    }
    let results = if wireguard::is_config(text) {
        wireguard::parse(text)?
    } else if text.starts_with(['[', '{']) {
        parse_json(text)?
    } else if text.contains("://") {
        // Terminals send pasted line breaks as \r
        text.split(['\n', '\r'])
            .map(str::trim)
            .filter(|l| l.contains("://") && !l.starts_with(['#', '<', '/']))
            .map(share_link::parse)
            .collect()
    } else {
        return match base64_util::decode_flexible(text) {
            Some(decoded)
                if wireguard::is_config(&decoded)
                    || decoded.contains("://")
                    || decoded.trim().starts_with(['[', '{']) =>
            {
                parse(&decoded)
            }
            _ => bail!(
                "Unrecognized format. Expected share links, a WireGuard file or a JSON config"
            ),
        };
    };

    let mut profiles = Vec::new();
    let mut errors = Vec::new();
    for result in results {
        match result.and_then(|profile| profile.check().map(|_| profile)) {
            Ok(profile) => profiles.push(profile),
            Err(e) => errors.push(format!("{:#}", e)),
        }
    }
    if profiles.is_empty() {
        match errors.first() {
            Some(error) => bail!("No valid server found: {}", error),
            None => bail!("No server found"),
        }
    }
    Ok((profiles, errors))
}

fn parse_json(text: &str) -> Result<Vec<Result<ProfileItem>>> {
    let value: Value = serde_json::from_str(text).context("Invalid JSON")?;
    let each = |items: &Value, parse: fn(&Value) -> Result<ProfileItem>| {
        items.as_array().into_iter().flatten().map(parse).collect()
    };
    if value["servers"][0]["server_port"].is_u64() {
        return Ok(each(&value["servers"], parse_sip008_server));
    }
    if value["outbounds"].is_array() {
        // A complete Xray config; direct, block and dns outbounds are not servers
        return Ok(value["outbounds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|o| {
                !matches!(
                    o["protocol"].as_str(),
                    Some("freedom" | "blackhole" | "dns" | "loopback")
                )
            })
            .map(parse_xray_outbound)
            .collect());
    }
    if value.is_object() {
        return Ok(vec![if value.get("protocol").is_some() {
            parse_xray_outbound(&value)
        } else {
            parse_v2rayn_item(&value)
        }]);
    }
    if value[0].get("protocol").is_some() {
        return Ok(each(&value, parse_xray_outbound));
    }
    Ok(each(&value, parse_v2rayn_item))
}

/// Shadowsocks online config (SIP008).
fn parse_sip008_server(item: &Value) -> Result<ProfileItem> {
    let address = item["server"].as_str().context("Missing server")?;
    let mut profile = ProfileItem::new(
        ConfigType::Shadowsocks,
        address.to_string(),
        parse_port(&item["server_port"])?,
    );
    profile.remarks = get_str(item, "remarks").unwrap_or_default();
    profile.password = get_str(item, "password").context("Missing password")?;
    profile.username = Some(get_str(item, "method").context("Missing method")?);
    profile.ss_plugin = get_str(item, "plugin").map(|plugin| match get_str(item, "plugin_opts") {
        Some(options) => format!("{};{}", plugin, options),
        None => plugin,
    });
    Ok(profile)
}

fn parse_v2rayn_item(item: &Value) -> Result<ProfileItem> {
    let config_type = detect_config_type(item)?;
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
    match profile.config_type {
        ConfigType::Shadowsocks | ConfigType::VMess => {
            profile.username = get_str(item, "security").or_else(|| get_str(item, "method"));
        }
        ConfigType::VLESS => {
            profile.flow = get_str(item, "flow");
            profile.encryption = get_str(item, "encryption").filter(|e| e != "none");
        }
        _ => {}
    }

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

fn parse_xray_outbound(obj: &Value) -> Result<ProfileItem> {
    let protocol = obj["protocol"].as_str().context("Missing protocol")?;
    let config_type = protocol_to_config_type(protocol)?;

    // Current Xray keeps everything in `settings`; older versions nest it in a server list
    let settings = &obj["settings"];
    let server = [&settings["vnext"][0], &settings["servers"][0], settings]
        .into_iter()
        .find(|s| s["address"].is_string())
        .context("Missing server address")?;
    let user = if server["users"][0].is_object() {
        &server["users"][0]
    } else {
        server
    };

    let address = server["address"].as_str().unwrap_or_default().to_string();
    let mut profile = ProfileItem::new(config_type, address, parse_port(&server["port"])?);
    profile.remarks = obj["tag"].as_str().unwrap_or("Imported").to_string();
    profile.password = ["id", "password", "pass"]
        .iter()
        .find_map(|key| get_str(user, key))
        .unwrap_or_default();
    profile.username = ["method", "user", "security"]
        .iter()
        .find_map(|key| get_str(user, key));
    profile.flow = get_str(user, "flow");
    profile.encryption = get_str(user, "encryption").filter(|e| e != "none");

    if let Some(stream) = obj.get("streamSettings") {
        apply_stream_settings(stream, &mut profile);
    }

    Ok(profile)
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
        profile.public_key = get_str(reality, "publicKey").or_else(|| get_str(reality, "password"));
        profile.short_id = get_str(reality, "shortId");
        profile.spider_x = get_str(reality, "spiderX");
    }

    if let Some(ws) = stream.get("wsSettings") {
        profile.path = get_str(ws, "path");
        profile.host = get_str(ws, "host").or_else(|| get_str(&ws["headers"], "Host"));
    }

    if let Some(grpc) = stream.get("grpcSettings") {
        profile.path = get_str(grpc, "serviceName");
    }

    for key in ["httpSettings", "httpupgradeSettings", "xhttpSettings"] {
        if let Some(http) = stream.get(key) {
            profile.path = get_str(http, "path");
            profile.host = get_str(http, "host").or_else(|| get_str(&http["host"], 0));
            if let Some(extra) = http.get("extra").filter(|e| e.is_object()) {
                profile.xhttp_extra = Some(extra.to_string());
            }
        }
    }
}

fn detect_config_type(item: &Value) -> Result<ConfigType> {
    if let Some(number) = item["configType"].as_u64() {
        return Ok(match number {
            1 => ConfigType::VMess,
            3 => ConfigType::Shadowsocks,
            4 => ConfigType::Socks,
            5 => ConfigType::VLESS,
            6 => ConfigType::Trojan,
            7 => ConfigType::Hysteria2,
            8 => ConfigType::Tuic,
            10 => ConfigType::Http,
            11 => ConfigType::AnyTls,
            _ => bail!("Unsupported v2rayN server type {}", number),
        });
    }
    let name = item["configType"]
        .as_str()
        .or(item["_type"].as_str())
        .or(item["type"].as_str())
        .context("Missing server type")?;
    protocol_to_config_type(&name.to_lowercase())
}

pub fn protocol_to_config_type(p: &str) -> Result<ConfigType> {
    match p {
        "vmess" => Ok(ConfigType::VMess),
        "vless" => Ok(ConfigType::VLESS),
        "ss" | "shadowsocks" => Ok(ConfigType::Shadowsocks),
        "trojan" => Ok(ConfigType::Trojan),
        "socks" => Ok(ConfigType::Socks),
        "http" => Ok(ConfigType::Http),
        "hysteria2" | "hy2" => Ok(ConfigType::Hysteria2),
        "tuic" => Ok(ConfigType::Tuic),
        "anytls" => Ok(ConfigType::AnyTls),
        _ => bail!("Unsupported protocol: {}", p),
    }
}

fn parse_port(value: &Value) -> Result<u16> {
    let port = match value {
        Value::Number(n) => n.as_u64().and_then(|n| u16::try_from(n).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    };
    port.filter(|p| *p > 0).context("Missing or invalid port")
}

pub fn parse_network_str(s: &str) -> Network {
    match s.to_lowercase().as_str() {
        "ws" | "websocket" => Network::Ws,
        "grpc" | "gun" => Network::Grpc,
        "h2" | "http" => Network::H2,
        "httpupgrade" => Network::HttpUpgrade,
        "kcp" | "mkcp" => Network::Kcp,
        "quic" => Network::Quic,
        "xhttp" | "splithttp" => Network::Xhttp,
        _ => Network::Tcp,
    }
}

fn get_str(obj: &Value, key: impl serde_json::value::Index) -> Option<String> {
    obj.get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_share_link() {
        let link = "vless://uuid@example.com:443?type=ws&security=tls&sni=example.com#Test";
        let result = parse_file(link, "", &[]);
        assert_eq!(result.imported.len(), 1);
        assert_eq!(result.imported[0].config_type, ConfigType::VLESS);
    }

    #[test]
    fn test_parse_v2rayn_export() {
        let json = r#"[{"_type":"vmess","remarks":"Test","address":"example.com","port":443,"id":"uuid","network":"ws"}]"#;
        let result = parse_file(json, "", &[]);
        assert_eq!(result.imported.len(), 1);
        assert_eq!(result.imported[0].remarks, "Test");
    }

    #[test]
    fn test_parse_xray_outbound() {
        let json = r#"{"protocol":"vmess","settings":{"vnext":[{"address":"example.com","port":443,"users":[{"id":"uuid"}]}]}}"#;
        let result = parse_file(json, "", &[]);
        assert_eq!(result.imported.len(), 1);
        assert_eq!(result.imported[0].config_type, ConfigType::VMess);
    }

    #[test]
    fn test_empty_clipboard() {
        let result = parse_file("", "", &[]);
        assert!(result.errors.iter().any(|e| e.contains("empty")));
    }

    #[test]
    fn a_paste_with_carriage_returns_is_several_links() {
        for end in ["\r", "\r\n", "\n"] {
            let text = ["trojan://p@h:1#One", "trojan://p@h:2#Two", ""].join(end);
            let names = parse(&text).unwrap().0;
            let names: Vec<_> = names.iter().map(|s| s.remarks.as_str()).collect();
            assert_eq!(names, ["One", "Two"], "{end:?}");
        }
    }

    #[test]
    fn links_without_an_id_a_host_or_a_port_are_refused() {
        for link in [
            "vless://@example.com:443#x",
            "vless://id@:443#x",
            "vless://id@example.com:0#x",
            "trojan://@example.com:443#x",
            "tuic://:p@example.com:443#x",
        ] {
            assert!(parse(link).is_err(), "{link}");
        }
        for link in ["hy2://@example.com:443", "socks://example.com:1080"] {
            assert!(parse(link).is_ok(), "{link}");
        }
        let text = "vless://@h:1#Bad\ntrojan://p@h:1#Good";
        let (servers, errors) = parse(text).unwrap();
        assert_eq!((servers.len(), errors.len()), (1, 1));
    }

    #[test]
    fn test_duplicates_are_not_imported() {
        let link = "vless://uuid@example.com:443?type=ws&path=/a#One";
        let (existing, _) = parse(link).unwrap();
        let text = format!("{link}\ntrojan://p@h:1#Two\ntrojan://p@h:1#Again\nvless://broken");
        let result = parse_file(&text, "", &existing);
        assert_eq!(result.duplicates, ["One", "Again"]);
        assert_eq!(result.imported.len(), 1);
        assert_eq!(result.errors.len(), 1);
    }

    #[test]
    fn test_full_and_flat_xray_configs() {
        let json = r#"{"outbounds":[
            {"protocol":"vless","tag":"a","settings":{"address":"h","port":443,"id":"u","flow":"xtls-rprx-vision"},
             "streamSettings":{"network":"xhttp","security":"reality","realitySettings":{"password":"k"},"xhttpSettings":{"path":"/x"}}},
            {"protocol":"shadowsocks","settings":{"servers":[{"address":"h","port":1,"method":"aes-256-gcm","password":"p"}]}},
            {"protocol":"freedom"}]}"#;
        let (servers, errors) = parse(json).unwrap();
        assert!(errors.is_empty());
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0].network, Network::Xhttp);
        assert_eq!(servers[0].public_key.as_deref(), Some("k"));
        assert_eq!(servers[0].flow.as_deref(), Some("xtls-rprx-vision"));
        assert_eq!(servers[1].username.as_deref(), Some("aes-256-gcm"));
    }

    #[test]
    fn test_sip008() {
        let json = r#"{"version":1,"servers":[{"server":"h","server_port":8388,"method":"m","password":"p","remarks":"r"}]}"#;
        let (servers, _) = parse(json).unwrap();
        assert_eq!(servers[0].remarks, "r");
        assert_eq!(servers[0].port, 8388);
    }
}
