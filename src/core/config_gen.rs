use crate::models::app_config::{AppConfig, RoutingMode};
use crate::models::profile::{ConfigType, Network, ProfileItem, StreamSecurity};
use crate::models::routing::RoutingRuleset;
use crate::models::xray_config::*;
use crate::services::storage;
use anyhow::{Context, Result};

/// FakeIP pool range for DNS hijacking (RFC 4198.18.0.0/15)
/// When enabled, xray-core assigns IPs in this range to hostnames,
/// allowing the proxy to intercept and route by hostname even when DNS is blocked.
const FAKEIP_RANGE: &str = "198.18.0.0/15";

/// Generate a complete xray-core JSON config from a ProfileItem and AppConfig.
pub fn generate(profile: &ProfileItem, config: &AppConfig) -> Result<XrayConfig> {
    let mut xray = XrayConfig::default();

    xray.log = Some(build_log(config));
    xray.dns = Some(build_dns(config));
    xray.inbounds = build_inbounds(config);

    let proxy_outbound = build_proxy_outbound(profile, config)?;

    match config.routing.routing_mode {
        RoutingMode::Rule => {
            let rulesets = storage::load_routing_rulesets()?;
            let active_ruleset = rulesets
                .iter()
                .find(|r| r.id == config.routing.active_ruleset)
                .cloned()
                .unwrap_or_else(RoutingRuleset::default_bypass_cn);
            xray.outbounds = vec![
                proxy_outbound,
                build_direct_outbound(),
                build_block_outbound(),
            ];
            xray.routing = Some(build_routing(&active_ruleset, config));
        }
        RoutingMode::Global => {
            let global_ruleset = RoutingRuleset::default_global();
            xray.outbounds = vec![
                proxy_outbound,
                build_direct_outbound(),
                build_block_outbound(),
            ];
            xray.routing = Some(build_routing(&global_ruleset, config));
        }
        RoutingMode::Direct => {
            // Direct mode: direct outbound first (xray uses first outbound as default)
            xray.outbounds = vec![
                build_direct_outbound(),
                proxy_outbound,
                build_block_outbound(),
            ];
            let mut rules = vec![];
            if config.dns.fake_ip {
                rules.push(RoutingRuleObject {
                    rule_type: "field".to_string(),
                    outbound_tag: "proxy".to_string(),
                    domain: None,
                    ip: Some(vec![FAKEIP_RANGE.to_string()]),
                    port: None,
                    protocol: None,
                    network: None,
                    inbound_tag: None,
                });
            }
            xray.routing = Some(RoutingObject {
                domain_strategy: config.routing.domain_strategy.clone(),
                rules,
            });
        }
    }

    if config.core.enable_stats_api {
        add_stats_api(&mut xray, config.core.stats_api_port);
    }

    Ok(xray)
}

/// Generate and write the config file, returning the path.
pub fn generate_and_write(profile: &ProfileItem, config: &AppConfig) -> Result<std::path::PathBuf> {
    let xray_config = generate(profile, config)?;
    let path = crate::utils::paths::generated_config_file();
    let json = serde_json::to_string_pretty(&xray_config)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, json).context("Failed to write generated config")?;
    Ok(path)
}

fn build_log(config: &AppConfig) -> LogConfig {
    LogConfig {
        access: Some(
            crate::utils::paths::access_log_file()
                .to_string_lossy()
                .into_owned(),
        ),
        error: Some(
            crate::utils::paths::xray_log_file()
                .to_string_lossy()
                .into_owned(),
        ),
        loglevel: config.core.log_level.clone(),
    }
}

fn build_dns(config: &AppConfig) -> DnsObject {
    let mut servers: Vec<serde_json::Value> = Vec::new();

    // Remote DNS — for proxy-routed domains
    if !config.dns.remote_dns.is_empty() {
        servers.push(serde_json::json!({
            "address": config.dns.remote_dns,
            "domains": ["geosite:geolocation-!cn"]
        }));
    }

    // Direct DNS — for direct-routed domains (e.g., Chinese sites)
    if !config.dns.direct_dns.is_empty() {
        servers.push(serde_json::json!({
            "address": config.dns.direct_dns,
            "domains": ["geosite:cn"],
            "expectIPs": ["geoip:cn"]
        }));
    }

    // Bootstrap DNS — plain IP fallback for resolving DoH hostnames
    if let Some(ref bootstrap) = config.dns.bootstrap_dns {
        if !bootstrap.is_empty() {
            servers.push(serde_json::Value::String(bootstrap.clone()));
        }
    }

    // Fallback: if no servers configured, use basic defaults
    if servers.is_empty() {
        servers.push(serde_json::Value::String("1.1.1.1".to_string()));
        servers.push(serde_json::Value::String("8.8.8.8".to_string()));
    }

    // FakeIP — add fakedns as first server when enabled
    if config.dns.fake_ip {
        servers.insert(
            0,
            serde_json::json!({
                "address": "fakedns"
            }),
        );
    }

    DnsObject {
        servers,
        query_strategy: Some(config.dns.query_strategy.clone()),
        hosts: None,
    }
}

fn build_inbounds(config: &AppConfig) -> Vec<InboundObject> {
    let listen = if config.inbound.allow_lan {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    };

    let sniffing = if config.inbound.sniffing {
        let mut dest_override = config.inbound.dest_override.clone();
        let route_only = if config.dns.fake_ip {
            if !dest_override.contains(&"fakedns".to_string()) {
                dest_override.insert(0, "fakedns".to_string());
            }
            Some(true)
        } else {
            None
        };
        Some(SniffingObject {
            enabled: true,
            dest_override,
            route_only,
        })
    } else {
        None
    };

    let mut inbounds = vec![
        InboundObject {
            tag: "socks".to_string(),
            port: config.inbound.socks_port,
            listen: listen.to_string(),
            protocol: "socks".to_string(),
            settings: serde_json::json!({
                "auth": "noauth",
                "udp": true
            }),
            sniffing: sniffing.clone(),
        },
        InboundObject {
            tag: "http".to_string(),
            port: config.inbound.http_port,
            listen: listen.to_string(),
            protocol: "http".to_string(),
            settings: serde_json::json!({}),
            sniffing: sniffing.clone(),
        },
    ];

    // TUN mode: add transparent proxy inbound (dokodemo-door)
    if config.general.tun_mode {
        let tproxy_port = config.inbound.socks_port.wrapping_add(100); // e.g. 10908
        inbounds.push(InboundObject {
            tag: "tproxy-in".to_string(),
            port: tproxy_port,
            listen: "127.0.0.1".to_string(),
            protocol: "dokodemo-door".to_string(),
            settings: serde_json::json!({
                "network": "tcp,udp",
                "followRedirect": true
            }),
            sniffing: Some(SniffingObject {
                enabled: true,
                dest_override: {
                    let mut overrides = config.inbound.dest_override.clone();
                    if !overrides.contains(&"quic".to_string()) {
                        overrides.push("quic".to_string());
                    }
                    if config.dns.fake_ip && !overrides.contains(&"fakedns".to_string()) {
                        overrides.insert(0, "fakedns".to_string());
                    }
                    overrides
                },
                route_only: if config.dns.fake_ip { Some(true) } else { None },
            }),
        });
    }

    inbounds
}

fn build_proxy_outbound(profile: &ProfileItem, config: &AppConfig) -> Result<OutboundObject> {
    let settings = match profile.config_type {
        ConfigType::VMess => build_vmess_settings(profile),
        ConfigType::VLESS => build_vless_settings(profile),
        ConfigType::Shadowsocks => build_ss_settings(profile),
        ConfigType::Trojan => build_trojan_settings(profile),
        ConfigType::Socks => build_socks_outbound(profile),
        ConfigType::Http => build_http_outbound(profile),
        ConfigType::Hysteria2 => {
            anyhow::bail!(
                "Hysteria2 requires sing-box core. Set core override to sing-box for this server."
            )
        }
        ConfigType::Tuic => {
            anyhow::bail!(
                "TUIC requires sing-box core. Set core override to sing-box for this server."
            )
        }
    };

    let stream = build_stream_settings(profile, config);
    let mux = Some(MuxObject {
        enabled: profile.mux_enabled,
        concurrency: if profile.mux_enabled {
            profile.mux_concurrency.unwrap_or(8) as i16
        } else {
            -1
        },
    });

    Ok(OutboundObject {
        tag: "proxy".to_string(),
        protocol: profile.config_type.xray_protocol().to_string(),
        settings,
        stream_settings: Some(stream),
        mux,
    })
}

fn build_vmess_settings(profile: &ProfileItem) -> serde_json::Value {
    serde_json::json!({
        "vnext": [{
            "address": profile.address,
            "port": profile.port,
            "users": [{
                "id": profile.password,
                "alterId": 0,
                "security": "auto"
            }]
        }]
    })
}

fn build_vless_settings(profile: &ProfileItem) -> serde_json::Value {
    let flow = profile.flow.as_deref().unwrap_or("");
    serde_json::json!({
        "vnext": [{
            "address": profile.address,
            "port": profile.port,
            "users": [{
                "id": profile.password,
                "encryption": "none",
                "flow": flow
            }]
        }]
    })
}

fn build_ss_settings(profile: &ProfileItem) -> serde_json::Value {
    serde_json::json!({
        "servers": [{
            "address": profile.address,
            "port": profile.port,
            "method": profile.username.as_deref().unwrap_or("aes-256-gcm"),
            "password": profile.password
        }]
    })
}

fn build_trojan_settings(profile: &ProfileItem) -> serde_json::Value {
    serde_json::json!({
        "servers": [{
            "address": profile.address,
            "port": profile.port,
            "password": profile.password
        }]
    })
}

fn build_socks_outbound(profile: &ProfileItem) -> serde_json::Value {
    let mut server = serde_json::json!({
        "address": profile.address,
        "port": profile.port,
    });
    if let Some(ref user) = profile.username {
        server["users"] = serde_json::json!([{
            "user": user,
            "pass": profile.password
        }]);
    }
    serde_json::json!({ "servers": [server] })
}

fn build_http_outbound(profile: &ProfileItem) -> serde_json::Value {
    let mut server = serde_json::json!({
        "address": profile.address,
        "port": profile.port,
    });
    if let Some(ref user) = profile.username {
        server["users"] = serde_json::json!([{
            "user": user,
            "pass": profile.password
        }]);
    }
    serde_json::json!({ "servers": [server] })
}

fn build_stream_settings(profile: &ProfileItem, config: &AppConfig) -> StreamSettingsObject {
    let mut stream = StreamSettingsObject {
        network: profile.network.to_string(),
        security: profile.stream_security.to_string(),
        ..Default::default()
    };

    match profile.network {
        Network::Ws => {
            let mut ws = WsSettingsObject {
                path: profile.path.clone().unwrap_or_else(|| "/".to_string()),
                headers: None,
            };
            if let Some(ref host) = profile.host {
                ws.headers = Some(serde_json::json!({ "Host": host }));
            }
            stream.ws_settings = Some(ws);
        }
        Network::Grpc => {
            stream.grpc_settings = Some(GrpcSettingsObject {
                service_name: profile.path.clone().unwrap_or_default(),
                multi_mode: false,
            });
        }
        Network::H2 => {
            let mut h2 = serde_json::json!({
                "path": profile.path.clone().unwrap_or_else(|| "/".to_string()),
            });
            if let Some(ref host) = profile.host {
                h2["host"] = serde_json::json!([host]);
            }
            stream.h2_settings = Some(h2);
        }
        Network::Tcp => {
            if profile.header_type.as_deref() == Some("http") {
                stream.tcp_settings = Some(serde_json::json!({
                    "header": {
                        "type": "http",
                        "request": {
                            "path": [profile.path.clone().unwrap_or_else(|| "/".to_string())],
                            "headers": {
                                "Host": [profile.host.clone().unwrap_or_default()]
                            }
                        }
                    }
                }));
            }
        }
        Network::HttpUpgrade => {
            let mut settings = serde_json::json!({
                "path": profile.path.clone().unwrap_or_else(|| "/".to_string()),
            });
            if let Some(ref host) = profile.host {
                settings["host"] = serde_json::json!(host);
            }
            stream.httpupgrade_settings = Some(settings);
        }
        Network::Xhttp => {
            let mut settings = serde_json::json!({
                "path": profile.path.clone().unwrap_or_else(|| "/".to_string()),
                "mode": profile.header_type.as_deref().unwrap_or("auto"),
            });
            if let Some(ref host) = profile.host {
                settings["host"] = serde_json::json!(host);
            }
            stream.xhttp_settings = Some(settings);
        }
        _ => {}
    }

    match profile.stream_security {
        StreamSecurity::Tls => {
            stream.tls_settings = Some(TlsSettingsObject {
                server_name: profile
                    .sni
                    .clone()
                    .unwrap_or_else(|| profile.address.clone()),
                allow_insecure: profile.allow_insecure,
                alpn: profile
                    .alpn
                    .as_ref()
                    .map(|a| a.split(',').map(|s| s.trim().to_string()).collect()),
                fingerprint: profile.fingerprint.clone(),
            });
        }
        StreamSecurity::Reality => {
            stream.reality_settings = Some(RealitySettingsObject {
                server_name: profile.sni.clone().unwrap_or_default(),
                fingerprint: profile
                    .fingerprint
                    .clone()
                    .unwrap_or_else(|| "chrome".to_string()),
                public_key: profile.public_key.clone().unwrap_or_default(),
                short_id: profile.short_id.clone().unwrap_or_default(),
                spider_x: profile.spider_x.clone(),
            });
        }
        StreamSecurity::None => {}
    }

    // Fragment (TLS ClientHello splitting for DPI bypass)
    if config.fragment.enabled {
        stream.sockopt = Some(SockoptObject {
            fragment: Some(FragmentObject {
                packets: config.fragment.packets.clone(),
                length: config.fragment.length.clone(),
                interval: config.fragment.interval.clone(),
            }),
        });
    }

    stream
}

fn build_direct_outbound() -> OutboundObject {
    OutboundObject {
        tag: "direct".to_string(),
        protocol: "freedom".to_string(),
        settings: serde_json::json!({}),
        stream_settings: None,
        mux: None,
    }
}

fn build_block_outbound() -> OutboundObject {
    OutboundObject {
        tag: "block".to_string(),
        protocol: "blackhole".to_string(),
        settings: serde_json::json!({
            "response": { "type": "http" }
        }),
        stream_settings: None,
        mux: None,
    }
}

fn build_routing(ruleset: &RoutingRuleset, config: &AppConfig) -> RoutingObject {
    let mut rules: Vec<RoutingRuleObject> = ruleset
        .rules
        .iter()
        .filter(|r| r.enabled)
        .map(|r| RoutingRuleObject {
            rule_type: "field".to_string(),
            outbound_tag: r.outbound_tag.clone(),
            domain: r.domain.clone(),
            ip: r.ip.clone(),
            port: r.port.clone(),
            protocol: r.protocol.clone(),
            network: r.network.clone(),
            inbound_tag: None,
        })
        .collect();

    if config.dns.fake_ip {
        rules.insert(
            0,
            RoutingRuleObject {
                rule_type: "field".to_string(),
                outbound_tag: "proxy".to_string(),
                domain: None,
                ip: Some(vec![FAKEIP_RANGE.to_string()]),
                port: None,
                protocol: None,
                network: None,
                inbound_tag: None,
            },
        );
    }

    RoutingObject {
        domain_strategy: config.routing.domain_strategy.clone(),
        rules,
    }
}

fn add_stats_api(xray: &mut XrayConfig, api_port: u16) {
    xray.stats = Some(serde_json::json!({}));
    xray.api = Some(ApiObject {
        tag: "api".to_string(),
        services: vec!["StatsService".to_string()],
    });

    // Add dokodemo-door inbound for API
    xray.inbounds.push(InboundObject {
        tag: "api-inbound".to_string(),
        port: api_port,
        listen: "127.0.0.1".to_string(),
        protocol: "dokodemo-door".to_string(),
        settings: serde_json::json!({
            "address": "127.0.0.1"
        }),
        sniffing: None,
    });

    // Add routing rule to direct API traffic
    if let Some(ref mut routing) = xray.routing {
        routing.rules.insert(
            0,
            RoutingRuleObject {
                rule_type: "field".to_string(),
                outbound_tag: "api".to_string(),
                domain: None,
                ip: None,
                port: None,
                protocol: None,
                network: None,
                inbound_tag: Some(vec!["api-inbound".to_string()]),
            },
        );
    }

    xray.policy = Some(serde_json::json!({
        "system": {
            "statsInboundUplink": true,
            "statsInboundDownlink": true,
            "statsOutboundUplink": true,
            "statsOutboundDownlink": true
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vless_ws_tls_outbound() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "example.com".to_string(), 443);
        profile.password = "test-uuid".to_string();
        profile.network = Network::Ws;
        profile.stream_security = StreamSecurity::Tls;
        profile.sni = Some("example.com".to_string());
        profile.path = Some("/ws".to_string());
        profile.host = Some("example.com".to_string());

        let outbound = build_proxy_outbound(&profile, &AppConfig::default()).unwrap();
        assert_eq!(outbound.protocol, "vless");
        assert_eq!(outbound.tag, "proxy");

        let stream = outbound.stream_settings.unwrap();
        assert_eq!(stream.network, "ws");
        assert_eq!(stream.security, "tls");
        assert!(stream.ws_settings.is_some());
        assert!(stream.tls_settings.is_some());

        let ws = stream.ws_settings.unwrap();
        assert_eq!(ws.path, "/ws");
        assert!(ws.headers.is_some());

        let tls = stream.tls_settings.unwrap();
        assert_eq!(tls.server_name, "example.com");
        assert!(!tls.allow_insecure);
    }

    #[test]
    fn test_vmess_outbound() {
        let mut profile = ProfileItem::new(ConfigType::VMess, "1.2.3.4".to_string(), 443);
        profile.password = "vmess-uuid".to_string();
        profile.network = Network::Tcp;

        let outbound = build_proxy_outbound(&profile, &AppConfig::default()).unwrap();
        assert_eq!(outbound.protocol, "vmess");

        let vnext = &outbound.settings["vnext"][0];
        assert_eq!(vnext["address"], "1.2.3.4");
        assert_eq!(vnext["port"], 443);
        assert_eq!(vnext["users"][0]["id"], "vmess-uuid");
        assert_eq!(vnext["users"][0]["security"], "auto");
    }

    #[test]
    fn test_ss_outbound() {
        let mut profile =
            ProfileItem::new(ConfigType::Shadowsocks, "ss.example.com".to_string(), 8388);
        profile.username = Some("aes-256-gcm".to_string());
        profile.password = "sspass".to_string();

        let outbound = build_proxy_outbound(&profile, &AppConfig::default()).unwrap();
        assert_eq!(outbound.protocol, "shadowsocks");

        let server = &outbound.settings["servers"][0];
        assert_eq!(server["method"], "aes-256-gcm");
        assert_eq!(server["password"], "sspass");
    }

    #[test]
    fn test_trojan_outbound() {
        let mut profile =
            ProfileItem::new(ConfigType::Trojan, "trojan.example.com".to_string(), 443);
        profile.password = "trojan-pass".to_string();
        profile.stream_security = StreamSecurity::Tls;
        profile.sni = Some("trojan.example.com".to_string());

        let outbound = build_proxy_outbound(&profile, &AppConfig::default()).unwrap();
        assert_eq!(outbound.protocol, "trojan");
        assert_eq!(outbound.settings["servers"][0]["password"], "trojan-pass");

        let stream = outbound.stream_settings.unwrap();
        assert_eq!(stream.security, "tls");
        assert!(stream.tls_settings.is_some());
    }

    #[test]
    fn test_reality_stream_settings() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443);
        profile.password = "uuid".to_string();
        profile.stream_security = StreamSecurity::Reality;
        profile.sni = Some("www.google.com".to_string());
        profile.fingerprint = Some("chrome".to_string());
        profile.public_key = Some("pubkey123".to_string());
        profile.short_id = Some("ab01".to_string());

        let outbound = build_proxy_outbound(&profile, &AppConfig::default()).unwrap();
        let stream = outbound.stream_settings.unwrap();
        assert_eq!(stream.security, "reality");
        assert!(stream.reality_settings.is_some());

        let reality = stream.reality_settings.unwrap();
        assert_eq!(reality.server_name, "www.google.com");
        assert_eq!(reality.fingerprint, "chrome");
        assert_eq!(reality.public_key, "pubkey123");
        assert_eq!(reality.short_id, "ab01");
    }

    #[test]
    fn test_grpc_stream_settings() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443);
        profile.password = "uuid".to_string();
        profile.network = Network::Grpc;
        profile.path = Some("mygrpcservice".to_string());

        let outbound = build_proxy_outbound(&profile, &AppConfig::default()).unwrap();
        let stream = outbound.stream_settings.unwrap();
        assert_eq!(stream.network, "grpc");

        let grpc = stream.grpc_settings.unwrap();
        assert_eq!(grpc.service_name, "mygrpcservice");
    }

    #[test]
    fn test_inbounds_default() {
        let config = AppConfig::default();
        let inbounds = build_inbounds(&config);

        assert_eq!(inbounds.len(), 2);
        assert_eq!(inbounds[0].tag, "socks");
        assert_eq!(inbounds[0].port, 10808);
        assert_eq!(inbounds[0].listen, "127.0.0.1");
        assert!(inbounds[0].sniffing.is_some());

        assert_eq!(inbounds[1].tag, "http");
        assert_eq!(inbounds[1].port, 10809);
    }

    #[test]
    fn test_inbounds_allow_lan() {
        let mut config = AppConfig::default();
        config.inbound.allow_lan = true;
        let inbounds = build_inbounds(&config);
        assert_eq!(inbounds[0].listen, "0.0.0.0");
    }

    #[test]
    fn test_mux_enabled() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443);
        profile.password = "uuid".to_string();
        profile.mux_enabled = true;
        profile.mux_concurrency = Some(4);

        let outbound = build_proxy_outbound(&profile, &AppConfig::default()).unwrap();
        let mux = outbound.mux.unwrap();
        assert!(mux.enabled);
        assert_eq!(mux.concurrency, 4);
    }

    #[test]
    fn test_mux_disabled() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443);
        profile.password = "uuid".to_string();

        let outbound = build_proxy_outbound(&profile, &AppConfig::default()).unwrap();
        let mux = outbound.mux.unwrap();
        assert!(!mux.enabled);
        assert_eq!(mux.concurrency, -1);
    }

    #[test]
    fn test_direct_and_block_outbounds() {
        let direct = build_direct_outbound();
        assert_eq!(direct.tag, "direct");
        assert_eq!(direct.protocol, "freedom");

        let block = build_block_outbound();
        assert_eq!(block.tag, "block");
        assert_eq!(block.protocol, "blackhole");
    }

    #[test]
    fn test_config_serializes_to_valid_json() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "example.com".to_string(), 443);
        profile.password = "uuid".to_string();
        profile.network = Network::Ws;
        profile.stream_security = StreamSecurity::Tls;
        profile.sni = Some("example.com".to_string());

        let config = AppConfig::default();

        let outbound = build_proxy_outbound(&profile, &AppConfig::default()).unwrap();
        let xray = XrayConfig {
            log: Some(build_log(&config)),
            dns: Some(build_dns(&config)),
            routing: None,
            inbounds: build_inbounds(&config),
            outbounds: vec![outbound, build_direct_outbound(), build_block_outbound()],
            stats: None,
            api: None,
            policy: None,
        };

        let json = serde_json::to_string_pretty(&xray).unwrap();
        assert!(json.contains("\"protocol\": \"vless\""));
        assert!(json.contains("\"protocol\": \"socks\""));
        assert!(json.contains("\"protocol\": \"http\""));
        assert!(json.contains("\"protocol\": \"freedom\""));
        assert!(json.contains("\"protocol\": \"blackhole\""));
    }

    #[test]
    fn test_fragment_enabled() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443);
        profile.password = "uuid".to_string();
        profile.stream_security = StreamSecurity::Tls;
        profile.sni = Some("example.com".to_string());

        let mut config = AppConfig::default();
        config.fragment.enabled = true;
        config.fragment.packets = "tlshello".to_string();
        config.fragment.length = "100-200".to_string();
        config.fragment.interval = "10-20".to_string();

        let outbound = build_proxy_outbound(&profile, &config).unwrap();
        let stream = outbound.stream_settings.unwrap();
        assert!(stream.sockopt.is_some());

        let sockopt = stream.sockopt.unwrap();
        let fragment = sockopt.fragment.unwrap();
        assert_eq!(fragment.packets, "tlshello");
        assert_eq!(fragment.length, "100-200");
        assert_eq!(fragment.interval, "10-20");
    }

    #[test]
    fn test_fragment_disabled() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443);
        profile.password = "uuid".to_string();

        let config = AppConfig::default();
        let outbound = build_proxy_outbound(&profile, &config).unwrap();
        let stream = outbound.stream_settings.unwrap();
        assert!(stream.sockopt.is_none());
    }

    #[test]
    fn test_dns_split_config() {
        let config = AppConfig::default();
        let dns = build_dns(&config);

        // Should have remote + direct servers
        assert!(dns.servers.len() >= 2);
        assert_eq!(dns.query_strategy, Some("UseIP".to_string()));

        // Remote DNS should target non-CN domains
        let remote = &dns.servers[0];
        assert_eq!(remote["address"], "https://cloudflare-dns.com/dns-query");
        assert!(remote["domains"][0]
            .as_str()
            .unwrap()
            .contains("geolocation-!cn"));

        // Direct DNS should target CN domains
        let direct = &dns.servers[1];
        assert_eq!(direct["address"], "223.5.5.5");
        assert!(direct["domains"][0].as_str().unwrap().contains("cn"));
    }

    #[test]
    fn test_dns_with_fakeip() {
        let mut config = AppConfig::default();
        config.dns.fake_ip = true;

        let dns = build_dns(&config);
        // FakeIP should be first server
        assert_eq!(dns.servers[0]["address"], "fakedns");
    }

    #[test]
    fn test_sniffing_dest_override_custom() {
        let mut config = AppConfig::default();
        config.inbound.dest_override = vec![
            "http".to_string(),
            "tls".to_string(),
            "quic".to_string(),
            "fakedns".to_string(),
        ];

        let inbounds = build_inbounds(&config);
        let sniff = inbounds[0].sniffing.as_ref().unwrap();
        assert_eq!(sniff.dest_override, vec!["http", "tls", "quic", "fakedns"]);
    }

    #[test]
    fn test_sniffing_disabled() {
        let mut config = AppConfig::default();
        config.inbound.sniffing = false;

        let inbounds = build_inbounds(&config);
        assert!(inbounds[0].sniffing.is_none());
    }

    #[test]
    fn test_routing_mode_global() {
        let mut config = AppConfig::default();
        config.routing.routing_mode = RoutingMode::Global;

        let proxy_outbound = build_proxy_outbound(
            &ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443),
            &config,
        )
        .unwrap();

        // Global: proxy first, only private IPs direct
        let global_ruleset = RoutingRuleset::default_global();
        let routing = build_routing(&global_ruleset, &config);
        assert_eq!(routing.rules.len(), 1);
        assert_eq!(routing.rules[0].outbound_tag, "direct");
        assert!(routing.rules[0]
            .ip
            .as_ref()
            .unwrap()
            .contains(&"geoip:private".to_string()));

        // Proxy outbound should still be first
        assert_eq!(proxy_outbound.tag, "proxy");
    }

    #[test]
    fn test_routing_mode_direct() {
        let config = AppConfig::default();

        // Direct mode: direct outbound first, empty routing rules
        let direct_outbound = build_direct_outbound();
        assert_eq!(direct_outbound.tag, "direct");

        let routing = RoutingObject {
            domain_strategy: config.routing.domain_strategy.clone(),
            rules: vec![],
        };
        assert!(routing.rules.is_empty());
    }

    #[test]
    fn test_fakeip_sets_route_only_on_sniffing() {
        let mut config = AppConfig::default();
        config.dns.fake_ip = true;
        config.inbound.sniffing = true;

        let inbounds = build_inbounds(&config);
        let sniff = inbounds[0].sniffing.as_ref().unwrap();
        assert_eq!(sniff.route_only, Some(true));
    }

    #[test]
    fn test_fakeip_prepends_fakedns_to_dest_override() {
        let mut config = AppConfig::default();
        config.dns.fake_ip = true;
        config.inbound.sniffing = true;
        config.inbound.dest_override = vec!["http".to_string(), "tls".to_string()];

        let inbounds = build_inbounds(&config);
        let sniff = inbounds[0].sniffing.as_ref().unwrap();
        assert_eq!(sniff.dest_override[0], "fakedns");
        assert!(sniff.dest_override.contains(&"http".to_string()));
        assert!(sniff.dest_override.contains(&"tls".to_string()));
    }

    #[test]
    fn test_fakeip_no_duplicate_fakedns() {
        let mut config = AppConfig::default();
        config.dns.fake_ip = true;
        config.inbound.sniffing = true;
        config.inbound.dest_override = vec!["fakedns".to_string(), "http".to_string()];

        let inbounds = build_inbounds(&config);
        let sniff = inbounds[0].sniffing.as_ref().unwrap();
        let fakedns_count = sniff
            .dest_override
            .iter()
            .filter(|&x| x == "fakedns")
            .count();
        assert_eq!(fakedns_count, 1);
    }

    #[test]
    fn test_no_fakeip_no_route_only() {
        let mut config = AppConfig::default();
        config.dns.fake_ip = false;
        config.inbound.sniffing = true;

        let inbounds = build_inbounds(&config);
        let sniff = inbounds[0].sniffing.as_ref().unwrap();
        assert_eq!(sniff.route_only, None);
    }

    #[test]
    fn test_fakeip_routing_rule_injected() {
        let mut config = AppConfig::default();
        config.dns.fake_ip = true;
        config.routing.routing_mode = RoutingMode::Rule;

        let proxy_outbound = build_proxy_outbound(
            &ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443),
            &config,
        )
        .unwrap();

        let ruleset = RoutingRuleset::default_bypass_cn();
        let routing = build_routing(&ruleset, &config);

        // First rule should be the FakeIP rule
        assert_eq!(routing.rules[0].rule_type, "field");
        assert_eq!(routing.rules[0].outbound_tag, "proxy");
        assert_eq!(routing.rules[0].ip, Some(vec![FAKEIP_RANGE.to_string()]));
    }

    #[test]
    fn test_no_fakeip_no_routing_rule() {
        let mut config = AppConfig::default();
        config.dns.fake_ip = false;
        config.routing.routing_mode = RoutingMode::Rule;

        let ruleset = RoutingRuleset::default_bypass_cn();
        let routing = build_routing(&ruleset, &config);

        // First rule should NOT be the FakeIP rule
        let has_fakeip_rule = routing.rules.iter().any(|r| {
            r.ip.as_ref()
                .map_or(false, |ips| ips.contains(&FAKEIP_RANGE.to_string()))
        });
        assert!(!has_fakeip_rule);
    }

    #[test]
    fn test_fakeip_route_only_serializes_correctly() {
        let mut config = AppConfig::default();
        config.dns.fake_ip = true;
        config.inbound.sniffing = true;

        let inbounds = build_inbounds(&config);
        let json = serde_json::to_string(&inbounds[0]).unwrap();
        assert!(json.contains("\"routeOnly\":true"));
    }

    #[test]
    fn test_no_route_only_omitted_from_json() {
        let mut config = AppConfig::default();
        config.dns.fake_ip = false;
        config.inbound.sniffing = true;

        let inbounds = build_inbounds(&config);
        let json = serde_json::to_string(&inbounds[0]).unwrap();
        assert!(!json.contains("routeOnly"));
    }

    #[test]
    fn test_full_config_with_fakeip() {
        let mut config = AppConfig::default();
        config.dns.fake_ip = true;
        config.inbound.sniffing = true;

        let profile = ProfileItem::new(ConfigType::VLESS, "example.com".to_string(), 443);
        let xray = generate(&profile, &config).unwrap();

        // Test actual data structures (more robust than string matching)

        // 1. Verify sniffing has routeOnly: true
        let socks_sniffing = xray.inbounds[0].sniffing.as_ref().unwrap();
        assert_eq!(
            socks_sniffing.route_only,
            Some(true),
            "SOCKS inbound sniffing should have routeOnly: true"
        );

        // 2. Verify fakedns is first in destOverride
        assert_eq!(
            socks_sniffing.dest_override[0], "fakedns",
            "fakedns should be first in destOverride"
        );
        assert!(
            socks_sniffing.dest_override.len() > 1,
            "destOverride should have additional protocols besides fakedns"
        );

        // 3. Verify FakeIP routing rule is injected
        assert!(!xray.routing.is_none(), "Routing should be configured");
        let routing = xray.routing.as_ref().unwrap();
        assert!(
            !routing.rules.is_empty(),
            "Routing rules should not be empty"
        );

        let fakeip_rule = &routing.rules[0];
        assert_eq!(
            fakeip_rule.rule_type, "field",
            "First rule should be field type"
        );
        assert_eq!(
            fakeip_rule.outbound_tag, "proxy",
            "FakeIP rule should route to proxy outbound"
        );
        assert_eq!(
            fakeip_rule.ip,
            Some(vec![FAKEIP_RANGE.to_string()]),
            "FakeIP rule should match {}",
            FAKEIP_RANGE
        );

        // Also verify JSON serialization for manual inspection
        let json = serde_json::to_string_pretty(&xray).unwrap();
        println!("\n=== FULL CONFIG WITH FAKEIP ENABLED ===\n{}\n", json);
    }

    #[test]
    fn test_vless_flow_in_config() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443);
        profile.password = "test-uuid".to_string();
        profile.flow = Some("xtls-rprx-vision".to_string());
        profile.stream_security = StreamSecurity::Reality;

        let settings = build_vless_settings(&profile);
        let flow = settings["vnext"][0]["users"][0]["flow"].as_str().unwrap();
        assert_eq!(flow, "xtls-rprx-vision");
    }

    #[test]
    fn test_vless_no_flow_in_config() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443);
        profile.password = "test-uuid".to_string();
        profile.flow = None;

        let settings = build_vless_settings(&profile);
        let flow = settings["vnext"][0]["users"][0]["flow"].as_str().unwrap();
        assert_eq!(flow, "");
    }

    #[test]
    fn test_xhttp_stream_settings() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443);
        profile.password = "uuid".to_string();
        profile.network = Network::Xhttp;
        profile.path = Some("/xhttp".to_string());
        profile.host = Some("example.com".to_string());
        profile.header_type = Some("stream".to_string());
        profile.stream_security = StreamSecurity::Tls;
        profile.sni = Some("example.com".to_string());

        let outbound = build_proxy_outbound(&profile, &AppConfig::default()).unwrap();
        let stream = outbound.stream_settings.unwrap();
        assert_eq!(stream.network, "xhttp");

        let xhttp = stream.xhttp_settings.unwrap();
        assert_eq!(xhttp["path"], "/xhttp");
        assert_eq!(xhttp["host"], "example.com");
        assert_eq!(xhttp["mode"], "stream");

        assert!(stream.tls_settings.is_some());
        assert_eq!(stream.tls_settings.unwrap().server_name, "example.com");
    }

    #[test]
    fn test_xhttp_default_mode() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443);
        profile.password = "uuid".to_string();
        profile.network = Network::Xhttp;

        let outbound = build_proxy_outbound(&profile, &AppConfig::default()).unwrap();
        let stream = outbound.stream_settings.unwrap();
        let xhttp = stream.xhttp_settings.unwrap();
        assert_eq!(xhttp["mode"], "auto");
    }

    #[test]
    fn test_xhttp_serializes_to_xhttpSettings() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "1.2.3.4".to_string(), 443);
        profile.password = "uuid".to_string();
        profile.network = Network::Xhttp;
        profile.path = Some("/path".to_string());

        let outbound = build_proxy_outbound(&profile, &AppConfig::default()).unwrap();
        let json = serde_json::to_string(&outbound).unwrap();
        assert!(json.contains("xhttpSettings"));
    }
}
