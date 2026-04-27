use crate::models::profile::{ConfigType, CoreType, Network, ProfileItem, StreamSecurity};
use crate::utils::base64_util;
use anyhow::{bail, Context, Result};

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
    } else {
        bail!("Unsupported protocol in link: {}", uri)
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
        _ => bail!("Cannot export {:?} as share link", profile.config_type),
    }
}

/// Parse multiple share links (one per line).
pub fn parse_multiple(text: &str) -> Vec<Result<ProfileItem>> {
    text.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(parse)
        .collect()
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
        serde_json::Value::Number(n) => n.as_u64().unwrap_or(0) as u16,
        serde_json::Value::String(s) => s.parse().unwrap_or(0),
        _ => 0,
    };

    let mut profile = ProfileItem::new(ConfigType::VMess, address, port);
    profile.password = v["id"].as_str().unwrap_or_default().to_string();
    profile.remarks = v["ps"].as_str().unwrap_or_default().to_string();

    let net = v["net"].as_str().unwrap_or("tcp");
    profile.network = parse_network(net);
    profile.header_type = v["type"].as_str().map(|s| s.to_string());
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
    let (userinfo, rest) = main.split_once('@').context("Missing @ in vless URI")?;
    let (host_port, query) = split_query(rest);
    let (address, port) = parse_host_port(host_port)?;

    let mut profile = ProfileItem::new(ConfigType::VLESS, address, port);
    profile.password = userinfo.to_string();
    profile.remarks = url_decode(&remarks);

    apply_query_params(&mut profile, &query);

    Ok(profile)
}

fn to_vless_link(profile: &ProfileItem) -> Result<String> {
    let params = build_query_params(profile);
    let remarks = url_encode(&profile.remarks);
    Ok(format!(
        "vless://{}@{}:{}?{}#{}",
        profile.password, profile.address, profile.port, params, remarks
    ))
}

// --- Shadowsocks ---

fn parse_shadowsocks(uri: &str) -> Result<ProfileItem> {
    let without_scheme = uri.strip_prefix("ss://").context("Invalid ss URI")?;
    let (main, remarks) = split_fragment(without_scheme);

    // SIP002: base64(method:password)@address:port
    // or legacy: base64(method:password@address:port)
    if let Some((encoded, host_port)) = main.split_once('@') {
        // SIP002 format
        let decoded =
            base64_util::decode_flexible(encoded).context("Failed to decode ss base64")?;
        let (method, password) = decoded
            .split_once(':')
            .context("Invalid ss userinfo format")?;
        let (address, port) = parse_host_port(host_port)?;

        let mut profile = ProfileItem::new(ConfigType::Shadowsocks, address, port);
        profile.username = Some(method.to_string());
        profile.password = password.to_string();
        profile.remarks = url_decode(&remarks);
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
    let userinfo = format!("{}:{}", method, profile.password);
    let encoded = base64_util::encode(&userinfo);
    let remarks = url_encode(&profile.remarks);
    Ok(format!(
        "ss://{}@{}:{}#{}",
        encoded, profile.address, profile.port, remarks
    ))
}

// --- Trojan ---

fn parse_trojan(uri: &str) -> Result<ProfileItem> {
    let without_scheme = uri
        .strip_prefix("trojan://")
        .context("Invalid trojan URI")?;
    let (main, remarks) = split_fragment(without_scheme);

    let (password, rest) = main.split_once('@').context("Missing @ in trojan URI")?;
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
    let params = build_query_params(profile);
    let remarks = url_encode(&profile.remarks);
    Ok(format!(
        "trojan://{}@{}:{}?{}#{}",
        url_encode(&profile.password),
        profile.address,
        profile.port,
        params,
        remarks
    ))
}

// --- Hysteria2 ---

fn parse_hysteria2(uri: &str) -> Result<ProfileItem> {
    // Strip hy2:// or hysteria2://
    let without_scheme = if let Some(s) = uri.strip_prefix("hysteria2://") {
        s
    } else {
        uri.strip_prefix("hy2://")
            .context("Invalid hysteria2 URI")?
    };

    let (main, remarks) = split_fragment(without_scheme);
    let (password, rest) = main.split_once('@').context("Missing @ in hysteria2 URI")?;
    let (host_port, query) = split_query(rest);
    let (address, port) = parse_host_port(host_port)?;

    let mut profile = ProfileItem::new(ConfigType::Hysteria2, address, port);
    profile.password = url_decode(password);
    profile.remarks = url_decode(&remarks);
    profile.stream_security = StreamSecurity::Tls;
    profile.core_override = Some(CoreType::Singbox);

    // Parse query params
    for pair in query.split('&') {
        if let Some((key, value)) = pair.split_once('=') {
            let value = url_decode(value);
            match key {
                "sni" => profile.sni = Some(value),
                "obfs" => profile.obfs = Some(value),
                "obfs-password" | "obfs_password" => profile.obfs_password = Some(value),
                "insecure" => profile.allow_insecure = value == "1" || value == "true",
                "up" | "up_mbps" => profile.up_mbps = value.parse().ok(),
                "down" | "down_mbps" => profile.down_mbps = value.parse().ok(),
                "alpn" => profile.alpn = Some(value),
                "fp" | "fingerprint" => profile.fingerprint = Some(value),
                _ => {}
            }
        }
    }

    Ok(profile)
}

fn to_hy2_link(profile: &ProfileItem) -> Result<String> {
    let mut params = Vec::new();
    if let Some(ref sni) = profile.sni {
        params.push(format!("sni={}", url_encode(sni)));
    }
    if let Some(ref obfs) = profile.obfs {
        params.push(format!("obfs={}", url_encode(obfs)));
    }
    if let Some(ref obfs_pw) = profile.obfs_password {
        params.push(format!("obfs-password={}", url_encode(obfs_pw)));
    }
    if profile.allow_insecure {
        params.push("insecure=1".to_string());
    }
    if let Some(ref alpn) = profile.alpn {
        params.push(format!("alpn={}", url_encode(alpn)));
    }
    let query = if params.is_empty() {
        String::new()
    } else {
        format!("?{}", params.join("&"))
    };
    let remarks = url_encode(&profile.remarks);
    Ok(format!(
        "hy2://{}@{}:{}{}#{}",
        url_encode(&profile.password),
        profile.address,
        profile.port,
        query,
        remarks
    ))
}

// --- TUIC ---

fn parse_tuic(uri: &str) -> Result<ProfileItem> {
    let without_scheme = uri.strip_prefix("tuic://").context("Invalid tuic URI")?;
    let (main, remarks) = split_fragment(without_scheme);

    // tuic://uuid:password@host:port?params#remarks
    let (userinfo, rest) = main.split_once('@').context("Missing @ in tuic URI")?;
    let (host_port, query) = split_query(rest);
    let (address, port) = parse_host_port(host_port)?;

    let mut profile = ProfileItem::new(ConfigType::Tuic, address, port);
    profile.remarks = url_decode(&remarks);
    profile.stream_security = StreamSecurity::Tls;
    profile.core_override = Some(CoreType::Singbox);

    // Parse uuid:password from userinfo
    if let Some((uuid, password)) = userinfo.split_once(':') {
        profile.password = url_decode(uuid);
        // Store TUIC password separately — password field holds uuid for sing-box
        // but since our model uses password for the main auth, store uuid there
        // and use username for the TUIC password if needed
        let _ = password; // TUIC uses uuid as primary auth
    } else {
        profile.password = url_decode(userinfo);
    }

    // Parse query params
    for pair in query.split('&') {
        if let Some((key, value)) = pair.split_once('=') {
            let value = url_decode(value);
            match key {
                "sni" => profile.sni = Some(value),
                "congestion_control" => profile.congestion_control = Some(value),
                "udp_relay_mode" => profile.udp_relay_mode = Some(value),
                "alpn" => profile.alpn = Some(value),
                "fp" | "fingerprint" => profile.fingerprint = Some(value),
                "allow_insecure" | "insecure" => {
                    profile.allow_insecure = value == "1" || value == "true"
                }
                _ => {}
            }
        }
    }

    Ok(profile)
}

fn to_tuic_link(profile: &ProfileItem) -> Result<String> {
    let mut params = Vec::new();
    if let Some(ref sni) = profile.sni {
        params.push(format!("sni={}", url_encode(sni)));
    }
    if let Some(ref cc) = profile.congestion_control {
        params.push(format!("congestion_control={}", url_encode(cc)));
    }
    if let Some(ref udp) = profile.udp_relay_mode {
        params.push(format!("udp_relay_mode={}", url_encode(udp)));
    }
    if let Some(ref alpn) = profile.alpn {
        params.push(format!("alpn={}", url_encode(alpn)));
    }
    if profile.allow_insecure {
        params.push("allow_insecure=1".to_string());
    }
    let query = if params.is_empty() {
        String::new()
    } else {
        format!("?{}", params.join("&"))
    };
    let remarks = url_encode(&profile.remarks);
    Ok(format!(
        "tuic://{}:{}@{}:{}{}#{}",
        url_encode(&profile.password),
        url_encode(&profile.password),
        profile.address,
        profile.port,
        query,
        remarks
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

fn parse_host_port(s: &str) -> Result<(String, u16)> {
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
    for pair in query.split('&') {
        if let Some((key, value)) = pair.split_once('=') {
            let value = url_decode(value);
            match key {
                "type" => profile.network = parse_network(&value),
                "security" => {
                    profile.stream_security = match value.as_str() {
                        "tls" => StreamSecurity::Tls,
                        "reality" => StreamSecurity::Reality,
                        _ => StreamSecurity::None,
                    };
                }
                "sni" | "serverName" => profile.sni = Some(value),
                "alpn" => profile.alpn = Some(value),
                "fp" | "fingerprint" => profile.fingerprint = Some(value),
                "host" => profile.host = Some(value),
                "path" | "serviceName" => profile.path = Some(value),
                "headerType" => profile.header_type = Some(value),
                "pbk" => profile.public_key = Some(value),
                "sid" => profile.short_id = Some(value),
                "spx" => profile.spider_x = Some(value),
                "allowInsecure" => profile.allow_insecure = value == "1" || value == "true",
                "flow" => profile.flow = Some(value),
                "mode" => profile.header_type = Some(value),
                _ => {}
            }
        }
    }
}

fn build_query_params(profile: &ProfileItem) -> String {
    let mut params = Vec::new();
    params.push(format!("type={}", profile.network));
    params.push(format!("security={}", profile.stream_security));

    if let Some(ref sni) = profile.sni {
        params.push(format!("sni={}", url_encode(sni)));
    }
    if let Some(ref alpn) = profile.alpn {
        params.push(format!("alpn={}", url_encode(alpn)));
    }
    if let Some(ref fp) = profile.fingerprint {
        params.push(format!("fp={}", url_encode(fp)));
    }
    if let Some(ref host) = profile.host {
        params.push(format!("host={}", url_encode(host)));
    }
    if let Some(ref path) = profile.path {
        if profile.network == Network::Grpc {
            params.push(format!("serviceName={}", url_encode(path)));
        } else {
            params.push(format!("path={}", url_encode(path)));
        }
    }
    if let Some(ref ht) = profile.header_type {
        if profile.network == Network::Xhttp {
            params.push(format!("mode={}", url_encode(ht)));
        } else {
            params.push(format!("headerType={}", url_encode(ht)));
        }
    }
    if let Some(ref pbk) = profile.public_key {
        params.push(format!("pbk={}", url_encode(pbk)));
    }
    if let Some(ref sid) = profile.short_id {
        params.push(format!("sid={}", url_encode(sid)));
    }
    if let Some(ref spx) = profile.spider_x {
        params.push(format!("spx={}", url_encode(spx)));
    }
    if let Some(ref flow) = profile.flow {
        if !flow.is_empty() {
            params.push(format!("flow={}", url_encode(flow)));
        }
    }

    params.join("&")
}

fn non_empty_str(v: &serde_json::Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(|s| s.to_string())
}

fn url_decode(s: &str) -> String {
    url::form_urlencoded::parse(s.as_bytes())
        .map(|(k, v)| {
            if v.is_empty() {
                k.to_string()
            } else {
                format!("{}={}", k, v)
            }
        })
        .collect::<Vec<_>>()
        .join("")
}

fn url_encode(s: &str) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .append_key_only(s)
        .finish()
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let results = parse_multiple(text);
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
        assert_eq!(profile.core_override, Some(CoreType::Singbox));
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

    // --- TUIC ---

    #[test]
    fn test_parse_tuic_basic() {
        let link = "tuic://uuid-here:password@tuic.example.com:443?sni=tuic.example.com&congestion_control=bbr&udp_relay_mode=native#MyTUIC";
        let profile = parse(link).unwrap();
        assert_eq!(profile.config_type, ConfigType::Tuic);
        assert_eq!(profile.address, "tuic.example.com");
        assert_eq!(profile.port, 443);
        assert_eq!(profile.password, "uuid-here");
        assert_eq!(profile.stream_security, StreamSecurity::Tls);
        assert_eq!(profile.congestion_control.as_deref(), Some("bbr"));
        assert_eq!(profile.udp_relay_mode.as_deref(), Some("native"));
        assert_eq!(profile.remarks, "MyTUIC");
        assert_eq!(profile.core_override, Some(CoreType::Singbox));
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
        let results = parse_multiple(text);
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
