use crate::models::profile::{ConfigType, Network, ProfileItem, StreamSecurity};
use crate::utils::base64_util;
use anyhow::{bail, Context, Result};
use qrcode::{render::unicode::Dense1x2, QrCode};

/// Parse a share link URI into a ProfileItem.
pub fn parse(uri: &str) -> Result<ProfileItem> {
    let uri = uri.trim();
    if uri.starts_with("vmess://") {
        parse_vmess(uri)
    } else if uri.starts_with("vless://") {
        parse_vless(uri)
    } else if uri.starts_with("ss://") {
        parse_shadowsocks(uri)
    } else if uri.starts_with("trojan://") {
        parse_trojan(uri)
    } else if uri.starts_with("hy2://") || uri.starts_with("hysteria2://") {
        parse_hysteria2(uri)
    } else if uri.starts_with("tuic://") {
        parse_tuic(uri)
    } else if uri.starts_with("anytls://") {
        parse_anytls(uri)
    } else if uri.starts_with("wireguard://") || uri.starts_with("wg://") {
        parse_wireguard(uri)
    } else if uri.starts_with("socks://") || uri.starts_with("socks5://") {
        parse_socks(uri)
    } else {
        let scheme: String = uri.chars().take_while(|c| *c != ':').take(20).collect();
        bail!("Unsupported protocol in link: {}", scheme)
    }
}

/// Convert a ProfileItem to a share link.
pub fn to_link(profile: &ProfileItem) -> Result<String> {
    match profile.config_type {
        ConfigType::VMess => to_vmess_link(profile),
        ConfigType::VLESS => to_vless_link(profile),
        ConfigType::Shadowsocks => to_ss_link(profile),
        ConfigType::Trojan => to_trojan_link(profile),
        ConfigType::Hysteria2 => to_hy2_link(profile),
        ConfigType::Tuic => to_tuic_link(profile),
        ConfigType::AnyTls => to_anytls_link(profile),
        ConfigType::WireGuard => to_wireguard_link(profile),
        ConfigType::Socks => to_socks_link(profile),
        _ => bail!("Cannot export {:?} as share link", profile.config_type),
    }
}

// --- VMess ---

fn parse_vmess(uri: &str) -> Result<ProfileItem> {
    let encoded = uri.strip_prefix("vmess://").context("Invalid vmess URI")?;
    let json_str =
        base64_util::decode_flexible(encoded).context("Failed to decode vmess base64")?;
    let v: serde_json::Value =
        serde_json::from_str(&json_str).context("Failed to parse vmess JSON")?;

    let address = v["add"].as_str().unwrap_or_default().to_string();
    let port: u16 = match &v["port"] {
        serde_json::Value::Number(n) => n.as_u64().and_then(|p| p.try_into().ok()).unwrap_or(0),
        serde_json::Value::String(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    };
    if address.is_empty() || port == 0 {
        bail!("vmess link has no address or port");
    }

    let mut profile = ProfileItem::new(ConfigType::VMess, address, port);
    profile.password = v["id"].as_str().unwrap_or_default().to_string();
    profile.remarks = v["ps"].as_str().unwrap_or_default().to_string();

    let net = v["net"].as_str().unwrap_or("tcp");
    profile.network = parse_network(net);
    profile.header_type = non_empty_str(&v["type"]);
    profile.allow_insecure = v["insecure"].as_str().is_some_and(is_true);
    profile.host = non_empty_str(&v["host"]);
    profile.path = non_empty_str(&v["path"]);

    let tls = v["tls"].as_str().unwrap_or("");
    profile.stream_security = match tls {
        "tls" => StreamSecurity::Tls,
        "reality" => StreamSecurity::Reality,
        _ => StreamSecurity::None,
    };
    profile.sni = non_empty_str(&v["sni"]);
    profile.alpn = non_empty_str(&v["alpn"]);
    profile.fingerprint = non_empty_str(&v["fp"]);

    Ok(profile)
}

fn to_vmess_link(profile: &ProfileItem) -> Result<String> {
    let v = serde_json::json!({
        "v": "2",
        "ps": profile.remarks,
        "add": profile.address,
        "port": profile.port,
        "id": profile.password,
        "aid": "0",
        "scy": "auto",
        "net": profile.network.to_string(),
        "type": profile.header_type.as_deref().unwrap_or("none"),
        "host": profile.host.as_deref().unwrap_or(""),
        "path": profile.path.as_deref().unwrap_or(""),
        "tls": profile.stream_security.to_string(),
        "sni": profile.sni.as_deref().unwrap_or(""),
        "alpn": profile.alpn.as_deref().unwrap_or(""),
        "fp": profile.fingerprint.as_deref().unwrap_or(""),
        "insecure": if profile.allow_insecure { "1" } else { "0" },
    });
    let json = serde_json::to_string(&v)?;
    Ok(format!("vmess://{}", base64_util::encode(&json)))
}

// --- VLESS ---

fn parse_vless(uri: &str) -> Result<ProfileItem> {
    let without_scheme = uri.strip_prefix("vless://").context("Invalid vless URI")?;

    // Split remarks from fragment
    let (main, remarks) = split_fragment(without_scheme);

    // Parse uuid@address:port?params
    let (userinfo, rest) = main.rsplit_once('@').context("Missing @ in vless URI")?;
    let (host_port, query) = split_query(rest);
    let (address, port) = parse_host_port(host_port)?;

    let mut profile = ProfileItem::new(ConfigType::VLESS, address, port);
    profile.password = url_decode(userinfo);
    profile.remarks = url_decode(&remarks);

    apply_query_params(&mut profile, &query);

    Ok(profile)
}

fn to_vless_link(profile: &ProfileItem) -> Result<String> {
    let mut params = build_query_params(profile);
    params.insert(
        0,
        (
            "encryption",
            profile.encryption.clone().unwrap_or_else(|| "none".into()),
        ),
    );
    Ok(build_link("vless", &profile.password, profile, &params))
}

// --- Shadowsocks ---

fn parse_shadowsocks(uri: &str) -> Result<ProfileItem> {
    let without_scheme = uri.strip_prefix("ss://").context("Invalid ss URI")?;
    let (main, remarks) = split_fragment(without_scheme);

    // SIP002: base64(method:password)@address:port, or percent-encoded plain text for 2022 ciphers
    // Legacy: base64(method:password@address:port)
    if let Some((encoded, rest)) = main.rsplit_once('@') {
        let userinfo = url_decode(encoded);
        let decoded = if userinfo.contains(':') {
            userinfo
        } else {
            base64_util::decode_flexible(&userinfo).context("Failed to decode ss base64")?
        };
        let (method, password) = decoded
            .split_once(':')
            .context("Invalid ss userinfo format")?;
        let (host_port, query) = split_query(rest);
        let (address, port) = parse_host_port(host_port)?;

        let mut profile = ProfileItem::new(ConfigType::Shadowsocks, address, port);
        profile.username = Some(method.to_string());
        profile.password = password.to_string();
        profile.remarks = url_decode(&remarks);
        profile.ss_plugin = query_pairs(&query)
            .find(|(k, _)| *k == "plugin")
            .map(|(_, v)| v);
        Ok(profile)
    } else {
        // Legacy format: base64(method:password@address:port)
        let decoded = base64_util::decode_flexible(main).context("Failed to decode ss base64")?;
        let (userinfo, host_port) = decoded
            .rsplit_once('@')
            .context("Invalid legacy ss format")?;
        let (method, password) = userinfo.split_once(':').context("Invalid ss userinfo")?;
        let (address, port) = parse_host_port(host_port)?;

        let mut profile = ProfileItem::new(ConfigType::Shadowsocks, address, port);
        profile.username = Some(method.to_string());
        profile.password = password.to_string();
        profile.remarks = url_decode(&remarks);
        Ok(profile)
    }
}

fn to_ss_link(profile: &ProfileItem) -> Result<String> {
    let method = profile.username.as_deref().unwrap_or("aes-256-gcm");
    let encoded = base64_util::encode_url_safe(&format!("{}:{}", method, profile.password));
    let plugin = profile.ss_plugin.clone().unwrap_or_default();
    Ok(build_link("ss", &encoded, profile, &[("plugin", plugin)]))
}

// --- Trojan ---

fn parse_trojan(uri: &str) -> Result<ProfileItem> {
    let without_scheme = uri
        .strip_prefix("trojan://")
        .context("Invalid trojan URI")?;
    let (main, remarks) = split_fragment(without_scheme);

    let (password, rest) = main.rsplit_once('@').context("Missing @ in trojan URI")?;
    let (host_port, query) = split_query(rest);
    let (address, port) = parse_host_port(host_port)?;

    let mut profile = ProfileItem::new(ConfigType::Trojan, address, port);
    profile.password = url_decode(password);
    profile.remarks = url_decode(&remarks);
    profile.stream_security = StreamSecurity::Tls; // Trojan defaults to TLS

    apply_query_params(&mut profile, &query);

    Ok(profile)
}

fn to_trojan_link(profile: &ProfileItem) -> Result<String> {
    Ok(build_link(
        "trojan",
        &url_encode(&profile.password),
        profile,
        &build_query_params(profile),
    ))
}

// --- Hysteria2 ---

fn parse_hysteria2(uri: &str) -> Result<ProfileItem> {
    let without_scheme = uri
        .strip_prefix("hysteria2://")
        .or_else(|| uri.strip_prefix("hy2://"))
        .context("Invalid hysteria2 URI")?;

    let (main, remarks) = split_fragment(without_scheme);
    let (password, rest) = main
        .rsplit_once('@')
        .context("Missing @ in hysteria2 URI")?;
    let (host_port, query) = split_query(rest);
    // The official format allows `host:443,20000-30000` for port hopping
    let (host_port, inline_hop) = match host_port.split_once(',') {
        Some((hp, hop)) => (hp, Some(hop.trim_end_matches('/').to_string())),
        None => (host_port.trim_end_matches('/'), None),
    };
    let has_port = host_port
        .rsplit_once(':')
        .is_some_and(|(host, _)| !host.starts_with('[') || host.ends_with(']'));
    let (address, port) = match has_port {
        true => parse_host_port(host_port)?,
        false => parse_host_port(&format!("{}:443", host_port))?,
    };

    let mut profile = ProfileItem::new(ConfigType::Hysteria2, address, port);
    profile.password = url_decode(password);
    profile.remarks = url_decode(&remarks);
    profile.stream_security = StreamSecurity::Tls;
    profile.hop_ports = inline_hop;

    for (key, value) in query_pairs(&query) {
        match key {
            "sni" => profile.sni = Some(value),
            "obfs" if value != "none" => profile.obfs = Some(value),
            "obfs-password" | "obfs_password" => profile.obfs_password = Some(value),
            "insecure" => profile.allow_insecure = is_true(&value),
            "up" | "up_mbps" | "upmbps" => profile.up_mbps = value.parse().ok(),
            "down" | "down_mbps" | "downmbps" => profile.down_mbps = value.parse().ok(),
            "alpn" => profile.alpn = Some(value),
            "mport" => profile.hop_ports = Some(value),
            "pinSHA256" | "pcs" => {
                profile.pinned_cert_sha256 = Some(value.replace([':', '-'], ""));
            }
            _ => {}
        }
    }

    Ok(profile)
}

fn to_hy2_link(profile: &ProfileItem) -> Result<String> {
    let opt = |v: &Option<String>| v.clone().unwrap_or_default();
    Ok(build_link(
        "hy2",
        &url_encode(&profile.password),
        profile,
        &[
            ("sni", opt(&profile.sni)),
            ("obfs", opt(&profile.obfs)),
            ("obfs-password", opt(&profile.obfs_password)),
            ("insecure", insecure_flag(profile)),
            ("alpn", opt(&profile.alpn)),
            ("mport", opt(&profile.hop_ports)),
            ("pinSHA256", opt(&profile.pinned_cert_sha256)),
        ],
    ))
}

fn insecure_flag(profile: &ProfileItem) -> String {
    if profile.allow_insecure { "1" } else { "" }.to_string()
}

// --- TUIC ---

fn parse_tuic(uri: &str) -> Result<ProfileItem> {
    let without_scheme = uri.strip_prefix("tuic://").context("Invalid tuic URI")?;
    let (main, remarks) = split_fragment(without_scheme);

    let (userinfo, rest) = main.rsplit_once('@').context("Missing @ in tuic URI")?;
    let (host_port, query) = split_query(rest);
    let (address, port) = parse_host_port(host_port)?;

    let userinfo = url_decode(userinfo);
    let (uuid, password) = userinfo.split_once(':').unwrap_or((&userinfo, ""));

    let mut profile = ProfileItem::new(ConfigType::Tuic, address, port);
    profile.remarks = url_decode(&remarks);
    profile.stream_security = StreamSecurity::Tls;
    profile.uuid = Some(uuid.to_string());
    profile.password = password.to_string();

    for (key, value) in query_pairs(&query) {
        match key {
            "sni" => profile.sni = Some(value),
            "congestion_control" => profile.congestion_control = Some(value),
            "udp_relay_mode" => profile.udp_relay_mode = Some(value),
            "alpn" => profile.alpn = Some(value),
            "pcs" => profile.pinned_cert_sha256 = Some(value),
            "allow_insecure" | "insecure" | "allowInsecure" => {
                profile.allow_insecure = is_true(&value)
            }
            _ => {}
        }
    }

    Ok(profile)
}

fn to_tuic_link(profile: &ProfileItem) -> Result<String> {
    let opt = |v: &Option<String>| v.clone().unwrap_or_default();
    let userinfo = format!(
        "{}:{}",
        url_encode(profile.uuid.as_deref().unwrap_or(&profile.password)),
        url_encode(&profile.password)
    );
    Ok(build_link(
        "tuic",
        &userinfo,
        profile,
        &[
            ("sni", opt(&profile.sni)),
            ("congestion_control", opt(&profile.congestion_control)),
            ("udp_relay_mode", opt(&profile.udp_relay_mode)),
            ("alpn", opt(&profile.alpn)),
            ("allow_insecure", insecure_flag(profile)),
            ("pcs", opt(&profile.pinned_cert_sha256)),
        ],
    ))
}

// --- AnyTLS ---

fn parse_anytls(uri: &str) -> Result<ProfileItem> {
    let without_scheme = uri
        .strip_prefix("anytls://")
        .context("Invalid anytls URI")?;
    let (main, remarks) = split_fragment(without_scheme);
    let (password, rest) = main.rsplit_once('@').context("Missing @ in anytls URI")?;
    let (host_port, query) = split_query(rest);
    let (address, port) = parse_host_port(host_port)?;

    let mut profile = ProfileItem::new(ConfigType::AnyTls, address, port);
    profile.password = url_decode(password);
    profile.remarks = url_decode(&remarks);
    profile.stream_security = StreamSecurity::Tls;
    apply_query_params(&mut profile, &query);
    if profile.stream_security == StreamSecurity::None {
        profile.stream_security = StreamSecurity::Tls;
    }
    Ok(profile)
}

fn to_anytls_link(profile: &ProfileItem) -> Result<String> {
    Ok(build_link(
        "anytls",
        &url_encode(&profile.password),
        profile,
        &build_query_params(profile),
    ))
}

// --- WireGuard ---

fn parse_wireguard(uri: &str) -> Result<ProfileItem> {
    let without_scheme = uri
        .strip_prefix("wireguard://")
        .or_else(|| uri.strip_prefix("wg://"))
        .context("Invalid wireguard URI")?;
    let (main, remarks) = split_fragment(without_scheme);
    let (key, rest) = main
        .rsplit_once('@')
        .context("Missing @ in wireguard URI")?;
    let (host_port, query) = split_query(rest);
    let (address, port) = parse_host_port(host_port)?;

    let mut profile = ProfileItem::new(ConfigType::WireGuard, address, port);
    profile.password = url_decode(key);
    profile.remarks = url_decode(&remarks);
    for (key, value) in query_pairs(&query) {
        match key.to_ascii_lowercase().as_str() {
            "publickey" => profile.public_key = Some(value),
            "presharedkey" => profile.wg_preshared_key = Some(value),
            "address" => profile.wg_address = Some(value),
            "reserved" => profile.wg_reserved = Some(value),
            "mtu" => profile.wg_mtu = value.parse().ok(),
            "keepalive" => profile.wg_keepalive = value.parse().ok(),
            _ => {}
        }
    }
    if profile.public_key.is_none() {
        bail!("wireguard link has no publickey");
    }
    Ok(profile)
}

fn to_wireguard_link(profile: &ProfileItem) -> Result<String> {
    let opt = |v: &Option<String>| v.clone().unwrap_or_default();
    Ok(build_link(
        "wireguard",
        &url_encode(&profile.password),
        profile,
        &[
            ("publickey", opt(&profile.public_key)),
            ("presharedkey", opt(&profile.wg_preshared_key)),
            ("address", opt(&profile.wg_address)),
            ("reserved", opt(&profile.wg_reserved)),
            (
                "mtu",
                profile.wg_mtu.map(|m| m.to_string()).unwrap_or_default(),
            ),
            (
                "keepalive",
                profile
                    .wg_keepalive
                    .map(|k| k.to_string())
                    .unwrap_or_default(),
            ),
        ],
    ))
}

// --- SOCKS ---

fn parse_socks(uri: &str) -> Result<ProfileItem> {
    let without_scheme = uri
        .strip_prefix("socks5://")
        .or_else(|| uri.strip_prefix("socks://"))
        .context("Invalid socks URI")?;
    let (main, remarks) = split_fragment(without_scheme);
    let (userinfo, rest) = match main.rsplit_once('@') {
        Some((u, r)) => (url_decode(u), r),
        None => (String::new(), main),
    };
    let (host_port, _) = split_query(rest);
    let (address, port) = parse_host_port(host_port)?;

    let mut profile = ProfileItem::new(ConfigType::Socks, address, port);
    profile.remarks = url_decode(&remarks);
    let userinfo = if userinfo.contains(':') {
        userinfo
    } else {
        base64_util::decode_flexible(&userinfo).unwrap_or_default()
    };
    if let Some((user, pass)) = userinfo.split_once(':') {
        if !user.is_empty() {
            profile.username = Some(user.to_string());
            profile.password = pass.to_string();
        }
    }
    Ok(profile)
}

fn to_socks_link(profile: &ProfileItem) -> Result<String> {
    let userinfo = format!(
        "{}:{}",
        profile.username.as_deref().unwrap_or_default(),
        profile.password
    );
    Ok(build_link(
        "socks",
        &base64_util::encode_url_safe(&userinfo),
        profile,
        &[],
    ))
}

// --- Helpers ---

fn parse_network(s: &str) -> Network {
    match s.to_lowercase().as_str() {
        "tcp" => Network::Tcp,
        "kcp" | "mkcp" => Network::Kcp,
        "ws" | "websocket" => Network::Ws,
        "h2" | "http" => Network::H2,
        "httpupgrade" => Network::HttpUpgrade,
        "quic" => Network::Quic,
        "grpc" | "gun" => Network::Grpc,
        "xhttp" | "splithttp" => Network::Xhttp,
        _ => Network::Tcp,
    }
}

fn split_fragment(s: &str) -> (&str, String) {
    if let Some((main, fragment)) = s.split_once('#') {
        (main, fragment.to_string())
    } else {
        (s, String::new())
    }
}

fn split_query(s: &str) -> (&str, String) {
    if let Some((host, query)) = s.split_once('?') {
        (host, query.to_string())
    } else {
        (s, String::new())
    }
}

pub fn parse_host_port(s: &str) -> Result<(String, u16)> {
    let s = s.trim_end_matches('/');
    // Handle [ipv6]:port
    if let Some(rest) = s.strip_prefix('[') {
        let (ipv6, port_str) = rest
            .split_once("]:")
            .context("Invalid IPv6 address format")?;
        let port: u16 = port_str.parse().context("Invalid port number")?;
        return Ok((ipv6.to_string(), port));
    }

    let (host, port_str) = s.rsplit_once(':').context("Missing port")?;
    let port: u16 = port_str.parse().context("Invalid port number")?;
    Ok((host.to_string(), port))
}

fn apply_query_params(profile: &mut ProfileItem, query: &str) {
    for (key, value) in query_pairs(query) {
        match key {
            "type" => profile.network = parse_network(&value),
            "security" => {
                profile.stream_security = match value.as_str() {
                    "tls" => StreamSecurity::Tls,
                    "reality" => StreamSecurity::Reality,
                    _ => StreamSecurity::None,
                };
            }
            "sni" | "serverName" | "peer" => profile.sni = Some(value),
            "alpn" => profile.alpn = Some(value),
            "fp" | "fingerprint" => profile.fingerprint = Some(value),
            "host" => profile.host = Some(value),
            "path" | "serviceName" | "seed" => profile.path = Some(value),
            "authority" => profile.grpc_authority = Some(value),
            "headerType" | "mode" => profile.header_type = Some(value),
            "pbk" => profile.public_key = Some(value),
            "sid" => profile.short_id = Some(value),
            "spx" => profile.spider_x = Some(value),
            "pqv" => profile.mldsa65_verify = Some(value),
            "pcs" => profile.pinned_cert_sha256 = Some(value),
            "ech" => profile.ech = Some(value),
            "extra" => profile.xhttp_extra = Some(value),
            "encryption" if value != "none" => profile.encryption = Some(value),
            "allowInsecure" | "insecure" => profile.allow_insecure = is_true(&value),
            "flow" => profile.flow = Some(value),
            _ => {}
        }
    }
}

fn build_query_params(profile: &ProfileItem) -> Vec<(&'static str, String)> {
    let opt = |v: &Option<String>| v.clone().unwrap_or_default();
    let path_key = match profile.network {
        Network::Grpc => "serviceName",
        Network::Kcp => "seed",
        _ => "path",
    };
    let mode_key = match profile.network {
        Network::Grpc | Network::Xhttp => "mode",
        _ => "headerType",
    };
    vec![
        ("type", profile.network.to_string()),
        ("security", profile.stream_security.to_string()),
        ("sni", opt(&profile.sni)),
        ("alpn", opt(&profile.alpn)),
        ("fp", opt(&profile.fingerprint)),
        ("host", opt(&profile.host)),
        (path_key, opt(&profile.path)),
        ("authority", opt(&profile.grpc_authority)),
        (mode_key, opt(&profile.header_type)),
        ("extra", opt(&profile.xhttp_extra)),
        ("pbk", opt(&profile.public_key)),
        ("sid", opt(&profile.short_id)),
        ("spx", opt(&profile.spider_x)),
        ("pqv", opt(&profile.mldsa65_verify)),
        ("pcs", opt(&profile.pinned_cert_sha256)),
        ("ech", opt(&profile.ech)),
        ("allowInsecure", insecure_flag(profile)),
        ("flow", opt(&profile.flow)),
    ]
}

fn non_empty_str(v: &serde_json::Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(|s| s.to_string())
}

fn url_decode(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}

const UNRESERVED: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

fn url_encode(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, UNRESERVED).to_string()
}

fn uri_host(address: &str) -> String {
    if address.contains(':') {
        format!("[{}]", address)
    } else {
        address.to_string()
    }
}

fn is_true(value: &str) -> bool {
    value == "1" || value == "true"
}

fn query_pairs(query: &str) -> impl Iterator<Item = (&str, String)> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (k, url_decode(v)))
        .filter(|(_, v)| !v.is_empty())
}

fn build_link(
    scheme: &str,
    userinfo: &str,
    profile: &ProfileItem,
    params: &[(&str, String)],
) -> String {
    let query: Vec<String> = params
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| format!("{}={}", k, url_encode(v)))
        .collect();
    format!(
        "{}://{}@{}:{}{}{}#{}",
        scheme,
        userinfo,
        uri_host(&profile.address),
        profile.port,
        if query.is_empty() { "" } else { "?" },
        query.join("&"),
        url_encode(&profile.remarks)
    )
}

/// Renders a QR code with block characters, dark on light so that phones can read it.
pub fn qr_text(link: &str) -> Result<String> {
    let code = QrCode::with_error_correction_level(link, qrcode::EcLevel::L)
        .ok()
        .context("The link is too long for a QR code")?;
    Ok(code
        .render::<Dense1x2>()
        .dark_color(Dense1x2::Dark)
        .light_color(Dense1x2::Light)
        .build())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::profile::CoreType;
    use crate::utils::base64_util;

    // --- VLESS ---

    #[test]
    fn test_parse_vless_ws_tls() {
        let link = "vless://test-uuid@example.com:443?type=ws&security=tls&sni=example.com&path=/ws#TestServer";
        let profile = parse(link).unwrap();
        assert_eq!(profile.config_type, ConfigType::VLESS);
        assert_eq!(profile.address, "example.com");
        assert_eq!(profile.port, 443);
        assert_eq!(profile.password, "test-uuid");
        assert_eq!(profile.network, Network::Ws);
        assert_eq!(profile.stream_security, StreamSecurity::Tls);
        assert_eq!(profile.sni.as_deref(), Some("example.com"));
        assert_eq!(profile.path.as_deref(), Some("/ws"));
        assert_eq!(profile.remarks, "TestServer");
    }

    #[test]
    fn test_parse_vless_tcp_reality() {
        let link = "vless://uuid-here@1.2.3.4:443?type=tcp&security=reality&sni=www.google.com&fp=chrome&pbk=publickey123&sid=ab01#Reality";
        let profile = parse(link).unwrap();
        assert_eq!(profile.config_type, ConfigType::VLESS);
        assert_eq!(profile.network, Network::Tcp);
        assert_eq!(profile.stream_security, StreamSecurity::Reality);
        assert_eq!(profile.fingerprint.as_deref(), Some("chrome"));
        assert_eq!(profile.public_key.as_deref(), Some("publickey123"));
        assert_eq!(profile.short_id.as_deref(), Some("ab01"));
    }

    #[test]
    fn test_parse_vless_grpc() {
        let link = "vless://uuid@example.com:443?type=grpc&security=tls&sni=example.com&serviceName=myservice#gRPC";
        let profile = parse(link).unwrap();
        assert_eq!(profile.network, Network::Grpc);
        assert_eq!(profile.path.as_deref(), Some("myservice"));
    }

    #[test]
    fn test_parse_vless_no_remarks() {
        let link = "vless://uuid@example.com:443?type=tcp&security=none";
        let profile = parse(link).unwrap();
        assert_eq!(profile.remarks, "");
        assert_eq!(profile.label(), "example.com:443");
    }

    // --- VMess ---

    #[test]
    fn test_parse_vmess() {
        let vmess_json = serde_json::json!({
            "v": "2",
            "ps": "VMess Server",
            "add": "vmess.example.com",
            "port": "443",
            "id": "vmess-uuid-here",
            "aid": "0",
            "scy": "auto",
            "net": "ws",
            "type": "none",
            "host": "vmess.example.com",
            "path": "/vmess-ws",
            "tls": "tls",
            "sni": "vmess.example.com"
        });
        let encoded = base64_util::encode(&vmess_json.to_string());
        let link = format!("vmess://{}", encoded);

        let profile = parse(&link).unwrap();
        assert_eq!(profile.config_type, ConfigType::VMess);
        assert_eq!(profile.address, "vmess.example.com");
        assert_eq!(profile.port, 443);
        assert_eq!(profile.password, "vmess-uuid-here");
        assert_eq!(profile.remarks, "VMess Server");
        assert_eq!(profile.network, Network::Ws);
        assert_eq!(profile.stream_security, StreamSecurity::Tls);
        assert_eq!(profile.host.as_deref(), Some("vmess.example.com"));
        assert_eq!(profile.path.as_deref(), Some("/vmess-ws"));
    }

    #[test]
    fn test_parse_vmess_port_as_number() {
        let vmess_json = serde_json::json!({
            "v": "2",
            "ps": "Test",
            "add": "1.2.3.4",
            "port": 8080,
            "id": "uuid",
            "net": "tcp",
            "tls": ""
        });
        let encoded = base64_util::encode(&vmess_json.to_string());
        let link = format!("vmess://{}", encoded);

        let profile = parse(&link).unwrap();
        assert_eq!(profile.port, 8080);
        assert_eq!(profile.stream_security, StreamSecurity::None);
    }

    // --- Shadowsocks ---

    #[test]
    fn test_parse_ss_sip002() {
        let userinfo = base64_util::encode("aes-256-gcm:mypassword");
        let link = format!("ss://{}@ss.example.com:8388#SS%20Server", userinfo);

        let profile = parse(&link).unwrap();
        assert_eq!(profile.config_type, ConfigType::Shadowsocks);
        assert_eq!(profile.address, "ss.example.com");
        assert_eq!(profile.port, 8388);
        assert_eq!(profile.username.as_deref(), Some("aes-256-gcm"));
        assert_eq!(profile.password, "mypassword");
        assert_eq!(profile.remarks, "SS Server");
    }

    #[test]
    fn test_parse_ss_legacy() {
        let payload = base64_util::encode("chacha20-ietf-poly1305:pass123@1.2.3.4:9999");
        let link = format!("ss://{}#Legacy", payload);

        let profile = parse(&link).unwrap();
        assert_eq!(profile.config_type, ConfigType::Shadowsocks);
        assert_eq!(profile.address, "1.2.3.4");
        assert_eq!(profile.port, 9999);
        assert_eq!(profile.username.as_deref(), Some("chacha20-ietf-poly1305"));
        assert_eq!(profile.password, "pass123");
    }

    // --- Trojan ---

    #[test]
    fn test_parse_trojan_basic() {
        let link = "trojan://password123@trojan.example.com:443?sni=trojan.example.com#MyTrojan";
        let profile = parse(link).unwrap();
        assert_eq!(profile.config_type, ConfigType::Trojan);
        assert_eq!(profile.address, "trojan.example.com");
        assert_eq!(profile.port, 443);
        assert_eq!(profile.password, "password123");
        assert_eq!(profile.stream_security, StreamSecurity::Tls);
        assert_eq!(profile.sni.as_deref(), Some("trojan.example.com"));
        assert_eq!(profile.remarks, "MyTrojan");
    }

    #[test]
    fn test_parse_trojan_ws() {
        let link = "trojan://pass@example.com:443?type=ws&security=tls&path=/trojan-ws&sni=example.com#TrojanWS";
        let profile = parse(link).unwrap();
        assert_eq!(profile.network, Network::Ws);
        assert_eq!(profile.path.as_deref(), Some("/trojan-ws"));
    }

    // --- Roundtrip ---

    #[test]
    fn test_roundtrip_vless() {
        let link = "vless://test-uuid@example.com:443?type=ws&security=tls&sni=example.com&path=%2Fws#Test";
        let profile = parse(link).unwrap();
        let exported = to_link(&profile).unwrap();
        let re_parsed = parse(&exported).unwrap();
        assert_eq!(profile.address, re_parsed.address);
        assert_eq!(profile.port, re_parsed.port);
        assert_eq!(profile.password, re_parsed.password);
        assert_eq!(profile.network, re_parsed.network);
        assert_eq!(profile.stream_security, re_parsed.stream_security);
    }

    #[test]
    fn test_roundtrip_trojan() {
        let link = "trojan://mypass@example.com:443?type=tcp&security=tls&sni=example.com#Trojan";
        let profile = parse(link).unwrap();
        let exported = to_link(&profile).unwrap();
        let re_parsed = parse(&exported).unwrap();
        assert_eq!(profile.password, re_parsed.password);
        assert_eq!(profile.address, re_parsed.address);
        assert_eq!(profile.port, re_parsed.port);
    }

    #[test]
    fn test_roundtrip_ss() {
        let userinfo = base64_util::encode("aes-256-gcm:testpass");
        let link = format!("ss://{}@1.2.3.4:8388#TestSS", userinfo);
        let profile = parse(&link).unwrap();
        let exported = to_link(&profile).unwrap();
        let re_parsed = parse(&exported).unwrap();
        assert_eq!(profile.username, re_parsed.username);
        assert_eq!(profile.password, re_parsed.password);
        assert_eq!(profile.address, re_parsed.address);
    }

    #[test]
    fn test_roundtrip_vmess() {
        let vmess_json = serde_json::json!({
            "v": "2", "ps": "Test", "add": "1.2.3.4",
            "port": "443", "id": "uuid-test", "net": "ws",
            "host": "example.com", "path": "/ws", "tls": "tls",
            "sni": "example.com"
        });
        let encoded = base64_util::encode(&vmess_json.to_string());
        let link = format!("vmess://{}", encoded);
        let profile = parse(&link).unwrap();
        let exported = to_link(&profile).unwrap();
        let re_parsed = parse(&exported).unwrap();
        assert_eq!(profile.address, re_parsed.address);
        assert_eq!(profile.password, re_parsed.password);
        assert_eq!(profile.network, re_parsed.network);
    }

    // --- Error cases ---

    #[test]
    fn test_parse_invalid_protocol() {
        assert!(parse("http://example.com").is_err());
    }

    #[test]
    fn test_parse_empty_string() {
        assert!(parse("").is_err());
    }

    #[test]
    fn test_parse_multiple_links() {
        let text = "vless://uuid@a.com:443?type=tcp&security=none#A\nvless://uuid@b.com:443?type=tcp&security=none#B\n\n";
        let results: Vec<Result<ProfileItem>> =
            text.lines().filter(|l| !l.is_empty()).map(parse).collect();
        assert_eq!(results.len(), 2);
        assert!(results[0].is_ok());
        assert!(results[1].is_ok());
        assert_eq!(results[0].as_ref().unwrap().remarks, "A");
        assert_eq!(results[1].as_ref().unwrap().remarks, "B");
    }

    // --- Hysteria2 ---

    #[test]
    fn test_parse_hy2_basic() {
        let link = "hy2://mypassword@hy2.example.com:443?sni=hy2.example.com#MyHy2";
        let profile = parse(link).unwrap();
        assert_eq!(profile.config_type, ConfigType::Hysteria2);
        assert_eq!(profile.address, "hy2.example.com");
        assert_eq!(profile.port, 443);
        assert_eq!(profile.password, "mypassword");
        assert_eq!(profile.stream_security, StreamSecurity::Tls);
        assert_eq!(profile.sni.as_deref(), Some("hy2.example.com"));
        assert_eq!(profile.remarks, "MyHy2");
        assert_eq!(profile.effective_core(CoreType::Xray), CoreType::Singbox);
    }

    #[test]
    fn test_parse_hy2_with_obfs() {
        let link = "hy2://pass@host.com:443?sni=host.com&obfs=salamander&obfs-password=secret#Obfs";
        let profile = parse(link).unwrap();
        assert_eq!(profile.obfs.as_deref(), Some("salamander"));
        assert_eq!(profile.obfs_password.as_deref(), Some("secret"));
    }

    #[test]
    fn test_parse_hysteria2_prefix() {
        let link = "hysteria2://pass@host.com:443?sni=host.com#Test";
        let profile = parse(link).unwrap();
        assert_eq!(profile.config_type, ConfigType::Hysteria2);
        assert_eq!(profile.password, "pass");
    }

    #[test]
    fn test_roundtrip_hy2() {
        let link = "hy2://mypass@hy2.example.com:443?sni=hy2.example.com#TestHy2";
        let profile = parse(link).unwrap();
        let exported = to_link(&profile).unwrap();
        let re_parsed = parse(&exported).unwrap();
        assert_eq!(profile.address, re_parsed.address);
        assert_eq!(profile.port, re_parsed.port);
        assert_eq!(profile.password, re_parsed.password);
        assert_eq!(profile.config_type, re_parsed.config_type);
    }

    #[test]
    fn hy2_pin_is_kept_and_needs_xray() {
        let link = "hy2://pass@h.com/?insecure=1&pinSHA256=BA:88:45#Pin";
        let profile = parse(link).unwrap();
        assert_eq!(profile.port, 443);
        assert_eq!(profile.pinned_cert_sha256.as_deref(), Some("BA8845"));
        assert_eq!(profile.effective_core(CoreType::Singbox), CoreType::Xray);
        let again = parse(&to_link(&profile).unwrap()).unwrap();
        assert!(profile.same_endpoint(&again));
    }

    #[test]
    fn hy2_port_is_optional() {
        for (host, address, port) in [
            ("h.com", "h.com", 443),
            ("h.com:8443/", "h.com", 8443),
            ("[2001:db8::1]", "2001:db8::1", 443),
            ("[2001:db8::1]:8443", "2001:db8::1", 8443),
        ] {
            let profile = parse(&format!("hysteria2://pass@{}?sni=h.com", host)).unwrap();
            assert_eq!((profile.address.as_str(), profile.port), (address, port));
        }
        assert!(parse("hy2://pass@h.com:x").is_err());
    }

    // --- TUIC ---

    #[test]
    fn test_parse_tuic_basic() {
        let link = "tuic://uuid-here:password@tuic.example.com:443?sni=tuic.example.com&congestion_control=bbr&udp_relay_mode=native#MyTUIC";
        let profile = parse(link).unwrap();
        assert_eq!(profile.config_type, ConfigType::Tuic);
        assert_eq!(profile.address, "tuic.example.com");
        assert_eq!(profile.port, 443);
        assert_eq!(profile.uuid.as_deref(), Some("uuid-here"));
        assert_eq!(profile.password, "password");
        assert_eq!(profile.stream_security, StreamSecurity::Tls);
        assert_eq!(profile.congestion_control.as_deref(), Some("bbr"));
        assert_eq!(profile.udp_relay_mode.as_deref(), Some("native"));
        assert_eq!(profile.remarks, "MyTUIC");
        assert_eq!(profile.effective_core(CoreType::Xray), CoreType::Singbox);
    }

    #[test]
    fn test_roundtrip_tuic() {
        let link =
            "tuic://uuid@tuic.example.com:443?sni=tuic.example.com&congestion_control=bbr#TestTUIC";
        let profile = parse(link).unwrap();
        let exported = to_link(&profile).unwrap();
        let re_parsed = parse(&exported).unwrap();
        assert_eq!(profile.address, re_parsed.address);
        assert_eq!(profile.port, re_parsed.port);
        assert_eq!(profile.config_type, re_parsed.config_type);
    }

    #[test]
    fn test_parse_multiple_with_hy2() {
        let text =
            "vless://uuid@a.com:443?type=tcp&security=none#A\nhy2://pass@b.com:443?sni=b.com#B\n";
        let results: Vec<Result<ProfileItem>> =
            text.lines().filter(|l| !l.is_empty()).map(parse).collect();
        assert_eq!(results.len(), 2);
        assert!(results[0].is_ok());
        assert!(results[1].is_ok());
        assert_eq!(results[0].as_ref().unwrap().config_type, ConfigType::VLESS);
        assert_eq!(
            results[1].as_ref().unwrap().config_type,
            ConfigType::Hysteria2
        );
    }

    // --- VLESS flow ---

    #[test]
    fn test_parse_vless_flow_vision() {
        let link = "vless://uuid-here@1.2.3.4:443?type=tcp&security=reality&flow=xtls-rprx-vision&fp=chrome&pbk=pk&sid=ab#Vision";
        let profile = parse(link).unwrap();
        assert_eq!(profile.config_type, ConfigType::VLESS);
        assert_eq!(profile.flow.as_deref(), Some("xtls-rprx-vision"));
    }

    #[test]
    fn test_parse_vless_no_flow() {
        let link = "vless://uuid@1.2.3.4:443?type=tcp&security=tls&sni=example.com#NoFlow";
        let profile = parse(link).unwrap();
        assert_eq!(profile.flow, None);
    }

    #[test]
    fn test_roundtrip_vless_flow() {
        let link = "vless://test-uuid@1.2.3.4:443?type=tcp&security=reality&flow=xtls-rprx-vision&fp=chrome&pbk=mypubkey&sid=short01#FlowTest";
        let profile = parse(link).unwrap();
        assert_eq!(profile.flow.as_deref(), Some("xtls-rprx-vision"));
        let exported = to_link(&profile).unwrap();
        let re_parsed = parse(&exported).unwrap();
        assert_eq!(re_parsed.flow.as_deref(), Some("xtls-rprx-vision"));
    }

    // --- xhttp ---

    #[test]
    fn test_parse_vless_xhttp() {
        let link = "vless://uuid@example.com:443?type=xhttp&security=tls&sni=example.com&path=/xhttp&mode=stream#XhttpTest";
        let profile = parse(link).unwrap();
        assert_eq!(profile.config_type, ConfigType::VLESS);
        assert_eq!(profile.network, Network::Xhttp);
        assert_eq!(profile.stream_security, StreamSecurity::Tls);
        assert_eq!(profile.sni.as_deref(), Some("example.com"));
        assert_eq!(profile.path.as_deref(), Some("/xhttp"));
        assert_eq!(profile.header_type.as_deref(), Some("stream"));
    }

    #[test]
    fn test_parse_splithttp_alias() {
        let link =
            "vless://uuid@example.com:443?type=splithttp&security=tls&sni=example.com#Splithttp";
        let profile = parse(link).unwrap();
        assert_eq!(profile.network, Network::Xhttp);
    }

    #[test]
    fn test_roundtrip_vless_xhttp() {
        let link = "vless://test-uuid@example.com:443?type=xhttp&security=tls&sni=example.com&path=%2Fxhttp&mode=stream#XhttpRoundtrip";
        let profile = parse(link).unwrap();
        assert_eq!(profile.network, Network::Xhttp);
        assert_eq!(profile.header_type.as_deref(), Some("stream"));
        let exported = to_link(&profile).unwrap();
        assert!(exported.contains("type=xhttp"));
        assert!(exported.contains("mode=stream"));
        let re_parsed = parse(&exported).unwrap();
        assert_eq!(re_parsed.network, Network::Xhttp);
        assert_eq!(re_parsed.path.as_deref(), Some("/xhttp"));
        assert_eq!(re_parsed.header_type.as_deref(), Some("stream"));
    }
}
