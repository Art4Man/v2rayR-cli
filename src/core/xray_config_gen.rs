use crate::core::plan::{Plan, Target};
use crate::models::app_config::{AppConfig, RoutingMode};
use crate::models::profile::{ConfigType, Network, ProfileItem, StreamSecurity};
use crate::utils::paths;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::HashSet;

pub fn generate(plan: &Plan, config: &AppConfig) -> Result<Value> {
    let mut proxies = Vec::new();
    let exits: Vec<Target> = plan.exits().collect();
    for (tag, node) in exits.iter().flat_map(Target::tagged) {
        push_node(&mut proxies, node, &tag, config)?;
    }
    let direct = json!({ "tag": "direct", "protocol": "freedom", "settings": {} });
    let block = json!({
        "tag": "block",
        "protocol": "freedom",
        "settings": { "firewall": [{ "action": "block", "delay": 0 }] }
    });

    // Xray sends unmatched traffic to the first outbound
    let mut outbounds = Vec::new();
    if config.routing.routing_mode == RoutingMode::Direct {
        outbounds.push(direct);
        outbounds.extend(proxies);
    } else {
        outbounds.extend(proxies);
        outbounds.push(direct);
    }
    outbounds.push(block);

    // Lists every visited host, so it is only written when the core log is wanted
    let access_log = match config.logging.network_log_enabled {
        true => paths::access_log_file(),
        false => "none".into(),
    };
    let log_level = match config.core.log_level.as_str() {
        // Below this Xray does not tell which connections failed
        "warning" if config.logging.network_log_enabled => "info",
        level => level,
    };
    let mut xray = json!({
        "log": {
            "access": access_log,
            "error": paths::xray_log_file(),
            "loglevel": log_level,
        },
        "dns": build_dns(plan, config),
        "inbounds": build_inbounds(config),
        "outbounds": outbounds,
        "routing": build_routing(plan, config),
    });

    let groups: Vec<String> = exits
        .iter()
        .filter(|e| e.is_group())
        .map(selector)
        .collect();
    if !groups.is_empty() {
        xray["observatory"] = json!({
            "subjectSelector": groups,
            "probeURL": config.ping.effective_url(),
            "probeInterval": "1m",
            "enableConcurrency": true
        });
    }
    if config.core.enable_stats_api {
        xray["stats"] = json!({});
        xray["metrics"] = json!({
            "tag": "metrics",
            "listen": format!("127.0.0.1:{}", config.core.stats_api_port)
        });
        xray["policy"] = json!({
            "system": { "statsOutboundUplink": true, "statsOutboundDownlink": true }
        });
    }
    Ok(xray)
}

/// One SOCKS inbound per server, so many servers can be measured with a single core process.
pub fn generate_probe(plans: &[(Plan, u16)], config: &AppConfig) -> Result<Value> {
    let mut inbounds = Vec::new();
    let mut outbounds = Vec::new();
    let mut rules = Vec::new();
    for (i, (plan, port)) in plans.iter().enumerate() {
        let node = plan.nodes.first().context("Empty plan")?;
        let tag = format!("probe-{}", i);
        push_node(&mut outbounds, node, &tag, config)?;
        inbounds.push(json!({
            "tag": format!("in-{}", i),
            "listen": "127.0.0.1",
            "port": port,
            "protocol": "socks",
            "settings": { "auth": "noauth" }
        }));
        rules.push(json!({ "inboundTag": [format!("in-{}", i)], "outboundTag": tag }));
    }
    Ok(json!({
        "log": { "loglevel": "warning" },
        "inbounds": inbounds,
        "outbounds": outbounds,
        "routing": { "rules": rules }
    }))
}

fn push_node(
    outbounds: &mut Vec<Value>,
    node: &crate::core::plan::Node,
    tag: &str,
    config: &AppConfig,
) -> Result<()> {
    let mut tag = tag.to_string();
    let mut hops = node.hops().peekable();
    while let Some(hop) = hops.next() {
        let mut outbound = build_outbound(hop, &tag, config)?;
        tag = format!("front-{}", tag);
        if hops.peek().is_some() {
            outbound["streamSettings"]["sockopt"]["dialerProxy"] = json!(tag);
        }
        outbounds.push(outbound);
    }
    Ok(())
}

/// Requests of the core's own resolver are connections too. Those to the direct server have a
/// tag of their own.
const DIRECT_DNS: &str = "dns-direct";
const REMOTE_DNS: &str = "dns-remote";

fn build_dns(plan: &Plan, config: &AppConfig) -> Value {
    let direct = |address: &str| json!({ "address": address, "tag": DIRECT_DNS });
    let dns = &config.dns;
    let mut servers = Vec::new();
    let mut seen = HashSet::new();
    let (mut by_direct, mut by_remote) = (Vec::new(), Vec::new());
    for (domains, is_direct) in plan.route.for_dns() {
        // As in routing, the first rule with a site decides
        let new = domains.iter().filter(|d| seen.insert(d.as_str()));
        match is_direct {
            true => by_direct.extend(new),
            false => by_remote.extend(new),
        }
    }
    if !dns.remote_dns.is_empty() && !by_remote.is_empty() {
        servers.push(json!({
            "address": dns.remote_dns, "domains": by_remote, "skipFallback": true
        }));
    }
    if !dns.direct_dns.is_empty() && !by_direct.is_empty() {
        let mut server = direct(&dns.direct_dns);
        server["domains"] = json!(by_direct);
        server["skipFallback"] = json!(true);
        servers.push(server);
    }
    if !dns.direct_dns.is_empty() && plan.route.last == "direct" {
        servers.push(direct(&dns.direct_dns));
    } else if !dns.remote_dns.is_empty() {
        servers.push(json!(dns.remote_dns));
    }
    if let Some(bootstrap) = dns.bootstrap_dns.as_ref().filter(|b| !b.is_empty()) {
        servers.push(direct(bootstrap));
    }
    if servers.is_empty() {
        servers.push(json!("1.1.1.1"));
    }
    json!({ "servers": servers, "queryStrategy": dns.query_strategy, "tag": REMOTE_DNS })
}

fn build_inbounds(config: &AppConfig) -> Value {
    let listen = config.inbound.listen_address();
    let sniffing = json!({
        "enabled": config.inbound.sniffing,
        "destOverride": config.inbound.dest_override,
    });
    let mut inbounds = json!([
        {
            "tag": "socks",
            "listen": listen,
            "port": config.inbound.socks_port,
            "protocol": "socks",
            "settings": { "auth": "noauth", "udp": true },
            "sniffing": sniffing
        },
        {
            "tag": "http",
            "listen": listen,
            "port": config.inbound.http_port,
            "protocol": "http",
            "settings": {},
            "sniffing": sniffing
        }
    ]);
    if let (Some(port), Some(list)) = (config.inbound.lan_login_port(), inbounds.as_array_mut()) {
        // A SOCKS inbound of Xray also answers HTTP proxy requests, with the same accounts
        list.push(json!({
            "tag": "lan",
            "listen": "0.0.0.0",
            "port": port,
            "protocol": "socks",
            "settings": {
                "auth": "password",
                "accounts": [{
                    "user": config.inbound.lan_username,
                    "pass": config.inbound.lan_password
                }],
                "udp": true
            },
            "sniffing": sniffing
        }));
    }
    let past_rules = config.inbound.past_rules().into_iter();
    let past_rules = past_rules.map(|(tag, port, _)| {
        json!({
            "tag": tag,
            "listen": "127.0.0.1",
            "port": port,
            "protocol": "socks",
            "settings": { "auth": "noauth", "udp": true },
            "sniffing": sniffing
        })
    });
    if let Some(list) = inbounds.as_array_mut() {
        list.extend(past_rules);
    }
    inbounds
}

/// What the tags of all members of a group start with.
fn selector(group: &Target) -> String {
    format!("{}-", group.tag)
}

fn build_routing(plan: &Plan, config: &AppConfig) -> Value {
    let groups: Vec<Target> = plan.exits().filter(Target::is_group).collect();
    let send_to = |rule: &mut Value, tag: &str| {
        let key = match groups.iter().any(|g| g.tag == tag) {
            true => "balancerTag",
            false => "outboundTag",
        };
        rule[key] = json!(tag);
    };

    let mut rules: Vec<Value> = plan
        .route
        .for_routing()
        .map(|r| {
            let mut rule = json!({});
            if let Some(v) = &r.domain {
                rule["domain"] = json!(v);
            }
            if let Some(v) = &r.ip {
                rule["ip"] = json!(v);
            }
            if let Some(v) = &r.port {
                rule["port"] = json!(v);
            }
            if let Some(v) = &r.protocol {
                rule["protocol"] = json!(v);
            }
            if let Some(v) = &r.network {
                rule["network"] = json!(v);
            }
            if let Some(v) = &r.process {
                // Xray wants forward slashes on Windows too
                let paths = v.iter().map(|p| match cfg!(windows) {
                    true => p.replace('\\', "/"),
                    false => p.clone(),
                });
                rule["process"] = paths.collect();
            }
            if let Some(v) = &r.inbound {
                rule["inboundTag"] = json!(v);
            }
            send_to(&mut rule, &r.outbound_tag);
            rule
        })
        .collect();
    let remote = match config.routing.routing_mode {
        RoutingMode::Direct => "direct",
        _ => "proxy",
    };
    for (tag, outbound) in [(DIRECT_DNS, "direct"), (REMOTE_DNS, remote)] {
        let mut rule = json!({ "inboundTag": [tag] });
        send_to(&mut rule, outbound);
        rules.insert(0, rule);
    }
    for (tag, _, server) in config.inbound.past_rules() {
        let mut rule = json!({ "inboundTag": [tag] });
        send_to(&mut rule, plan.tag_or_proxy(server));
        rules.insert(0, rule);
    }

    let route = &plan.route;
    // The first outbound, which gets the rest, is a single member of a group
    let is_default = route.last == "proxy" && plan.nodes.len() == 1;
    if config.routing.routing_mode != RoutingMode::Direct && !is_default {
        // IPIfNonMatch only looks up addresses if no rule matches the name, as this one must
        let mut rest = match route.domain_strategy.as_str() {
            "IPIfNonMatch" => json!({ "ip": ["0.0.0.0/0", "::/0"] }),
            _ => json!({ "network": "tcp,udp" }),
        };
        send_to(&mut rest, &route.last);
        rules.push(rest);
    }
    let mut routing = json!({ "domainStrategy": route.domain_strategy });
    if !groups.is_empty() {
        let balancer = |group: &Target| {
            json!({
                "tag": group.tag,
                "selector": [selector(group)],
                "strategy": { "type": "leastPing" },
                "fallbackTag": format!("{}-0", group.tag)
            })
        };
        routing["balancers"] = groups.iter().map(balancer).collect();
    }
    routing["rules"] = json!(rules);
    routing
}

fn build_outbound(profile: &ProfileItem, tag: &str, config: &AppConfig) -> Result<Value> {
    if let Some(raw) = &profile.raw_xray {
        let mut raw = raw.clone();
        raw["tag"] = json!(tag);
        return Ok(raw);
    }

    let vision = profile.flow.as_deref().is_some_and(|f| !f.is_empty());
    let mux = profile.mux_enabled && !vision;
    let concurrency = profile.mux_concurrency.unwrap_or(8).clamp(1, 1024);

    let mut settings = json!({ "address": profile.address, "port": profile.port });
    match profile.config_type {
        ConfigType::VMess => {
            settings["id"] = json!(profile.password);
            settings["security"] = json!("auto");
        }
        ConfigType::VLESS => {
            settings["id"] = json!(profile.password);
            settings["encryption"] = json!(profile.encryption.as_deref().unwrap_or("none"));
            settings["flow"] = json!(profile.flow.as_deref().unwrap_or(""));
        }
        ConfigType::Shadowsocks => {
            settings["method"] = json!(profile.username.as_deref().unwrap_or("aes-256-gcm"));
            settings["password"] = json!(profile.password);
        }
        ConfigType::Trojan => settings["password"] = json!(profile.password),
        ConfigType::Socks | ConfigType::Http => {
            if let Some(user) = &profile.username {
                settings["user"] = json!(user);
                settings["pass"] = json!(profile.password);
            }
        }
        ConfigType::WireGuard => {
            return Ok(json!({
                "tag": tag,
                "protocol": "wireguard",
                "settings": wireguard_settings(profile)?
            }));
        }
        ConfigType::Hysteria2 => settings["version"] = json!(2),
        ConfigType::Tuic | ConfigType::AnyTls => bail!(
            "{} needs the sing-box core. Remove the core override from '{}'",
            profile.config_type,
            profile.label()
        ),
        ConfigType::Group => bail!("A group cannot be used as a single server"),
    }

    let mut outbound = json!({
        "tag": tag,
        "protocol": profile.config_type.xray_protocol(),
        "streamSettings": build_stream(profile, config)?
    });
    if mux {
        if matches!(profile.config_type, ConfigType::VMess | ConfigType::VLESS) {
            settings["multiplex"] = json!({ "maxInnerConns": concurrency });
        } else {
            outbound["mux"] = json!({ "enabled": true, "concurrency": concurrency });
        }
    }
    outbound["settings"] = settings;
    Ok(outbound)
}

/// Splits a WireGuard address list, adding the host prefix where it is missing.
pub fn wireguard_addresses(profile: &ProfileItem) -> Vec<String> {
    profile
        .wg_address
        .as_deref()
        .unwrap_or("172.16.0.2/32")
        .split(',')
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(|a| match (a.contains('/'), a.contains(':')) {
            (true, _) => a.to_string(),
            (false, true) => format!("{}/128", a),
            (false, false) => format!("{}/32", a),
        })
        .collect()
}

pub fn wireguard_reserved(profile: &ProfileItem) -> Result<Vec<u8>> {
    let Some(reserved) = profile.wg_reserved.as_deref().filter(|r| !r.is_empty()) else {
        return Ok(Vec::new());
    };
    let bytes: Vec<u8> = reserved
        .split(',')
        .map(|b| b.trim().parse())
        .collect::<Result<_, _>>()
        .context("WireGuard 'reserved' must be three numbers from 0 to 255")?;
    if bytes.len() != 3 {
        bail!("WireGuard 'reserved' must be three numbers from 0 to 255");
    }
    Ok(bytes)
}

fn wireguard_settings(profile: &ProfileItem) -> Result<Value> {
    let endpoint = if profile.address.contains(':') {
        format!("[{}]:{}", profile.address, profile.port)
    } else {
        format!("{}:{}", profile.address, profile.port)
    };
    let mut peer = json!({
        "publicKey": profile.public_key.as_deref().unwrap_or_default(),
        "endpoint": endpoint
    });
    if let Some(psk) = &profile.wg_preshared_key {
        peer["preSharedKey"] = json!(psk);
    }
    if let Some(seconds) = profile.wg_keepalive {
        peer["keepAlive"] = json!(seconds);
    }
    let mut settings = json!({
        "secretKey": profile.password,
        "address": wireguard_addresses(profile),
        "peers": [peer],
        "mtu": profile.wg_mtu.unwrap_or(1280),
        "noKernelTun": true
    });
    let reserved = wireguard_reserved(profile)?;
    if !reserved.is_empty() {
        settings["reserved"] = json!(reserved);
    }
    Ok(settings)
}

fn build_stream(profile: &ProfileItem, config: &AppConfig) -> Result<Value> {
    let mut stream = json!({
        "network": profile.network.to_string(),
        "security": profile.stream_security.to_string(),
    });
    let path = profile.path.as_deref().unwrap_or("/");
    let host = profile.host.as_deref().filter(|h| !h.is_empty());
    let with_host = |mut settings: Value| {
        if let Some(host) = host {
            settings["host"] = json!(host);
        }
        settings
    };
    let mut udp_masks = Vec::new();
    if profile.config_type == ConfigType::Hysteria2 {
        stream["network"] = json!("hysteria");
        stream["hysteriaSettings"] = json!({ "version": 2, "auth": profile.password });
        match profile.obfs.as_deref() {
            None | Some("") => {}
            Some("salamander") => udp_masks.push(json!({
                "type": "salamander",
                "settings": { "password": profile.obfs_password.as_deref().unwrap_or_default() }
            })),
            Some(other) => bail!("Xray cannot use the Hysteria2 obfuscation '{}'", other),
        }
        if let Some(ports) = &profile.hop_ports {
            udp_masks.push(json!({
                "type": "udphop",
                "settings": {
                    "mode": "intervalLocal,intervalRemote",
                    "remotePorts": ports.replace(':', "-")
                }
            }));
        }
    }

    match profile.network {
        Network::Ws => stream["wsSettings"] = with_host(json!({ "path": path })),
        Network::HttpUpgrade => stream["httpupgradeSettings"] = with_host(json!({ "path": path })),
        Network::Grpc => {
            stream["grpcSettings"] = json!({
                "serviceName": profile.path.as_deref().unwrap_or_default(),
                "authority": profile.grpc_authority.as_deref().unwrap_or_default(),
                "multiMode": profile.header_type.as_deref() == Some("multi")
            })
        }
        Network::Xhttp => {
            let mode = profile
                .header_type
                .as_deref()
                .filter(|m| !m.is_empty() && *m != "none")
                .unwrap_or("auto");
            let mut settings = with_host(json!({ "path": path, "mode": mode }));
            if let Some(extra) = &profile.xhttp_extra {
                settings["extra"] =
                    serde_json::from_str(extra).context("XHTTP 'extra' is not valid JSON")?;
            }
            stream["xhttpSettings"] = settings;
        }
        Network::Kcp => {
            stream["kcpSettings"] = json!({});
            let header = profile
                .header_type
                .as_deref()
                .filter(|h| !h.is_empty() && *h != "none");
            if let Some(header) = header.map(|h| h.trim_end_matches("-video")) {
                udp_masks.push(json!({
                    "type": "mkcp-legacy",
                    "settings": { "header": header, "value": host.unwrap_or_default() }
                }));
            }
            let seed = profile.path.as_deref().unwrap_or_default();
            udp_masks.push(json!({ "type": "mkcp-legacy", "settings": { "value": seed } }));
        }
        Network::Tcp => {
            if profile.header_type.as_deref() == Some("http") {
                stream["tcpSettings"] = json!({
                    "header": {
                        "type": "http",
                        "request": {
                            "path": path.split(',').collect::<Vec<_>>(),
                            "headers": {
                                "Host": host.unwrap_or(&profile.address).split(',').collect::<Vec<_>>()
                            }
                        }
                    }
                });
            }
        }
        Network::H2 | Network::Quic => bail!(
            "Xray removed the {} transport. Use the sing-box core for '{}'",
            profile.network,
            profile.label()
        ),
    }

    match profile.stream_security {
        StreamSecurity::Tls => {
            let mut tls = json!({
                "serverName": profile.sni.as_deref().or(host).unwrap_or(&profile.address)
            });
            if let Some(alpn) = &profile.alpn {
                tls["alpn"] = json!(alpn.split(',').map(str::trim).collect::<Vec<_>>());
            }
            if let Some(fp) = &profile.fingerprint {
                tls["fingerprint"] = json!(fp);
            }
            if let Some(pin) = &profile.pinned_cert_sha256 {
                tls["pinnedPeerCertSha256"] = json!(pin);
            } else if profile.allow_insecure {
                crate::services::app_logger::warn(
                    "allow_insecure",
                    &format!(
                        "Xray no longer supports allowInsecure; the certificate of '{}' will be verified",
                        profile.label()
                    ),
                );
            }
            if let Some(ech) = &profile.ech {
                tls["echConfigList"] = json!(ech);
            }
            stream["tlsSettings"] = tls;
        }
        StreamSecurity::Reality => {
            let mut reality = json!({
                "serverName": profile.sni.as_deref().unwrap_or_default(),
                "fingerprint": profile.fingerprint.as_deref().unwrap_or("chrome"),
                "publicKey": profile.public_key.as_deref().unwrap_or_default(),
                "shortId": profile.short_id.as_deref().unwrap_or_default(),
                "spiderX": profile.spider_x.as_deref().unwrap_or_default()
            });
            if let Some(verify) = &profile.mldsa65_verify {
                reality["mldsa65Verify"] = json!(verify);
            }
            stream["realitySettings"] = reality;
        }
        StreamSecurity::None => {}
    }

    let mut masks = json!({});
    if config.fragment.enabled && profile.stream_security != StreamSecurity::None {
        masks["tcp"] = json!([{
            "type": "fragment",
            "settings": {
                "packets": config.fragment.packets,
                "length": config.fragment.length,
                "delay": config.fragment.interval
            }
        }]);
    }
    if !udp_masks.is_empty() {
        masks["udp"] = json!(udp_masks);
    }
    if profile.config_type == ConfigType::Hysteria2 {
        let mbps = |speed: Option<u32>| format!("{} mbps", speed.unwrap_or(0));
        masks["quicParams"] = json!({
            "brutalUp": mbps(profile.up_mbps),
            "brutalDown": mbps(profile.down_mbps)
        });
    }
    if masks != json!({}) {
        stream["finalmask"] = masks;
    }
    Ok(stream)
}
