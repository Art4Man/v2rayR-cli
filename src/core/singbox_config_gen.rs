use crate::core::geodat;
use crate::core::plan::{Node, Plan};
use crate::core::xray_config_gen::{wireguard_addresses, wireguard_reserved};
use crate::models::app_config::{AppConfig, RoutingMode};
use crate::models::profile::{ConfigType, Network, ProfileItem, StreamSecurity};
use crate::models::routing::RoutingRule;
use crate::services::kill_switch;
use crate::services::tun::{self, Ipv6};
use crate::utils::paths;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::net::IpAddr;
use std::path::{Path, PathBuf};

const PROBE_INTERVAL: &str = "1m";

pub fn generate(plan: &Plan, config: &AppConfig) -> Result<Value> {
    let mut outbounds = Vec::new();
    let mut endpoints = Vec::new();
    for exit in plan.exits() {
        for (tag, node) in exit.tagged() {
            push_node(&mut outbounds, &mut endpoints, node, &tag, config)?;
        }
        if exit.is_group() {
            let tags: Vec<String> = exit.tagged().map(|(tag, _)| tag).collect();
            outbounds.push(json!({
                "type": "urltest",
                "tag": exit.tag,
                "outbounds": tags,
                "url": config.ping.effective_url(),
                "interval": PROBE_INTERVAL
            }));
        }
    }
    outbounds.push(json!({ "type": "direct", "tag": "direct" }));

    let mut rule_sets = RuleSets::default();
    let [_, names] = server_matchers(plan);
    let dns = build_dns(plan, config, names, &mut rule_sets)?;
    let mut rules = Vec::new();
    if config.inbound.sniffing {
        rules.push(json!({ "action": "sniff" }));
    }
    for (tag, _, server) in config.inbound.past_rules() {
        rules.push(json!({ "inbound": [tag], "outbound": plan.tag_or_proxy(server) }));
    }
    let strategy = plan.route.domain_strategy.as_str();
    let mut resolve = strategy == "IPOnDemand";
    for rule in plan.route.for_routing() {
        if resolve && rule.ip.is_some() {
            rules.push(json!({ "action": "resolve" }));
            resolve = false;
        }
        rules.push(build_rule(rule, &mut rule_sets)?);
    }
    let mut with_ip = plan
        .route
        .for_routing()
        .filter(|r| r.ip.is_some())
        .peekable();
    if strategy == "IPIfNonMatch" && with_ip.peek().is_some() {
        rules.push(json!({ "action": "resolve" }));
        for rule in with_ip {
            rules.push(build_rule(rule, &mut rule_sets)?);
        }
    }

    let last = match plan.route.last.as_str() {
        "block" => {
            // There is no outbound for this
            rules.push(json!({ "network": ["tcp", "udp"], "action": "reject" }));
            "direct"
        }
        last => last,
    };
    let mut sb = json!({
        "log": build_log(config),
        "dns": dns,
        "inbounds": build_inbounds(config),
        "outbounds": outbounds,
        "route": {
            "rules": rules,
            "rule_set": rule_sets.0,
            "final": last,
            "default_domain_resolver": "direct-dns"
        }
    });
    if !endpoints.is_empty() {
        sb["endpoints"] = json!(endpoints);
    }
    if config.core.enable_stats_api {
        sb["experimental"] = json!({
            "clash_api": {
                "external_controller": format!("127.0.0.1:{}", config.core.stats_api_port),
                "access_control_allow_origin": ["http://127.0.0.1"]
            }
        });
    }
    Ok(sb)
}

/// One SOCKS inbound per server, so many servers can be measured with a single core process.
pub fn generate_probe(plans: &[(Plan, u16)], config: &AppConfig) -> Result<Value> {
    let mut inbounds = Vec::new();
    let mut outbounds = Vec::new();
    let mut endpoints = Vec::new();
    let mut rules = Vec::new();
    for (i, (plan, port)) in plans.iter().enumerate() {
        let node = plan.nodes.first().context("Empty plan")?;
        let tag = format!("probe-{}", i);
        push_node(&mut outbounds, &mut endpoints, node, &tag, config)?;
        inbounds.push(json!({
            "type": "socks",
            "tag": format!("in-{}", i),
            "listen": "127.0.0.1",
            "listen_port": port
        }));
        rules.push(json!({ "inbound": [format!("in-{}", i)], "outbound": tag }));
    }
    outbounds.push(json!({ "type": "direct", "tag": "direct" }));
    Ok(json!({
        "log": { "level": "warn" },
        "dns": { "servers": [bootstrap_server(config)?] },
        "inbounds": inbounds,
        "outbounds": outbounds,
        "endpoints": endpoints,
        "route": { "rules": rules, "final": "direct", "default_domain_resolver": "direct-dns" }
    }))
}

/// How TUN knows the servers, which the core has to reach past it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Servers {
    /// They are part of the config, which only fits the servers of this plan.
    Inside,
    /// They are in the files that `tun::set_servers` writes. The config is the same for every
    /// server then, so TUN can keep running when another one is used.
    InFiles,
}

/// System-wide TUN front end. It hands all traffic to the local SOCKS port of whichever core
/// is running, which keeps TUN independent of the server's protocol and identical on every OS.
pub fn generate_tun(
    plan: &Plan,
    config: &AppConfig,
    cores: &[PathBuf],
    servers: Servers,
    ipv6: Ipv6,
) -> Result<Value> {
    let mut rule_sets = RuleSets::default();
    let [ips, names] = match servers {
        Servers::Inside => server_matchers(plan),
        Servers::InFiles => tun::SERVER_SETS.map(|tag| {
            rule_sets.add_file(tag, &tun::server_set_file(tag));
            Some(json!({ "rule_set": [tag] }))
        }),
    };
    let dns = build_tun_dns(plan, config, names.clone(), ipv6, &mut rule_sets)?;

    let direct = |mut rule: Value| {
        rule["outbound"] = json!("direct");
        rule
    };
    let mut rules = vec![
        // Traffic of the core itself must bypass the tunnel or it would loop forever
        json!({
            "process_name": ["xray", "xray.exe", "sing-box", "sing-box.exe"],
            "outbound": "direct"
        }),
        json!({ "process_path": cores, "outbound": "direct" }),
    ];
    rules.extend(ips.map(direct));
    rules.push(json!({ "action": "sniff" }));
    rules.push(json!({
        "type": "logical",
        "mode": "or",
        "rules": [{ "protocol": "dns" }, { "port": 53 }],
        "action": "hijack-dns"
    }));
    rules.extend(names.map(direct));
    rules.push(json!({ "ip_is_private": true, "outbound": "direct" }));

    let mut outbounds = vec![
        json!({
            "type": "socks",
            "tag": "proxy",
            "server": "127.0.0.1",
            "server_port": config.inbound.socks_port
        }),
        json!({ "type": "direct", "tag": "direct" }),
    ];
    if !config.inbound.tunnel_ports.is_empty() {
        let route: Vec<RoutingRule> = plan.route.for_routing().cloned().collect();
        rules.extend(program_rules(&route, &mut rule_sets)?);
    }
    for (tag, port) in &config.inbound.tunnel_ports {
        outbounds.push(json!({
            "type": "socks",
            "tag": format!("to-{}", tag),
            "server": "127.0.0.1",
            "server_port": port
        }));
    }

    let mut route = json!({
        "rules": rules,
        "rule_set": rule_sets.0,
        "final": "proxy",
        "auto_detect_interface": true,
        "find_process": true,
        "default_domain_resolver": "direct-dns"
    });
    if config.general.kill_switch && cfg!(target_os = "linux") {
        route["default_mark"] = json!(kill_switch::MARK);
    }

    Ok(json!({
        "log": {
            "level": "warn",
            "timestamp": true,
            "output": paths::log_dir().join("tun.log")
        },
        "dns": dns,
        "inbounds": [build_tun_inbound(ipv6, config.general.kill_switch)],
        "outbounds": outbounds,
        "route": route
    }))
}

fn build_tun_dns(
    plan: &Plan,
    config: &AppConfig,
    names: Option<Value>,
    ipv6: Ipv6,
    rule_sets: &mut RuleSets,
) -> Result<Value> {
    let mut dns = build_dns(plan, config, names, rule_sets)?;
    if config.dns.fake_ip {
        if let Some(servers) = dns["servers"].as_array_mut() {
            servers.push(json!({
                "type": "fakeip",
                "tag": "fakeip",
                "inet4_range": "198.18.0.0/15",
                "inet6_range": "fc00::/18"
            }));
        }
        if let Some(rules) = dns["rules"].as_array_mut() {
            rules.push(json!({ "query_type": ["A", "AAAA"], "server": "fakeip" }));
        }
    }
    if ipv6 != Ipv6::On {
        // Programs would try addresses that they cannot reach, with FakeIP for every name
        dns["strategy"] = json!("ipv4_only");
    }
    Ok(dns)
}

fn build_tun_inbound(ipv6: Ipv6, has_kill_switch: bool) -> Value {
    let mut address = vec![format!("{}/30", tun::ADDRESS)];
    if ipv6 == Ipv6::On {
        address.push(format!("{}/126", tun::ADDRESS6));
    }
    let mut card = json!({
        "type": "tun",
        "tag": "tun-in",
        "address": address,
        "auto_route": true,
        // Without an IPv6 address this blocks IPv6, or it would leave past the tunnel through
        // cards that have it. On Linux it does nothing else, so a kernel without IPv6 can do
        // without it. sing-box before 1.14.5 would not start there
        "strict_route": ipv6 != Ipv6::Missing
    });
    if has_kill_switch {
        // sing-box goes by the port alone for UDP, and remembers for minutes where it leads. The
        // core goes out directly, and so would a program that gets the port of the core later
        card["udp_mapping"] = json!("address_and_port_dependent");
    }
    card
}

/// What the tunnel decides itself: everything the programs in the rules do. The rules above
/// one for a program come first for that program, the core does the rest.
fn program_rules(rules: &[RoutingRule], rule_sets: &mut RuleSets) -> Result<Vec<Value>> {
    let mut result = Vec::new();
    for (i, rule) in rules.iter().enumerate() {
        let mut rule = rule.clone();
        if rule.process.is_none() {
            let later = rules[i..].iter().filter_map(|r| r.process.clone());
            rule.process = Some(later.flatten().collect());
        }
        // The core gets what leaves the tunnel at its SOCKS port
        let inbound = rule.inbound.take();
        let elsewhere = inbound.is_some_and(|list| !list.iter().any(|tag| tag == "socks"));
        if elsewhere || rule.process.as_ref().is_some_and(|p| p.is_empty()) {
            continue;
        }
        if !matches!(rule.outbound_tag.as_str(), "direct" | "block") {
            rule.outbound_tag.insert_str(0, "to-");
        }
        result.push(build_rule(&rule, rule_sets).context("The rule cannot be used in TUN mode")?);
    }
    Ok(result)
}

/// What matches the servers by address and by name. `None` when there are no such servers.
fn server_matchers(plan: &Plan) -> [Option<Value>; 2] {
    tun::sort_hosts(&plan.server_addresses())
        .map(|(key, hosts)| (!hosts.is_empty()).then(|| json!({ key: hosts })))
}

fn push_node(
    outbounds: &mut Vec<Value>,
    endpoints: &mut Vec<Value>,
    node: &Node,
    tag: &str,
    config: &AppConfig,
) -> Result<()> {
    let mut tag = tag.to_string();
    let mut hops = node.hops().peekable();
    while let Some(hop) = hops.next() {
        let mut outbound = build_outbound(hop, &tag, config)?;
        tag = format!("front-{}", tag);
        if hops.peek().is_some() {
            outbound["detour"] = json!(tag);
        }
        if outbound["type"] == "wireguard" {
            endpoints.push(outbound);
        } else {
            outbounds.push(outbound);
        }
    }
    Ok(())
}

fn build_log(config: &AppConfig) -> Value {
    let level = match config.core.log_level.as_str() {
        "debug" => "debug",
        "info" => "info",
        "error" | "none" => "error",
        // Below this sing-box does not tell which connections it opened
        _ if config.logging.network_log_enabled => "info",
        _ => "warn",
    };
    json!({ "level": level, "timestamp": true, "output": paths::access_log_file() })
}

/// Resolver that needs no other resolver, used for server names and DoH host names.
fn bootstrap_server(config: &AppConfig) -> Result<Value> {
    let candidates = [
        config.dns.bootstrap_dns.as_deref(),
        Some(config.dns.direct_dns.as_str()),
    ];
    for address in candidates.into_iter().flatten() {
        if let Ok(server) = dns_server("direct-dns", address) {
            if server["domain_resolver"].is_null() {
                return Ok(server);
            }
        }
    }
    Ok(json!({ "type": "local", "tag": "direct-dns" }))
}

/// Parses `1.1.1.1`, `tcp://1.1.1.1:53`, `https://host/path`, `tls://host`, `quic://`, `h3://`.
fn dns_server(tag: &str, address: &str) -> Result<Value> {
    let address = address.trim();
    if address.is_empty() {
        bail!("Empty DNS server");
    }
    if matches!(address, "local" | "localhost") {
        return Ok(json!({ "type": "local", "tag": tag }));
    }
    let with_scheme = if address.contains("://") {
        address.to_string()
    } else if address.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("udp://[{}]", address)
    } else {
        format!("udp://{}", address)
    };
    // Xray's `https+local://` means "query directly"; the detour already decides that here
    let with_scheme = with_scheme.replacen("+local://", "://", 1);
    let (scheme, rest) = with_scheme.split_once("://").unwrap_or_default();
    if !matches!(scheme, "udp" | "tcp" | "tls" | "https" | "quic" | "h3") {
        bail!("Unsupported DNS server: {}", address);
    }
    // `url` only exposes default ports and hosts properly for http(s)
    let url = url::Url::parse(&format!("http://{}", rest))
        .with_context(|| format!("Invalid DNS server: {}", address))?;
    let host = url
        .host_str()
        .with_context(|| format!("Invalid DNS server: {}", address))?
        .trim_matches(['[', ']']);

    let mut server = json!({ "type": scheme, "tag": tag, "server": host });
    if let Some(port) = url.port() {
        server["server_port"] = json!(port);
    }
    if matches!(scheme, "https" | "h3") && url.path().len() > 1 {
        server["path"] = json!(url.path());
    }
    if host.parse::<IpAddr>().is_err() {
        server["domain_resolver"] = json!("direct-dns");
    }
    Ok(server)
}

/// `names` matches the names of the servers, which cannot be looked up through a server.
fn build_dns(
    plan: &Plan,
    config: &AppConfig,
    names: Option<Value>,
    rule_sets: &mut RuleSets,
) -> Result<Value> {
    let mut servers = vec![bootstrap_server(config)?];
    let mut rules = Vec::new();

    if let Some(mut rule) = names {
        rule["server"] = json!("direct-dns");
        rules.push(rule);
    }
    let proxied = config.routing.routing_mode != RoutingMode::Direct;
    let remote = config.dns.remote_dns.trim();
    let has_remote = proxied && !remote.is_empty();
    if has_remote {
        let mut remote = dns_server("remote-dns", remote)?;
        remote["detour"] = json!("proxy");
        servers.push(remote);
    }
    for (domains, is_direct) in plan.route.for_dns() {
        let mut matcher = domain_matcher(domains, rule_sets)?;
        matcher["server"] = match is_direct || !has_remote {
            true => json!("direct-dns"),
            false => json!("remote-dns"),
        };
        rules.push(matcher);
    }
    let last = match has_remote && plan.route.last != "direct" {
        true => "remote-dns",
        false => "direct-dns",
    };

    let strategy = match config.dns.query_strategy.as_str() {
        "UseIPv4" => "ipv4_only",
        "UseIPv6" => "ipv6_only",
        _ => "prefer_ipv4",
    };
    Ok(json!({ "servers": servers, "rules": rules, "final": last, "strategy": strategy }))
}

fn build_inbounds(config: &AppConfig) -> Value {
    let listen = config.inbound.listen_address();
    let mut inbounds = json!([
        {
            "type": "socks",
            "tag": "socks-in",
            "listen": listen,
            "listen_port": config.inbound.socks_port
        },
        {
            "type": "http",
            "tag": "http-in",
            "listen": listen,
            "listen_port": config.inbound.http_port
        }
    ]);
    if let (Some(port), Some(list)) = (config.inbound.lan_login_port(), inbounds.as_array_mut()) {
        list.push(json!({
            "type": "mixed",
            "tag": "lan-in",
            "listen": "0.0.0.0",
            "listen_port": port,
            "users": [{
                "username": config.inbound.lan_username,
                "password": config.inbound.lan_password
            }]
        }));
    }
    let past_rules = config.inbound.past_rules().into_iter();
    let past_rules = past_rules.map(|(tag, port, _)| {
        json!({
            "type": "socks",
            "tag": tag,
            "listen": "127.0.0.1",
            "listen_port": port
        })
    });
    if let Some(list) = inbounds.as_array_mut() {
        list.extend(past_rules);
    }
    inbounds
}

#[derive(Default)]
struct RuleSets(Vec<Value>);

impl RuleSets {
    fn add(&mut self, reference: &str) -> Result<String> {
        let tag = reference.replace(':', "-");
        if !self.0.iter().any(|r| r["tag"] == tag.as_str()) {
            self.add_file(&tag, &geodat::rule_set_file(reference)?);
        }
        Ok(tag)
    }

    fn add_file(&mut self, tag: &str, path: &Path) {
        self.0.push(json!({
            "type": "local",
            "tag": tag,
            "format": "source",
            "path": path
        }));
    }
}

fn push_to(rule: &mut Value, key: &str, value: Value) {
    match rule[key].as_array_mut() {
        Some(list) => list.push(value),
        None => rule[key] = json!([value]),
    }
}

/// Translates xray domain patterns, where a bare string is a substring match.
fn domain_matcher(domains: &[String], rule_sets: &mut RuleSets) -> Result<Value> {
    let mut rule = json!({});
    for domain in domains {
        match domain.split_once(':') {
            Some(("geosite", _)) => {
                let tag = rule_sets.add(domain)?;
                push_to(&mut rule, "rule_set", json!(tag));
            }
            Some(("domain", v)) => push_to(&mut rule, "domain_suffix", json!(v)),
            Some(("full", v)) => push_to(&mut rule, "domain", json!(v)),
            Some(("regexp", v)) => push_to(&mut rule, "domain_regex", json!(v)),
            Some(("keyword", v)) => push_to(&mut rule, "domain_keyword", json!(v)),
            Some(_) => bail!("sing-box cannot use the domain rule '{}'", domain),
            None => push_to(&mut rule, "domain_keyword", json!(domain)),
        }
    }
    Ok(rule)
}

/// `!` in front of an address means everything else.
fn ip_matcher(ips: &[String], rule_sets: &mut RuleSets) -> Result<Value> {
    let (others, listed): (Vec<&str>, Vec<&str>) = ips
        .iter()
        .map(String::as_str)
        .partition(|ip| ip.starts_with('!'));
    let others: Vec<&str> = others.iter().map(|ip| ip[1..].trim()).collect();
    let mut kinds = Vec::new();
    if !listed.is_empty() {
        kinds.push(listed_ips(&listed, rule_sets)?);
    }
    if !others.is_empty() {
        let mut rule = listed_ips(&others, rule_sets)?;
        rule["invert"] = json!(true);
        kinds.push(rule);
    }
    Ok(any_of(kinds))
}

/// sing-box wants all kinds inside one rule to match. This is for when one is enough.
fn any_of(mut kinds: Vec<Value>) -> Value {
    match kinds.len() {
        1 => kinds.remove(0),
        _ => json!({ "type": "logical", "mode": "or", "rules": kinds }),
    }
}

fn listed_ips(ips: &[&str], rule_sets: &mut RuleSets) -> Result<Value> {
    let mut rule = json!({});
    for &ip in ips {
        if ip == "geoip:private" {
            rule["ip_is_private"] = json!(true);
        } else if ip.starts_with("geoip:") {
            let tag = rule_sets.add(ip)?;
            push_to(&mut rule, "rule_set", json!(tag));
        } else if ip.contains(':') && ip.parse::<IpAddr>().is_err() && !ip.contains('/') {
            bail!("sing-box cannot use the IP rule '{}'", ip);
        } else {
            push_to(&mut rule, "ip_cidr", json!(ip));
        }
    }
    Ok(rule)
}

/// Names, paths and folders as Xray understands them.
fn process_matcher(programs: &[String]) -> Value {
    let mut kinds: Vec<Value> = Vec::new();
    let is_path = |p: &&String| p.contains(['/', '\\']);
    let (paths, names): (Vec<&String>, Vec<&String>) = programs.iter().partition(is_path);
    if !names.is_empty() {
        let suffix = std::env::consts::EXE_SUFFIX;
        let names = names
            .iter()
            .map(|n| format!("{}{}", n.trim_end_matches(suffix), suffix));
        kinds.push(json!({ "process_name": names.collect::<Vec<_>>() }));
    }
    let mut files = Vec::new();
    let mut folders = Vec::new();
    for path in paths {
        let path = match cfg!(windows) {
            true => path.replace('/', "\\"),
            false => path.clone(),
        };
        match path.ends_with(['/', '\\']) {
            true => folders.push(format!("^{}", regex::escape(&path))),
            false => files.push(path),
        }
    }
    if !files.is_empty() {
        kinds.push(json!({ "process_path": files }));
    }
    if !folders.is_empty() {
        kinds.push(json!({ "process_path_regex": folders }));
    }
    any_of(kinds)
}

fn build_rule(rule: &RoutingRule, rule_sets: &mut RuleSets) -> Result<Value> {
    let mut parts = Vec::new();
    if let Some(domains) = &rule.domain {
        parts.push(domain_matcher(domains, rule_sets)?);
    }
    if let Some(ips) = &rule.ip {
        parts.push(ip_matcher(ips, rule_sets)?);
    }
    let mut other = json!({});
    for part in rule.port.iter().flat_map(|p| p.split(',')) {
        let part = part.trim();
        if let Some((from, to)) = part.split_once('-') {
            push_to(&mut other, "port_range", json!(format!("{}:{}", from, to)));
        } else {
            let port: u16 = part
                .parse()
                .with_context(|| format!("Invalid port in routing rule: {}", part))?;
            push_to(&mut other, "port", json!(port));
        }
    }
    if let Some(protocol) = &rule.protocol {
        other["protocol"] = json!(protocol);
    }
    if let Some(network) = &rule.network {
        other["network"] = json!(network.split(',').map(str::trim).collect::<Vec<_>>());
    }
    if let Some(inbounds) = &rule.inbound {
        let tags = inbounds.iter().map(|tag| format!("{}-in", tag));
        other["inbound"] = tags.collect();
    }
    if other != json!({}) {
        parts.push(other);
    }
    if let Some(programs) = &rule.process {
        parts.push(process_matcher(programs));
    }

    // sing-box ORs domain and IP conditions inside one rule while xray ANDs them
    let mut result = if parts.len() == 1 {
        parts.remove(0)
    } else {
        json!({ "type": "logical", "mode": "and", "rules": parts })
    };
    if rule.outbound_tag == "block" {
        result["action"] = json!("reject");
    } else {
        result["outbound"] = json!(rule.outbound_tag);
    }
    Ok(result)
}

fn build_outbound(profile: &ProfileItem, tag: &str, config: &AppConfig) -> Result<Value> {
    if let Some(raw) = &profile.raw_singbox {
        let mut raw = raw.clone();
        raw["tag"] = json!(tag);
        return Ok(raw);
    }
    if profile.config_type == ConfigType::WireGuard {
        return build_wireguard(profile, tag);
    }

    let mut ob = json!({
        "tag": tag,
        "server": profile.address,
        "server_port": profile.port
    });
    let kind = match profile.config_type {
        ConfigType::VMess => {
            ob["uuid"] = json!(profile.password);
            ob["security"] = json!("auto");
            "vmess"
        }
        ConfigType::VLESS => {
            if profile.encryption.is_some() {
                bail!("VLESS encryption needs the xray core");
            }
            ob["uuid"] = json!(profile.password);
            if let Some(flow) = profile.flow.as_deref().filter(|f| !f.is_empty()) {
                ob["flow"] = json!(flow.trim_end_matches("-udp443"));
            }
            "vless"
        }
        ConfigType::Shadowsocks => {
            ob["method"] = json!(profile.username.as_deref().unwrap_or("aes-256-gcm"));
            ob["password"] = json!(profile.password);
            if let Some(plugin) = &profile.ss_plugin {
                let (name, opts) = plugin.split_once(';').unwrap_or((plugin, ""));
                let name = if name == "simple-obfs" {
                    "obfs-local"
                } else {
                    name
                };
                ob["plugin"] = json!(name);
                ob["plugin_opts"] = json!(opts);
            }
            "shadowsocks"
        }
        ConfigType::Trojan => {
            ob["password"] = json!(profile.password);
            "trojan"
        }
        ConfigType::AnyTls => {
            ob["password"] = json!(profile.password);
            "anytls"
        }
        ConfigType::Hysteria2 => {
            ob["password"] = json!(profile.password);
            if let Some(kind) = &profile.obfs {
                ob["obfs"] = json!({
                    "type": kind,
                    "password": profile.obfs_password.as_deref().unwrap_or_default()
                });
            }
            if let Some(up) = profile.up_mbps {
                ob["up_mbps"] = json!(up);
            }
            if let Some(down) = profile.down_mbps {
                ob["down_mbps"] = json!(down);
            }
            if let Some(ports) = &profile.hop_ports {
                let ranges: Vec<String> = ports
                    .split(',')
                    .map(|p| match p.trim().split_once(['-', ':']) {
                        Some((from, to)) => format!("{}:{}", from, to),
                        None => format!("{0}:{0}", p.trim()),
                    })
                    .collect();
                ob["server_ports"] = json!(ranges);
            }
            "hysteria2"
        }
        ConfigType::Tuic => {
            ob["uuid"] = json!(profile.uuid.as_deref().unwrap_or(&profile.password));
            ob["password"] = json!(profile.password);
            if let Some(cc) = &profile.congestion_control {
                ob["congestion_control"] = json!(cc);
            }
            if let Some(mode) = &profile.udp_relay_mode {
                ob["udp_relay_mode"] = json!(mode);
            }
            "tuic"
        }
        ConfigType::Socks | ConfigType::Http => {
            if let Some(user) = &profile.username {
                ob["username"] = json!(user);
                ob["password"] = json!(profile.password);
            }
            if profile.config_type == ConfigType::Socks {
                "socks"
            } else {
                "http"
            }
        }
        ConfigType::WireGuard => unreachable!("handled above"),
        ConfigType::Group => bail!("A group cannot be used as a single server"),
    };
    ob["type"] = json!(kind);

    if matches!(kind, "vmess" | "vless" | "trojan") {
        if let Some(transport) = build_transport(profile)? {
            ob["transport"] = transport;
        }
    }
    let vision = !ob["flow"].is_null();
    if profile.mux_enabled
        && !vision
        && matches!(kind, "vmess" | "vless" | "trojan" | "shadowsocks")
    {
        ob["multiplex"] = json!({ "enabled": true });
    }
    if !matches!(kind, "shadowsocks" | "socks") {
        let quic = matches!(kind, "hysteria2" | "tuic");
        if let Some(tls) = build_tls(profile, config, quic)? {
            ob["tls"] = tls;
        }
    }
    Ok(ob)
}

fn build_wireguard(profile: &ProfileItem, tag: &str) -> Result<Value> {
    let mut peer = json!({
        "address": profile.address,
        "port": profile.port,
        "public_key": profile.public_key.as_deref().unwrap_or_default(),
        "allowed_ips": ["0.0.0.0/0", "::/0"]
    });
    if let Some(psk) = &profile.wg_preshared_key {
        peer["pre_shared_key"] = json!(psk);
    }
    if let Some(seconds) = profile.wg_keepalive {
        peer["persistent_keepalive_interval"] = json!(seconds);
    }
    let reserved = wireguard_reserved(profile)?;
    if !reserved.is_empty() {
        peer["reserved"] = json!(reserved);
    }
    Ok(json!({
        "type": "wireguard",
        "tag": tag,
        "address": wireguard_addresses(profile),
        "private_key": profile.password,
        "mtu": profile.wg_mtu.unwrap_or(1280),
        "peers": [peer]
    }))
}

fn build_transport(profile: &ProfileItem) -> Result<Option<Value>> {
    let path = profile.path.as_deref().unwrap_or("/");
    let host = profile.host.as_deref().filter(|h| !h.is_empty());
    Ok(Some(match profile.network {
        Network::Ws => {
            // Xray clients put early data into the path as `?ed=2048`
            let (path, early_data) = match path.split_once("?ed=") {
                Some((p, ed)) => (p, ed.parse::<u32>().ok()),
                None => (path, None),
            };
            let mut t = json!({ "type": "ws", "path": path });
            if let Some(host) = host {
                t["headers"] = json!({ "Host": host });
            }
            if let Some(size) = early_data {
                t["max_early_data"] = json!(size);
                t["early_data_header_name"] = json!("Sec-WebSocket-Protocol");
            }
            t
        }
        Network::Grpc => json!({
            "type": "grpc",
            "service_name": profile.path.as_deref().unwrap_or_default()
        }),
        Network::H2 => {
            let mut t = json!({ "type": "http", "path": path });
            if let Some(host) = host {
                t["host"] = json!(host.split(',').collect::<Vec<_>>());
            }
            t
        }
        Network::HttpUpgrade => {
            let mut t = json!({ "type": "httpupgrade", "path": path });
            if let Some(host) = host {
                t["host"] = json!(host);
            }
            t
        }
        Network::Quic => json!({ "type": "quic" }),
        Network::Tcp if profile.header_type.as_deref() == Some("http") => {
            bail!("TCP with HTTP header needs the xray core")
        }
        Network::Tcp => return Ok(None),
        Network::Xhttp | Network::Kcp => bail!(
            "The {} transport needs the xray core. Remove the core override from '{}'",
            profile.network,
            profile.label()
        ),
    }))
}

fn build_tls(profile: &ProfileItem, config: &AppConfig, quic: bool) -> Result<Option<Value>> {
    if profile.stream_security == StreamSecurity::None {
        return Ok(None);
    }
    // sing-box pins the hash of the public key, which a certificate hash cannot be turned into
    if profile.stream_security == StreamSecurity::Tls && profile.pinned_cert_sha256.is_some() {
        bail!(
            "sing-box cannot check the pinned certificate of '{}', and connecting without that \
             check is not safe. {}",
            profile.label(),
            match profile.core_override {
                Some(_) => "Remove the core override",
                None => "To give up the pin, clear pinned_cert_sha256 of this server",
            }
        );
    }
    let sni = profile
        .sni
        .as_deref()
        .or(profile.host.as_deref())
        .filter(|s| !s.is_empty())
        .unwrap_or(&profile.address);
    let mut tls = json!({ "enabled": true, "server_name": sni });
    if profile.allow_insecure {
        tls["insecure"] = json!(true);
    }
    if let Some(alpn) = &profile.alpn {
        tls["alpn"] = json!(alpn.split(',').map(str::trim).collect::<Vec<_>>());
    }
    let reality = profile.stream_security == StreamSecurity::Reality;
    if reality {
        tls["reality"] = json!({
            "enabled": true,
            "public_key": profile.public_key.as_deref().unwrap_or_default(),
            "short_id": profile.short_id.as_deref().unwrap_or_default()
        });
    }
    if !quic {
        let fingerprint = profile.fingerprint.as_deref().filter(|f| !f.is_empty());
        if reality || fingerprint.is_some() {
            tls["utls"] = json!({
                "enabled": true,
                "fingerprint": fingerprint.unwrap_or("chrome")
            });
        }
        if config.fragment.enabled {
            tls["fragment"] = json!(true);
        }
    }
    Ok(Some(tls))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plan::{self, Route};
    use crate::models::profile::CoreType;

    #[test]
    fn dns_addresses_become_typed_servers() {
        let doh = dns_server("t", "https://dns.google/dns-query").unwrap();
        assert_eq!(doh["type"], "https");
        assert_eq!(doh["server"], "dns.google");
        assert_eq!(doh["path"], "/dns-query");
        assert_eq!(doh["domain_resolver"], "direct-dns");
        let plain = dns_server("t", "8.8.8.8").unwrap();
        assert_eq!(plain["type"], "udp");
        assert!(plain["domain_resolver"].is_null());
        assert_eq!(
            dns_server("t", "tcp://1.1.1.1:5353").unwrap()["server_port"],
            5353
        );
        assert_eq!(
            dns_server("t", "2606:4700::1111").unwrap()["server"],
            "2606:4700::1111"
        );
        assert!(dns_server("t", "ftp://x").is_err());
    }

    #[test]
    fn a_pinned_certificate_is_never_ignored() {
        let config = AppConfig::default();
        for kind in [
            ConfigType::Hysteria2,
            ConfigType::Tuic,
            ConfigType::AnyTls,
            ConfigType::Trojan,
        ] {
            let mut server = ProfileItem::new(kind, "h.com".into(), 443);
            server.stream_security = StreamSecurity::Tls;
            server.allow_insecure = true;
            assert!(build_outbound(&server, "proxy", &config).is_ok());
            server.pinned_cert_sha256 = Some("ab".repeat(32));
            let error = build_outbound(&server, "proxy", &config).unwrap_err();
            assert!(error.to_string().contains("pinned certificate"));
        }
    }

    #[test]
    fn rules_follow_xray_semantics() {
        let rule = RoutingRule {
            domain: Some(vec!["domain:a.com".into(), "plain".into()]),
            ip: Some(vec!["10.0.0.0/8".into(), "geoip:private".into()]),
            port: Some("53,1000-2000".into()),
            ..RoutingRule::new("block")
        };
        let out = build_rule(&rule, &mut RuleSets::default()).unwrap();
        assert_eq!(out["mode"], "and");
        assert_eq!(out["action"], "reject");
        assert_eq!(out["rules"][0]["domain_suffix"], json!(["a.com"]));
        assert_eq!(out["rules"][0]["domain_keyword"], json!(["plain"]));
        assert_eq!(out["rules"][1]["ip_is_private"], true);
        assert_eq!(out["rules"][2]["port_range"], json!(["1000:2000"]));
    }

    #[test]
    fn exclamation_mark_means_every_other_address() {
        let ips = ["!10.0.0.0/8", "!geoip:private", "1.1.1.1"].map(String::from);
        let sets = &mut RuleSets::default();
        let out = ip_matcher(&ips, sets).unwrap();
        assert_eq!(out["mode"], "or");
        assert_eq!(out["rules"][0]["ip_cidr"], json!(["1.1.1.1"]));
        assert_eq!(out["rules"][1]["invert"], true);
        assert_eq!(out["rules"][1]["ip_cidr"], json!(["10.0.0.0/8"]));
        assert_eq!(out["rules"][1]["ip_is_private"], true);
        assert_eq!(ip_matcher(&ips[..1], sets).unwrap()["invert"], true);
    }

    fn plan() -> Plan {
        Plan {
            core: CoreType::Xray,
            nodes: Vec::new(),
            targets: Vec::new(),
            route: Route {
                rules: Vec::new(),
                last: "proxy".to_string(),
                domain_strategy: "AsIs".to_string(),
            },
            warnings: Vec::new(),
        }
    }

    #[test]
    fn tunnel_lets_both_cores_through() {
        let cores = ["/opt/xray-linux-64", "/usr/bin/sing-box"].map(PathBuf::from);
        let config = AppConfig::default();
        let tun = generate_tun(&plan(), &config, &cores, Servers::Inside, Ipv6::On).unwrap();
        assert_eq!(tun["route"]["rules"][1]["process_path"], json!(cores));
    }

    #[test]
    fn the_kill_switch_does_not_go_by_ports_alone() {
        let mut config = AppConfig::default();
        for (is_on, expected) in [
            (false, Value::Null),
            (true, json!("address_and_port_dependent")),
        ] {
            config.general.kill_switch = is_on;
            let tun = generate_tun(&plan(), &config, &[], Servers::Inside, Ipv6::On).unwrap();
            assert_eq!(tun["inbounds"][0]["udp_mapping"], expected);
        }
    }

    #[test]
    fn tunnel_gets_by_without_ipv6() {
        let plan = plan();
        let mut config = AppConfig::default();
        config.dns.query_strategy = "UseIPv6".to_string();
        for (ipv6, addresses, strict, strategy) in [
            (Ipv6::On, 2, true, "ipv6_only"),
            (Ipv6::Off, 1, true, "ipv4_only"),
            (Ipv6::Missing, 1, false, "ipv4_only"),
        ] {
            let card = build_tun_inbound(ipv6, false);
            assert_eq!(card["address"].as_array().unwrap().len(), addresses);
            assert_eq!(card["strict_route"], strict);
            let mut sets = RuleSets::default();
            let dns = build_tun_dns(&plan, &config, None, ipv6, &mut sets).unwrap();
            assert_eq!(dns["strategy"], strategy);
        }
    }

    #[test]
    fn tunnel_decides_for_programs_in_the_order_of_the_rules() {
        let rule = |outbound: &str, process: Option<&str>, inbound: Option<&str>| RoutingRule {
            process: process.map(|p| vec![p.to_string()]),
            inbound: inbound.map(|p| vec![p.to_string()]),
            port: process.is_none().then(|| "80".to_string()),
            ..RoutingRule::new(outbound)
        };
        let rules = [
            rule("direct", None, None),
            rule("proxy", Some("/a"), Some("socks")),
            rule("direct", Some("/b"), Some("lan")),
            rule("block", Some("/c"), None),
            rule("direct", None, None),
        ];
        let out = program_rules(&rules, &mut RuleSets::default()).unwrap();
        assert_eq!(out.len(), 3, "{out:?}");
        assert_eq!(out[0]["outbound"], "direct");
        let all: Vec<&str> = match cfg!(windows) {
            true => vec!["\\a", "\\b", "\\c"],
            false => vec!["/a", "/b", "/c"],
        };
        assert_eq!(out[0]["rules"][1]["process_path"], json!(all));
        assert_eq!(out[1]["outbound"], "to-proxy");
        assert!(out[1]["inbound"].is_null());
        assert_eq!(out[2]["action"], "reject");
    }

    /// Otherwise TUN could not stay while another server is chosen.
    #[test]
    fn the_tunnel_is_the_same_for_every_server() {
        let mut config = AppConfig::default();
        config.routing.routing_mode = RoutingMode::Global;
        let tunnel = |address: &str, servers: Servers| {
            let server = ProfileItem::new(ConfigType::Trojan, address.into(), 443);
            let (core, nodes) = plan::resolve(&server, &[], &[], CoreType::Xray).unwrap();
            let plan = Plan {
                core,
                nodes,
                targets: Vec::new(),
                route: Route {
                    rules: Vec::new(),
                    last: "proxy".into(),
                    domain_strategy: "AsIs".into(),
                },
                warnings: Vec::new(),
            };
            let cores = [PathBuf::from("/bin/xray")];
            generate_tun(&plan, &config, &cores, servers, Ipv6::On).unwrap()
        };
        let [name, address] = ["Server.example", "192.0.2.1"];
        let same = tunnel(name, Servers::InFiles);
        assert_eq!(same, tunnel(address, Servers::InFiles));
        let sets = same["route"]["rule_set"].as_array().unwrap();
        for (set, tag) in sets.iter().zip(tun::SERVER_SETS) {
            assert_eq!(set["tag"], tag);
            let direct = json!({ "rule_set": [tag], "outbound": "direct" });
            assert!(same["route"]["rules"].as_array().unwrap().contains(&direct));
        }
        let lookup = json!([{ "rule_set": ["server-names"], "server": "direct-dns" }]);
        assert_eq!(same["dns"]["rules"], lookup);

        // One that is only shown needs no files. sing-box knows names in small letters
        let shown = [name, address].map(|a| tunnel(a, Servers::Inside));
        assert!(shown.iter().all(|t| t["route"]["rule_set"] == json!([])));
        for (tunnel, rule) in shown.iter().zip([
            json!({ "domain": ["server.example"], "outbound": "direct" }),
            json!({ "ip_cidr": ["192.0.2.1"], "outbound": "direct" }),
        ]) {
            let rules = tunnel["route"]["rules"].as_array().unwrap();
            assert!(rules.contains(&rule), "{rules:?}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn one_program_is_enough() {
        let programs = ["curl", "/usr/bin/ssh", "/Applications/A.app/"];
        let rule = RoutingRule {
            process: Some(programs.map(String::from).to_vec()),
            inbound: Some(vec!["lan".into()]),
            ..RoutingRule::new("direct")
        };
        let out = build_rule(&rule, &mut RuleSets::default()).unwrap();
        assert_eq!(out["rules"][0]["inbound"], json!(["lan-in"]));
        let program = &out["rules"][1];
        assert_eq!(program["mode"], "or");
        assert_eq!(program["rules"][0]["process_name"], json!(["curl"]));
        assert_eq!(program["rules"][1]["process_path"], json!(["/usr/bin/ssh"]));
        let folder = json!(["^/Applications/A\\.app/"]);
        assert_eq!(program["rules"][2]["process_path_regex"], folder);
    }
}
