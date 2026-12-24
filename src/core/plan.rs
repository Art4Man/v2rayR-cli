use crate::models::app_config::{AppConfig, RoutingMode};
use crate::models::profile::{ConfigType, CoreType, ProfileItem};
use crate::models::routing::{RoutingRule, RoutingRuleset};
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
    pub route: Route,
}

/// The rules in use, and what goes for the rest.
#[derive(Debug, Clone)]
pub struct Route {
    pub rules: Vec<RoutingRule>,
    /// Where traffic goes that no rule matches
    pub last: String,
    pub domain_strategy: String,
}

impl Plan {
    pub fn is_group(&self) -> bool {
        self.nodes.len() > 1
    }

    /// Tag of the n-th node; a lone node is simply `proxy`.
    pub fn tag(&self, index: usize) -> String {
        if self.is_group() {
            format!("proxy-{}", index)
        } else {
            "proxy".to_string()
        }
    }

    /// Hosts the core itself has to reach directly.
    pub fn server_addresses(&self) -> Vec<String> {
        let mut hosts: Vec<String> = self
            .nodes
            .iter()
            .map(|n| n.via.as_ref().unwrap_or(&n.profile).address.clone())
            .collect();
        hosts.sort();
        hosts.dedup();
        hosts
    }
}

pub fn build(profile: &ProfileItem, config: &AppConfig) -> Result<Plan> {
    let servers = if profile.config_type == ConfigType::Group || profile.via.is_some() {
        storage::load_servers()?
    } else {
        Vec::new()
    };
    let (core, nodes) = resolve(profile, &servers, config.core.default_core)?;
    Ok(Plan {
        core,
        nodes,
        route: active_route(config)?,
    })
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
    use crate::models::profile::Network;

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
