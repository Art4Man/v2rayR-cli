use crate::models::app_config::DOMAIN_STRATEGIES;
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

pub const OUTBOUNDS: &[&str] = &["proxy", "direct", "block"];
/// A certain server or group instead of the connected one: this and its id
pub const SERVER: &str = "server-";
/// What a rule is for. Empty is both.
pub const RULE_USES: &[&str] = &["", "routing", "dns"];
/// The ports where connections come in: SOCKS, HTTP, and the one for other devices.
const INBOUNDS: &[&str] = &["socks", "http", "lan"];
/// What the cores can recognise. They accept any word here, but others never match.
const PROTOCOLS: &[&str] = &[
    "http",
    "tls",
    "quic",
    "bittorrent",
    "dns",
    "stun",
    "dtls",
    "ssh",
    "rdp",
    "ntp",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutingRuleset {
    pub id: String,
    pub remarks: String,
    /// Where traffic goes that no rule matches
    #[serde(default = "proxy")]
    pub final_outbound: String,
    /// Used instead of the general setting
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_strategy: Option<String>,
    /// Where newer rules come from
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub rules: Vec<RoutingRule>,
}

fn proxy() -> String {
    "proxy".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutingRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remarks: Option<String>,
    pub outbound_tag: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    /// Program names, paths, or folders ending with a slash
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbound: Option<Vec<String>>,
    /// `routing` or `dns` when the rule is only for one of them
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_for: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

impl RoutingRule {
    pub fn new(outbound: &str) -> Self {
        Self {
            remarks: None,
            outbound_tag: outbound.to_string(),
            domain: None,
            ip: None,
            port: None,
            protocol: None,
            network: None,
            process: None,
            inbound: None,
            use_for: None,
            enabled: true,
        }
    }

    /// Whether connections follow the rule.
    pub fn is_for_routing(&self) -> bool {
        self.use_for.as_deref() != Some("dns")
    }

    /// Whether the rule decides where the names of its sites are looked up.
    pub fn is_for_dns(&self) -> bool {
        self.use_for.as_deref() != Some("routing") && self.outbound_tag != "block"
    }

    pub fn has_condition(&self) -> bool {
        self.domain.is_some()
            || self.ip.is_some()
            || self.port.is_some()
            || self.protocol.is_some()
            || self.network.is_some()
            || self.process.is_some()
            || self.inbound.is_some()
    }

    /// Whether every connection matches, so that no rule after this one is ever used.
    pub fn matches_everything(&self) -> bool {
        let is_everything = |value: &Option<String>, all: &[&str]| {
            value.as_deref().is_none_or(|v| all.contains(&v.trim()))
        };
        let mut ips = self.ip.iter().flatten();
        self.is_for_routing()
            && self.domain.is_none()
            && self.protocol.is_none()
            && self.process.is_none()
            && self.inbound.is_none()
            && ips.all(|ip| ["0.0.0.0/0", "::/0"].contains(&ip.as_str()))
            && is_everything(&self.port, &["0-65535", "1-65535"])
            && is_everything(&self.network, &["tcp,udp", "udp,tcp"])
    }

    /// The conditions as one line of text.
    pub fn summary(&self) -> String {
        let list = |name: &str, values: &Option<Vec<String>>| {
            let values = values.as_ref()?;
            Some(format!("{}:{}", name, values.join(",")))
        };
        let text =
            |name: &str, value: &Option<String>| Some(format!("{}:{}", name, value.as_ref()?));
        [
            list("domain", &self.domain),
            list("ip", &self.ip),
            text("port", &self.port),
            list("proto", &self.protocol),
            text("net", &self.network),
            list("program", &self.process),
            list("from", &self.inbound),
            text("only", &self.use_for),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ")
    }

    /// Finds mistakes that would only show up when the core refuses to start, or never.
    pub fn validate(&self) -> Result<()> {
        check_outbound(&self.outbound_tag)?;
        ensure!(
            self.has_condition(),
            "A rule needs at least one of domain, IP, port, protocol, network, program or inbound"
        );
        match self.use_for.as_deref() {
            None | Some("routing") => {}
            Some("dns") => {
                let others = Self {
                    domain: None,
                    ..self.clone()
                };
                ensure!(
                    self.domain.is_some() && !others.has_condition(),
                    "A rule for DNS needs domains, and no other condition"
                );
                ensure!(self.outbound_tag != "block", "A rule for DNS cannot block");
            }
            Some(other) => bail!(
                "Invalid use '{}'. Valid: {}, or nothing for both",
                other,
                RULE_USES[1..].join(", ")
            ),
        }
        let lists = [
            ("domain", &self.domain),
            ("IP", &self.ip),
            ("protocol", &self.protocol),
            ("program", &self.process),
            ("inbound", &self.inbound),
        ];
        for (name, list) in lists {
            let is_empty = |l: &Vec<String>| l.is_empty() || l.iter().any(|v| v.trim().is_empty());
            ensure!(!list.as_ref().is_some_and(is_empty), "Empty {}", name);
        }
        for domain in self.domain.iter().flatten() {
            check_domain(domain).with_context(|| format!("Invalid domain '{}'", domain))?;
        }
        for ip in self.ip.iter().flatten() {
            check_ip(ip).with_context(|| format!("Invalid IP '{}'", ip))?;
        }
        for part in self.port.iter().flat_map(|p| p.split(',')) {
            let (from, to) = part.split_once('-').unwrap_or((part, part));
            let range = from.trim().parse::<u16>().ok().zip(to.trim().parse().ok());
            if range.is_none_or(|(from, to)| from > to) {
                bail!(
                    "Invalid port '{}'. Use a port or a range like 1000-2000",
                    part
                );
            }
        }
        for protocol in self.protocol.iter().flatten() {
            if !PROTOCOLS.contains(&protocol.as_str()) {
                bail!(
                    "Invalid protocol '{}'. Valid: {}",
                    protocol,
                    PROTOCOLS.join(", ")
                );
            }
        }
        for program in self.process.iter().flatten() {
            // Shorthands of Xray for itself, which v2rayr never sends through its own ports
            ensure!(
                !matches!(program.as_str(), "self/" | "xray/"),
                "'{}' is not supported. Use the name of a program",
                program
            );
        }
        for inbound in self.inbound.iter().flatten() {
            if !INBOUNDS.contains(&inbound.as_str()) {
                bail!(
                    "Invalid inbound '{}'. Valid: {}",
                    inbound,
                    INBOUNDS.join(", ")
                );
            }
        }
        for network in self.network.iter().flat_map(|n| n.split(',')) {
            if !matches!(network.trim(), "tcp" | "udp") {
                bail!("Invalid network '{}'. Valid: tcp, udp", network);
            }
        }
        Ok(())
    }
}

fn check_outbound(tag: &str) -> Result<()> {
    if !OUTBOUNDS.contains(&tag) && !tag.starts_with(SERVER) {
        bail!(
            "Invalid outbound tag '{}'. Must be a server or one of: {}",
            tag,
            OUTBOUNDS.join(", ")
        );
    }
    Ok(())
}

fn check_domain(domain: &str) -> Result<()> {
    let (kind, value) = domain.split_once(':').unwrap_or(("keyword", domain));
    match kind {
        "regexp" => {
            regex::Regex::new(value)?;
        }
        "domain" | "full" | "keyword" if value.contains('*') => {
            bail!("* does not work here. domain:example.com includes everything below it")
        }
        "geosite" | "domain" | "full" | "keyword" | "ext" | "ext-domain" => ensure!(
            !value.is_empty() && !value.contains([' ', '/']),
            "not a domain"
        ),
        "dotless" => {}
        _ => bail!("the prefix must be geosite, domain, full, keyword or regexp"),
    }
    Ok(())
}

fn check_ip(ip: &str) -> Result<()> {
    let ip = ip.strip_prefix('!').unwrap_or(ip);
    if let Some((_, name)) = ip
        .split_once(':')
        .filter(|(kind, _)| matches!(*kind, "geoip" | "ext" | "ext-ip"))
    {
        ensure!(!name.is_empty(), "the name is missing");
        return Ok(());
    }
    let (address, prefix) = ip.split_once('/').unwrap_or((ip, "0"));
    let address: IpAddr = address
        .parse()
        .context("use an address, a range like 10.0.0.0/8, or geoip:<name>")?;
    let longest = if address.is_ipv4() { 32 } else { 128 };
    ensure!(
        prefix.parse::<u8>().is_ok_and(|p| p <= longest),
        "the prefix length must be 0 to {}",
        longest
    );
    Ok(())
}

impl RoutingRuleset {
    pub fn uses_server(&self, id: &str) -> bool {
        let tags = self.rules.iter().map(|r| &r.outbound_tag);
        let mut tags = tags.chain(std::iter::once(&self.final_outbound));
        tags.any(|tag| tag.strip_prefix(SERVER) == Some(id))
    }

    pub fn new(name: &str) -> Self {
        Self {
            id: String::new(),
            remarks: name.to_string(),
            final_outbound: proxy(),
            domain_strategy: None,
            url: None,
            rules: Vec::new(),
        }
    }

    /// Checks everything but the rules.
    pub fn validate(&self) -> Result<()> {
        check_outbound(&self.final_outbound)?;
        if let Some(url) = &self.url {
            let is_web = ["http://", "https://"].iter().any(|s| url.starts_with(s));
            ensure!(
                is_web,
                "The update address must start with https:// or http://"
            );
        }
        if let Some(strategy) = &self.domain_strategy {
            ensure!(
                DOMAIN_STRATEGIES.contains(&strategy.as_str()),
                "Invalid domain strategy '{}'. Valid: {}",
                strategy,
                DOMAIN_STRATEGIES.join(", ")
            );
        }
        Ok(())
    }

    pub fn presets() -> [Self; 4] {
        [
            Self::bypass("default-bypass-cn", "Bypass China", "cn", "cn"),
            Self::bypass("default-bypass-iran", "Bypass Iran", "category-ir", "ir"),
            Self::bypass(
                "default-bypass-russia",
                "Bypass Russia",
                "category-ru",
                "ru",
            ),
            Self::default_global(),
        ]
    }

    fn bypass(id: &str, remarks: &str, geosite: &str, geoip: &str) -> Self {
        let private = "geoip:private".to_string();
        Self {
            id: id.to_string(),
            rules: vec![
                RoutingRule {
                    domain: Some(vec![format!("geosite:{}", geosite)]),
                    ..RoutingRule::new("direct")
                },
                RoutingRule {
                    ip: Some(vec![format!("geoip:{}", geoip), private]),
                    ..RoutingRule::new("direct")
                },
                RoutingRule {
                    domain: Some(vec!["geosite:category-ads-all".to_string()]),
                    ..RoutingRule::new("block")
                },
            ],
            ..Self::new(remarks)
        }
    }

    pub fn default_global() -> Self {
        Self {
            id: "default-global".to_string(),
            rules: vec![RoutingRule {
                ip: Some(vec!["geoip:private".to_string()]),
                ..RoutingRule::new("direct")
            }],
            ..Self::new("Global Proxy")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(field: &str, value: &str) -> Result<()> {
        let mut rule = RoutingRule::new("direct");
        crate::utils::fields::set(&mut rule, field, value)?;
        rule.validate()
    }

    #[test]
    fn finds_mistakes_in_rules() {
        for (field, value) in [
            ("domain", "geosite:cn"),
            (
                "domain",
                "example,domain:ir,full:a.b,keyword:x,regexp:^a.*b$",
            ),
            ("ip", "geoip:cn,!geoip:ir,10.0.0.0/8,::1,2001:db8::/32"),
            ("port", "80,1000-2000,0-65535"),
            ("protocol", "http,bittorrent"),
            ("network", "tcp,udp"),
            ("process", "curl,/usr/bin/ssh,/Applications/Mail.app/"),
            ("inbound", "socks,lan"),
        ] {
            check(field, value).unwrap_or_else(|e| panic!("{field}={value}: {e:#}"));
        }
        for (field, value) in [
            ("domain", "geosit:cn"),
            ("domain", "https://example.com"),
            ("domain", "geosite:"),
            ("domain", "regexp:("),
            ("ip", "geosite:cn"),
            ("ip", "10.0.0.0/33"),
            ("ip", "example.com"),
            ("port", "80;443"),
            ("port", "2000-1000"),
            ("port", "70000"),
            ("protocol", "bitorrent"),
            ("network", "icmp"),
            ("outbound_tag", "drop"),
            ("remarks", "a rule without conditions"),
        ] {
            assert!(check(field, value).is_err(), "{field}={value}");
        }
    }
}
