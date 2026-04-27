use crate::models::app_config::{AppConfig, RoutingMode};
use crate::models::profile::{ConfigType, Network, ProfileItem, StreamSecurity};
use crate::models::routing::RoutingRuleset;
use crate::services::storage;
use anyhow::{bail, Result};

const FAKEIP_RANGE: &str = "198.18.0.0/15";

/// Generate a sing-box JSON config from a ProfileItem and AppConfig.
pub fn generate(profile: &ProfileItem, config: &AppConfig) -> Result<serde_json::Value> {
    let mut sb = serde_json::json!({});

    sb["log"] = build_log(config);
    sb["dns"] = build_dns(config);
    sb["inbounds"] = build_inbounds(config);

    let proxy_outbound = build_proxy_outbound(profile)?;
    let direct_outbound = serde_json::json!({ "type": "direct", "tag": "direct" });
    let block_outbound = serde_json::json!({ "type": "block", "tag": "block" });

    sb["outbounds"] = match config.routing.routing_mode {
        RoutingMode::Rule | RoutingMode::Global => {
            serde_json::json!([proxy_outbound, direct_outbound, block_outbound])
        }
        RoutingMode::Direct => {
            serde_json::json!([direct_outbound, proxy_outbound, block_outbound])
        }
    };

    sb["route"] = build_route(config)?;

    // Clash API for traffic stats
    if config.core.enable_stats_api {
        sb["experimental"] = serde_json::json!({
            "clash_api": {
                "external_controller": format!("127.0.0.1:{}", config.core.stats_api_port)
            }
        });
    }

    Ok(sb)
}

fn build_log(config: &AppConfig) -> serde_json::Value {
    let level = match config.core.log_level.as_str() {
        "debug" => "debug",
        "info" => "info",
        "warning" | "warn" => "warn",
        "error" | "none" => "error",
        _ => "warn",
    };
    serde_json::json!({
        "level": level,
        "timestamp": true,
        "output": crate::utils::paths::access_log_file().to_string_lossy().into_owned()
    })
}

fn build_dns(config: &AppConfig) -> serde_json::Value {
    let mut servers = vec![];
    let mut rules = vec![];

    // Remote DNS for proxied domains
    if !config.dns.remote_dns.is_empty() {
        servers.push(serde_json::json!({
            "tag": "remote",
            "address": config.dns.remote_dns,
            "detour": "proxy"
        }));
    }

    // Direct DNS for direct domains
    if !config.dns.direct_dns.is_empty() {
        servers.push(serde_json::json!({
            "tag": "direct-dns",
            "address": config.dns.direct_dns,
            "detour": "direct"
        }));
        rules.push(serde_json::json!({
            "rule_set": ["geosite-cn"],
            "server": "direct-dns"
        }));
    }

    if servers.is_empty() {
        servers.push(serde_json::json!({
            "tag": "default",
            "address": "1.1.1.1"
        }));
    }

    let mut dns = serde_json::json!({
        "servers": servers,
        "rules": rules
    });

    if config.dns.fake_ip {
        dns["fakeip"] = serde_json::json!({
            "enabled": true,
            "inet4_range": FAKEIP_RANGE
        });
    }

    dns
}

fn build_inbounds(config: &AppConfig) -> serde_json::Value {
    let listen = if config.inbound.allow_lan {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    };

    let mut inbounds = vec![
        serde_json::json!({
            "type": "socks",
            "tag": "socks-in",
            "listen": listen,
            "listen_port": config.inbound.socks_port,
            "sniff": config.inbound.sniffing
        }),
        serde_json::json!({
            "type": "http",
            "tag": "http-in",
            "listen": listen,
            "listen_port": config.inbound.http_port,
            "sniff": config.inbound.sniffing
        }),
    ];

    if config.general.tun_mode {
        let tproxy_port = config.inbound.socks_port.wrapping_add(100);
        inbounds.push(serde_json::json!({
            "type": "redirect",
            "tag": "tproxy-in",
            "listen": "127.0.0.1",
            "listen_port": tproxy_port,
            "sniff": true
        }));
    }

    serde_json::json!(inbounds)
}

fn build_proxy_outbound(profile: &ProfileItem) -> Result<serde_json::Value> {
    match profile.config_type {
        ConfigType::VMess => build_vmess(profile),
        ConfigType::VLESS => build_vless(profile),
        ConfigType::Shadowsocks => build_ss(profile),
        ConfigType::Trojan => build_trojan(profile),
        ConfigType::Hysteria2 => build_hysteria2(profile),
        ConfigType::Tuic => build_tuic(profile),
        ConfigType::Socks => build_socks(profile),
        ConfigType::Http => build_http(profile),
    }
}

fn build_vmess(profile: &ProfileItem) -> Result<serde_json::Value> {
    let mut ob = serde_json::json!({
        "type": "vmess",
        "tag": "proxy",
        "server": profile.address,
        "server_port": profile.port,
        "uuid": profile.password,
        "security": "auto",
        "alter_id": 0
    });
    apply_transport(&mut ob, profile);
    apply_tls(&mut ob, profile);
    apply_mux(&mut ob, profile);
    Ok(ob)
}

fn build_vless(profile: &ProfileItem) -> Result<serde_json::Value> {
    let mut ob = serde_json::json!({
        "type": "vless",
        "tag": "proxy",
        "server": profile.address,
        "server_port": profile.port,
        "uuid": profile.password
    });
    apply_transport(&mut ob, profile);
    apply_tls(&mut ob, profile);
    apply_mux(&mut ob, profile);
    Ok(ob)
}

fn build_ss(profile: &ProfileItem) -> Result<serde_json::Value> {
    let method = profile.username.as_deref().unwrap_or("aes-256-gcm");
    let mut ob = serde_json::json!({
        "type": "shadowsocks",
        "tag": "proxy",
        "server": profile.address,
        "server_port": profile.port,
        "method": method,
        "password": profile.password
    });
    apply_mux(&mut ob, profile);
    Ok(ob)
}

fn build_trojan(profile: &ProfileItem) -> Result<serde_json::Value> {
    let mut ob = serde_json::json!({
        "type": "trojan",
        "tag": "proxy",
        "server": profile.address,
        "server_port": profile.port,
        "password": profile.password
    });
    apply_transport(&mut ob, profile);
    apply_tls(&mut ob, profile);
    apply_mux(&mut ob, profile);
    Ok(ob)
}

fn build_hysteria2(profile: &ProfileItem) -> Result<serde_json::Value> {
    let mut ob = serde_json::json!({
        "type": "hysteria2",
        "tag": "proxy",
        "server": profile.address,
        "server_port": profile.port,
        "password": profile.password
    });

    if let Some(ref obfs_type) = profile.obfs {
        let mut obfs = serde_json::json!({ "type": obfs_type });
        if let Some(ref obfs_pw) = profile.obfs_password {
            obfs["password"] = serde_json::json!(obfs_pw);
        }
        ob["obfs"] = obfs;
    }

    if let Some(up) = profile.up_mbps {
        ob["up_mbps"] = serde_json::json!(up);
    }
    if let Some(down) = profile.down_mbps {
        ob["down_mbps"] = serde_json::json!(down);
    }

    apply_tls(&mut ob, profile);
    Ok(ob)
}

fn build_tuic(profile: &ProfileItem) -> Result<serde_json::Value> {
    let mut ob = serde_json::json!({
        "type": "tuic",
        "tag": "proxy",
        "server": profile.address,
        "server_port": profile.port,
        "uuid": profile.password,
        "password": profile.password
    });

    if let Some(ref cc) = profile.congestion_control {
        ob["congestion_control"] = serde_json::json!(cc);
    }
    if let Some(ref udp_mode) = profile.udp_relay_mode {
        ob["udp_relay_mode"] = serde_json::json!(udp_mode);
    }

    apply_tls(&mut ob, profile);
    Ok(ob)
}

fn build_socks(profile: &ProfileItem) -> Result<serde_json::Value> {
    let mut ob = serde_json::json!({
        "type": "socks",
        "tag": "proxy",
        "server": profile.address,
        "server_port": profile.port
    });
    if let Some(ref user) = profile.username {
        ob["username"] = serde_json::json!(user);
        ob["password"] = serde_json::json!(profile.password);
    }
    Ok(ob)
}

fn build_http(profile: &ProfileItem) -> Result<serde_json::Value> {
    let mut ob = serde_json::json!({
        "type": "http",
        "tag": "proxy",
        "server": profile.address,
        "server_port": profile.port
    });
    if let Some(ref user) = profile.username {
        ob["username"] = serde_json::json!(user);
        ob["password"] = serde_json::json!(profile.password);
    }
    apply_tls(&mut ob, profile);
    Ok(ob)
}

fn apply_transport(ob: &mut serde_json::Value, profile: &ProfileItem) {
    let transport = match profile.network {
        Network::Ws => {
            let mut t = serde_json::json!({
                "type": "ws",
                "path": profile.path.as_deref().unwrap_or("/")
            });
            if let Some(ref host) = profile.host {
                t["headers"] = serde_json::json!({ "Host": host });
            }
            Some(t)
        }
        Network::Grpc => Some(serde_json::json!({
            "type": "grpc",
            "service_name": profile.path.as_deref().unwrap_or("")
        })),
        Network::H2 => {
            let mut t = serde_json::json!({
                "type": "http",
                "path": profile.path.as_deref().unwrap_or("/")
            });
            if let Some(ref host) = profile.host {
                t["host"] = serde_json::json!([host]);
            }
            Some(t)
        }
        Network::HttpUpgrade => {
            let mut t = serde_json::json!({
                "type": "httpupgrade",
                "path": profile.path.as_deref().unwrap_or("/")
            });
            if let Some(ref host) = profile.host {
                t["host"] = serde_json::json!(host);
            }
            Some(t)
        }
        Network::Xhttp => {
            let mut t = serde_json::json!({
                "type": "xhttp",
                "path": profile.path.as_deref().unwrap_or("/")
            });
            if let Some(ref host) = profile.host {
                t["host"] = serde_json::json!(host);
            }
            Some(t)
        }
        _ => None,
    };

    if let Some(t) = transport {
        ob["transport"] = t;
    }
}

fn apply_tls(ob: &mut serde_json::Value, profile: &ProfileItem) {
    match profile.stream_security {
        StreamSecurity::Tls => {
            let mut tls = serde_json::json!({
                "enabled": true,
                "server_name": profile.sni.as_deref().unwrap_or(&profile.address)
            });
            if profile.allow_insecure {
                tls["insecure"] = serde_json::json!(true);
            }
            if let Some(ref alpn) = profile.alpn {
                let alpn_list: Vec<&str> = alpn.split(',').map(|s| s.trim()).collect();
                tls["alpn"] = serde_json::json!(alpn_list);
            }
            if let Some(ref fp) = profile.fingerprint {
                tls["utls"] = serde_json::json!({ "enabled": true, "fingerprint": fp });
            }
            ob["tls"] = tls;
        }
        StreamSecurity::Reality => {
            let mut tls = serde_json::json!({
                "enabled": true,
                "server_name": profile.sni.as_deref().unwrap_or("")
            });
            let mut reality = serde_json::json!({ "enabled": true });
            if let Some(ref pbk) = profile.public_key {
                reality["public_key"] = serde_json::json!(pbk);
            }
            if let Some(ref sid) = profile.short_id {
                reality["short_id"] = serde_json::json!(sid);
            }
            tls["reality"] = reality;
            if let Some(ref fp) = profile.fingerprint {
                tls["utls"] = serde_json::json!({ "enabled": true, "fingerprint": fp });
            }
            ob["tls"] = tls;
        }
        StreamSecurity::None => {}
    }
}

fn apply_mux(ob: &mut serde_json::Value, profile: &ProfileItem) {
    if profile.mux_enabled {
        ob["multiplex"] = serde_json::json!({ "enabled": true });
    }
}

fn build_route(config: &AppConfig) -> Result<serde_json::Value> {
    let mut rules: Vec<serde_json::Value> = Vec::new();

    match config.routing.routing_mode {
        RoutingMode::Rule => {
            let rulesets = storage::load_routing_rulesets()?;
            let active_ruleset = rulesets
                .iter()
                .find(|r| r.id == config.routing.active_ruleset)
                .cloned()
                .unwrap_or_else(RoutingRuleset::default_bypass_cn);

            for rule in &active_ruleset.rules {
                if !rule.enabled {
                    continue;
                }
                let mut r = serde_json::json!({
                    "outbound": rule.outbound_tag
                });
                if let Some(ref domains) = rule.domain {
                    // Convert xray geosite format to sing-box rule_set or domain
                    let mut domain_list = vec![];
                    let mut rule_set_list = vec![];
                    for d in domains {
                        if d.starts_with("geosite:") {
                            rule_set_list.push(d.clone());
                        } else if let Some(suffix) = d.strip_prefix("domain:") {
                            domain_list.push(suffix.to_string());
                        } else if let Some(full) = d.strip_prefix("full:") {
                            domain_list.push(full.to_string());
                        } else {
                            domain_list.push(d.clone());
                        }
                    }
                    if !domain_list.is_empty() {
                        r["domain"] = serde_json::json!(domain_list);
                    }
                    if !rule_set_list.is_empty() {
                        r["rule_set"] = serde_json::json!(rule_set_list);
                    }
                }
                if let Some(ref ips) = rule.ip {
                    let mut ip_list = vec![];
                    let mut rule_set_list = vec![];
                    for ip in ips {
                        if ip.starts_with("geoip:") {
                            rule_set_list.push(ip.clone());
                        } else {
                            ip_list.push(ip.clone());
                        }
                    }
                    if !ip_list.is_empty() {
                        r["ip_cidr"] = serde_json::json!(ip_list);
                    }
                    if !rule_set_list.is_empty() {
                        if r.get("rule_set").is_some() {
                            // Append to existing
                            if let Some(arr) = r["rule_set"].as_array_mut() {
                                arr.extend(
                                    rule_set_list.into_iter().map(serde_json::Value::String),
                                );
                            }
                        } else {
                            r["rule_set"] = serde_json::json!(rule_set_list);
                        }
                    }
                }
                if let Some(ref port) = rule.port {
                    // sing-box expects port as number or array
                    if let Ok(p) = port.parse::<u16>() {
                        r["port"] = serde_json::json!([p]);
                    }
                }
                if let Some(ref protocol) = rule.protocol {
                    r["protocol"] = serde_json::json!(protocol);
                }
                if let Some(ref network) = rule.network {
                    r["network"] = serde_json::json!(network);
                }
                rules.push(r);
            }
        }
        RoutingMode::Global => {
            // Only private IPs direct
            rules.push(serde_json::json!({
                "ip_is_private": true,
                "outbound": "direct"
            }));
        }
        RoutingMode::Direct => {
            // Everything goes direct by default (direct is first outbound)
        }
    }

    if config.dns.fake_ip {
        rules.insert(
            0,
            serde_json::json!({
                "ip_cidr": [FAKEIP_RANGE],
                "outbound": "proxy"
            }),
        );
    }

    let final_outbound = match config.routing.routing_mode {
        RoutingMode::Direct => "direct",
        _ => "proxy",
    };

    Ok(serde_json::json!({
        "rules": rules,
        "final": final_outbound
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_singbox_vmess_ws_tls() {
        let mut profile = ProfileItem::new(ConfigType::VMess, "example.com".to_string(), 443);
        profile.password = "test-uuid".to_string();
        profile.network = Network::Ws;
        profile.stream_security = StreamSecurity::Tls;
        profile.sni = Some("example.com".to_string());
        profile.path = Some("/ws".to_string());
        profile.host = Some("example.com".to_string());

        let ob = build_proxy_outbound(&profile).unwrap();
        assert_eq!(ob["type"], "vmess");
        assert_eq!(ob["server"], "example.com");
        assert_eq!(ob["server_port"], 443);
        assert_eq!(ob["uuid"], "test-uuid");
        assert_eq!(ob["transport"]["type"], "ws");
        assert_eq!(ob["transport"]["path"], "/ws");
        assert_eq!(ob["tls"]["enabled"], true);
        assert_eq!(ob["tls"]["server_name"], "example.com");
    }

    #[test]
    fn test_singbox_vless_reality() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443);
        profile.password = "uuid".to_string();
        profile.stream_security = StreamSecurity::Reality;
        profile.sni = Some("www.google.com".to_string());
        profile.fingerprint = Some("chrome".to_string());
        profile.public_key = Some("pubkey123".to_string());
        profile.short_id = Some("ab01".to_string());

        let ob = build_proxy_outbound(&profile).unwrap();
        assert_eq!(ob["type"], "vless");
        assert_eq!(ob["tls"]["enabled"], true);
        assert_eq!(ob["tls"]["reality"]["enabled"], true);
        assert_eq!(ob["tls"]["reality"]["public_key"], "pubkey123");
        assert_eq!(ob["tls"]["reality"]["short_id"], "ab01");
        assert_eq!(ob["tls"]["utls"]["fingerprint"], "chrome");
    }

    #[test]
    fn test_singbox_hysteria2() {
        let mut profile =
            ProfileItem::new(ConfigType::Hysteria2, "hy2.example.com".to_string(), 443);
        profile.password = "hy2pass".to_string();
        profile.stream_security = StreamSecurity::Tls;
        profile.sni = Some("hy2.example.com".to_string());
        profile.obfs = Some("salamander".to_string());
        profile.obfs_password = Some("obfspass".to_string());
        profile.up_mbps = Some(100);
        profile.down_mbps = Some(200);

        let ob = build_proxy_outbound(&profile).unwrap();
        assert_eq!(ob["type"], "hysteria2");
        assert_eq!(ob["password"], "hy2pass");
        assert_eq!(ob["obfs"]["type"], "salamander");
        assert_eq!(ob["obfs"]["password"], "obfspass");
        assert_eq!(ob["up_mbps"], 100);
        assert_eq!(ob["down_mbps"], 200);
        assert_eq!(ob["tls"]["enabled"], true);
    }

    #[test]
    fn test_singbox_tuic() {
        let mut profile = ProfileItem::new(ConfigType::Tuic, "tuic.example.com".to_string(), 443);
        profile.password = "tuic-uuid".to_string();
        profile.stream_security = StreamSecurity::Tls;
        profile.sni = Some("tuic.example.com".to_string());
        profile.congestion_control = Some("bbr".to_string());
        profile.udp_relay_mode = Some("native".to_string());

        let ob = build_proxy_outbound(&profile).unwrap();
        assert_eq!(ob["type"], "tuic");
        assert_eq!(ob["uuid"], "tuic-uuid");
        assert_eq!(ob["congestion_control"], "bbr");
        assert_eq!(ob["udp_relay_mode"], "native");
        assert_eq!(ob["tls"]["enabled"], true);
    }

    #[test]
    fn test_singbox_ss() {
        let mut profile =
            ProfileItem::new(ConfigType::Shadowsocks, "ss.example.com".to_string(), 8388);
        profile.username = Some("aes-256-gcm".to_string());
        profile.password = "sspass".to_string();

        let ob = build_proxy_outbound(&profile).unwrap();
        assert_eq!(ob["type"], "shadowsocks");
        assert_eq!(ob["method"], "aes-256-gcm");
        assert_eq!(ob["password"], "sspass");
    }

    #[test]
    fn test_singbox_grpc_transport() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443);
        profile.password = "uuid".to_string();
        profile.network = Network::Grpc;
        profile.path = Some("myservice".to_string());

        let ob = build_proxy_outbound(&profile).unwrap();
        assert_eq!(ob["transport"]["type"], "grpc");
        assert_eq!(ob["transport"]["service_name"], "myservice");
    }

    #[test]
    fn test_singbox_mux() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443);
        profile.password = "uuid".to_string();
        profile.mux_enabled = true;

        let ob = build_proxy_outbound(&profile).unwrap();
        assert_eq!(ob["multiplex"]["enabled"], true);
    }

    #[test]
    fn test_singbox_inbounds_default() {
        let config = AppConfig::default();
        let inbounds = build_inbounds(&config);
        let arr = inbounds.as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["type"], "socks");
        assert_eq!(arr[0]["listen_port"], 10808);
        assert_eq!(arr[1]["type"], "http");
        assert_eq!(arr[1]["listen_port"], 10809);
    }

    #[test]
    fn test_singbox_fakeip_dns() {
        let mut config = AppConfig::default();
        config.dns.fake_ip = true;
        let dns = build_dns(&config);
        assert_eq!(dns["fakeip"]["enabled"], true);
        assert_eq!(dns["fakeip"]["inet4_range"], FAKEIP_RANGE);
    }
}
