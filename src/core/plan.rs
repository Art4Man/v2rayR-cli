use crate::core::manager;
use crate::models::app_config::{AppConfig, RoutingMode};
use crate::models::profile::{ConfigType, CoreType, ProfileItem};
use crate::models::routing::{RoutingRule, RoutingRuleset, SERVER};
use crate::services::{app_logger, storage};
use anyhow::{bail, Context, Result};

/// One proxy server, optionally dialed through another one.
#[derive(Debug, Clone)]
pub struct Node {
    pub profile: ProfileItem,
    pub via: Option<ProfileItem>,
}

/// Everything a config generator needs, with storage lookups already done.
#[derive(Debug, Clone)]
pub struct Plan {
    pub core: CoreType,
    pub nodes: Vec<Node>,
    /// Other servers that rules send traffic to
    pub targets: Vec<Target>,
    pub route: Route,
    /// Rules that do not do what they say
    pub warnings: Vec<String>,
}

/// A server or group with the tag that rules use for it.
#[derive(Debug, Clone)]
pub struct Target {
    pub tag: String,
    pub nodes: Vec<Node>,
}

impl Target {
    /// The nodes with their own tags. A lone node has the tag of the target.
    pub fn tagged(&self) -> impl Iterator<Item = (String, &Node)> {
        let is_group = self.is_group();
        self.nodes.iter().enumerate().map(move |(i, node)| {
            let tag = match is_group {
                true => format!("{}-{}", self.tag, i),
                false => self.tag.clone(),
            };
            (tag, node)
        })
    }

    pub fn is_group(&self) -> bool {
        self.nodes.len() > 1
    }
}

/// The rules in use, and what goes for the rest.
#[derive(Debug, Clone)]
pub struct Route {
    pub rules: Vec<RoutingRule>,
    /// Where traffic goes that no rule matches
    pub last: String,
    pub domain_strategy: String,
}

impl Route {
    /// The rules that connections follow.
    pub fn for_routing(&self) -> impl Iterator<Item = &RoutingRule> {
        self.rules.iter().filter(|r| r.is_for_routing())
    }

    /// Sites with their own DNS server, and whether that is the direct one.
    pub fn for_dns(&self) -> impl Iterator<Item = (&Vec<String>, bool)> {
        let rules = self.rules.iter().filter(|r| r.is_for_dns());
        rules.filter_map(|r| Some((r.domain.as_ref()?, r.outbound_tag == "direct")))
    }

    fn outbounds(&mut self) -> impl Iterator<Item = &mut String> {
        let rules = self.rules.iter_mut().map(|r| &mut r.outbound_tag);
        rules.chain(std::iter::once(&mut self.last))
    }

    /// Ids of the servers that rules send traffic to.
    fn server_ids(&self) -> Vec<&str> {
        let rules = self.rules.iter().filter(|r| r.is_for_routing());
        let tags = rules.map(|r| &r.outbound_tag);
        let tags = tags.chain(std::iter::once(&self.last));
        let mut ids: Vec<&str> = tags.filter_map(|tag| tag.strip_prefix(SERVER)).collect();
        ids.sort();
        ids.dedup();
        ids
    }
}

impl Plan {
    /// The connected server, and those that rules name.
    pub fn exits(&self) -> impl Iterator<Item = Target> + '_ {
        let connected = Target {
            tag: "proxy".to_string(),
            nodes: self.nodes.clone(),
        };
        std::iter::once(connected).chain(self.targets.iter().cloned())
    }

    /// `tag`, unless the connection has no such server any more.
    pub fn tag_or_proxy<'a>(&self, tag: &'a str) -> &'a str {
        match self.targets.iter().any(|t| t.tag == tag) {
            true => tag,
            false => "proxy",
        }
    }

    /// Hosts the core itself has to reach directly.
    pub fn server_addresses(&self) -> Vec<String> {
        let targets = self.targets.iter().flat_map(|t| &t.nodes);
        let mut hosts: Vec<String> = self
            .nodes
            .iter()
            .chain(targets)
            .map(|n| n.via.as_ref().unwrap_or(&n.profile).address.clone())
            .collect();
        hosts.sort();
        hosts.dedup();
        hosts
    }
}

pub fn build(profile: &ProfileItem, config: &AppConfig) -> Result<Plan> {
    let route = active_route(config)?;
    let needs_others = profile.config_type == ConfigType::Group
        || profile.via.is_some()
        || !route.server_ids().is_empty();
    let servers = match needs_others {
        true => storage::load_servers()?,
        false => Vec::new(),
    };
    with_route(profile, &servers, config.core.default_core, route)
}

fn with_route(
    profile: &ProfileItem,
    servers: &[ProfileItem],
    default_core: CoreType,
    mut route: Route,
) -> Result<Plan> {
    let default_core = preferred_core(profile, servers, default_core, &route);
    let (core, nodes) = resolve(profile, servers, default_core)?;
    let mut targets = Vec::new();
    let mut warnings = Vec::new();
    let ids: Vec<String> = route.server_ids().into_iter().map(String::from).collect();
    for id in ids {
        let tag = format!("{}{}", SERVER, id);
        let found = servers.iter().find(|s| s.id == id);
        if id != profile.id {
            let nodes = found
                .context("the server no longer exists")
                .and_then(|server| target_nodes(server, servers, core));
            match nodes {
                Ok(nodes) => {
                    targets.push(Target { tag, nodes });
                    continue;
                }
                Err(e) => warnings.push(format!(
                    "The route sends traffic to '{}', which now goes through the connected server: {:#}",
                    found.map_or(id.clone(), ProfileItem::label),
                    e
                )),
            }
        }
        for outbound in route.outbounds().filter(|o| **o == tag) {
            *outbound = "proxy".to_string();
        }
    }
    Ok(Plan {
        core,
        nodes,
        targets,
        route,
        warnings,
    })
}

/// All servers of a connection run in one core, so this is the one that most of the servers in
/// the route support, as long as `profile` can use it.
pub fn preferred_core(
    profile: &ProfileItem,
    servers: &[ProfileItem],
    default_core: CoreType,
    route: &Route,
) -> CoreType {
    let ids = route.server_ids();
    if ids.is_empty() {
        return default_core;
    }
    let other = match default_core {
        CoreType::Singbox => CoreType::Xray,
        _ => CoreType::Singbox,
    };
    let unusable = |default: &CoreType| {
        let Ok((core, _)) = resolve(profile, servers, *default) else {
            return usize::MAX;
        };
        let targets = servers.iter().filter(|s| ids.contains(&s.id.as_str()));
        targets
            .filter(|s| s.id != profile.id && target_nodes(s, servers, core).is_err())
            .count()
    };
    let best = [default_core, other].into_iter().min_by_key(unusable);
    best.unwrap_or(default_core)
}

fn target_nodes(
    server: &ProfileItem,
    servers: &[ProfileItem],
    core: CoreType,
) -> Result<Vec<Node>> {
    let mut server = server.clone();
    if server.config_type == ConfigType::Group {
        // Leaves out the members that need the other core
        server.core_override = Some(core);
    }
    let (needed, nodes) = resolve(&server, servers, core)?;
    if needed != core {
        bail!("it needs {} and the connection uses {}", needed, core);
    }
    let raw = nodes.iter().find_map(|n| n.profile.raw_config(core));
    if raw.is_some_and(manager::is_full_config) {
        bail!("it is a complete custom config");
    }
    Ok(nodes)
}

pub fn active_route(config: &AppConfig) -> Result<Route> {
    let route = match config.routing.routing_mode {
        RoutingMode::Direct => RoutingRuleset {
            final_outbound: "direct".to_string(),
            ..RoutingRuleset::new("")
        },
        RoutingMode::Global => RoutingRuleset::default_global(),
        RoutingMode::Rule => storage::load_routing_rulesets()?
            .into_iter()
            .find(|r| r.id == config.routing.active_ruleset)
            .with_context(|| {
                format!(
                    "Routing ruleset '{}' does not exist. Pick one with: v2rayr routing set <id>",
                    config.routing.active_ruleset
                )
            })?,
    };
    let general = || config.routing.domain_strategy.clone();
    Ok(Route {
        rules: route.rules.into_iter().filter(|r| r.enabled).collect(),
        last: route.final_outbound,
        domain_strategy: route.domain_strategy.unwrap_or_else(general),
    })
}

pub fn group_members<'a>(group: &ProfileItem, servers: &'a [ProfileItem]) -> Vec<&'a ProfileItem> {
    servers
        .iter()
        .filter(|s| s.config_type != ConfigType::Group)
        .filter(|s| {
            group.members.contains(&s.id)
                || (group.member_sub.is_some() && group.member_sub == s.subscription_id)
        })
        .collect()
}

pub fn resolve(
    profile: &ProfileItem,
    servers: &[ProfileItem],
    default_core: CoreType,
) -> Result<(CoreType, Vec<Node>)> {
    if profile.config_type != ConfigType::Group {
        let node = make_node(profile, servers)?;
        let core = node_core(&node, default_core)?;
        return Ok((core, vec![node]));
    }

    let mut candidates = Vec::new();
    for member in group_members(profile, servers) {
        let node = make_node(member, servers)?;
        let as_xray = node_core(&node, CoreType::Xray);
        let as_singbox = node_core(&node, CoreType::Singbox);
        if let (Ok(a), Ok(b)) = (as_xray, as_singbox) {
            candidates.push((node, a == CoreType::Xray, b == CoreType::Singbox));
        }
    }
    if candidates.is_empty() {
        bail!("Group '{}' has no usable servers", profile.label());
    }

    let xray_count = candidates.iter().filter(|c| c.1).count();
    let singbox_count = candidates.iter().filter(|c| c.2).count();
    let core = match profile.core_override {
        Some(core) => core,
        None if xray_count == singbox_count => default_core,
        None if xray_count > singbox_count => CoreType::Xray,
        None => CoreType::Singbox,
    };
    let total = candidates.len();
    let nodes: Vec<Node> = candidates
        .into_iter()
        .filter(|c| if core == CoreType::Singbox { c.2 } else { c.1 })
        .map(|c| c.0)
        .collect();
    if nodes.is_empty() {
        bail!("No server in '{}' can run on {}", profile.label(), core);
    }
    if nodes.len() < total {
        app_logger::warn(
            "group_skip",
            &format!(
                "{} server(s) in '{}' cannot run on {} and were skipped",
                total - nodes.len(),
                profile.label(),
                core
            ),
        );
    }
    Ok((core, nodes))
}

fn make_node(profile: &ProfileItem, servers: &[ProfileItem]) -> Result<Node> {
    let via = match &profile.via {
        None => None,
        Some(id) => {
            let front = servers.iter().find(|s| &s.id == id).with_context(|| {
                format!("Front server of '{}' no longer exists", profile.label())
            })?;
            if front.id == profile.id || front.config_type == ConfigType::Group {
                bail!("'{}' cannot be used as a front server", front.label());
            }
            Some(front.clone())
        }
    };
    Ok(Node {
        profile: profile.clone(),
        via,
    })
}

fn node_core(node: &Node, default_core: CoreType) -> Result<CoreType> {
    let core = node.profile.effective_core(default_core);
    let Some(via) = &node.via else {
        return Ok(core);
    };
    if via.effective_core(core) == core {
        return Ok(core);
    }
    let core = via.effective_core(default_core);
    if node.profile.effective_core(core) == core {
        return Ok(core);
    }
    bail!(
        "'{}' and its front server '{}' need different cores",
        node.profile.label(),
        via.label()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::profile::{Network, StreamSecurity};

    fn server(t: ConfigType) -> ProfileItem {
        ProfileItem::new(t, "example.com".into(), 443)
    }

    #[test]
    fn group_uses_the_core_most_members_support() {
        let mut xhttp = server(ConfigType::VLESS);
        xhttp.network = Network::Xhttp;
        let servers = vec![
            server(ConfigType::Hysteria2),
            server(ConfigType::Tuic),
            server(ConfigType::VLESS),
            xhttp,
        ];
        let mut group = server(ConfigType::Group);
        group.members = servers.iter().map(|s| s.id.clone()).collect();
        let (core, nodes) = resolve(&group, &servers, CoreType::Xray).unwrap();
        assert_eq!(core, CoreType::Singbox);
        assert_eq!(nodes.len(), 3);
    }

    #[test]
    fn servers_of_a_route_decide_about_the_core() {
        let mut connected = server(ConfigType::VLESS);
        connected.stream_security = StreamSecurity::Tls;
        let hysteria = server(ConfigType::Hysteria2);
        let mut xhttp = server(ConfigType::VLESS);
        xhttp.network = Network::Xhttp;
        xhttp.stream_security = StreamSecurity::Tls;
        let servers = [connected.clone(), hysteria.clone(), xhttp.clone()];
        let to = |server: &ProfileItem| RoutingRule::new(&format!("{}{}", SERVER, server.id));
        let plan = |rules: Vec<RoutingRule>, last: &str| {
            let route = Route {
                rules,
                last: last.to_string(),
                domain_strategy: "AsIs".to_string(),
            };
            with_route(&connected, &servers, CoreType::Xray, route).unwrap()
        };

        let one = plan(vec![to(&hysteria), to(&hysteria)], "direct");
        assert_eq!((one.core, one.targets.len()), (CoreType::Singbox, 1));
        assert_eq!(one.targets[0].tag, one.route.rules[0].outbound_tag);
        assert!(one.warnings.is_empty());

        // Both cannot run at once, so one of them is replaced by the connected server
        let both = plan(vec![to(&hysteria), to(&xhttp)], "proxy");
        assert_eq!((both.core, both.targets.len()), (CoreType::Xray, 1));
        assert_eq!(both.route.rules[0].outbound_tag, "proxy");
        assert_eq!(both.warnings.len(), 1);

        let same = plan(vec![to(&connected)], "server-gone");
        assert_eq!(same.route.rules[0].outbound_tag, "proxy");
        assert_eq!((same.targets.len(), same.warnings.len()), (0, 1));
        assert_eq!(same.route.last, "proxy");
    }

    #[test]
    fn chain_picks_a_core_both_hops_support() {
        let front = server(ConfigType::Hysteria2);
        let mut exit = server(ConfigType::VLESS);
        exit.via = Some(front.id.clone());
        let servers = vec![front, exit.clone()];
        let (core, _) = resolve(&exit, &servers, CoreType::Xray).unwrap();
        assert_eq!(core, CoreType::Singbox);
        exit.network = Network::Xhttp;
        assert!(resolve(&exit, &servers, CoreType::Xray).is_err());
    }
}
