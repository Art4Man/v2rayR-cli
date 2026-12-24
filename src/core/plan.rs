use crate::models::app_config::{AppConfig, RoutingMode};
use crate::models::profile::{ConfigType, CoreType, ProfileItem};
use crate::models::routing::{RoutingRule, RoutingRuleset};
use crate::models::subscription::SubItem;
use crate::services::{app_logger, storage};
use anyhow::{bail, Context, Result};

/// One proxy server, optionally dialed through another one, and optionally with a last
/// server that is dialed through it.
#[derive(Debug, Clone)]
pub struct Node {
    pub profile: ProfileItem,
    pub via: Option<ProfileItem>,
    pub exit: Option<ProfileItem>,
}

impl Node {
    /// From the server that talks to the sites to the one this computer talks to.
    pub fn hops(&self) -> impl Iterator<Item = &ProfileItem> {
        let hops = [self.exit.as_ref(), Some(&self.profile), self.via.as_ref()];
        hops.into_iter().flatten()
    }
}

/// Everything a config generator needs, with storage lookups already done.
#[derive(Debug, Clone)]
pub struct Plan {
    pub core: CoreType,
    pub nodes: Vec<Node>,
    pub rules: Vec<RoutingRule>,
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
    let servers = storage::load_servers()?;
    let subs = storage::load_subscriptions()?;
    let (core, nodes) = resolve(profile, &servers, &subs, config.core.default_core)?;
    Ok(Plan {
        core,
        nodes,
        rules: active_rules(config)?,
    })
}

pub fn active_rules(config: &AppConfig) -> Result<Vec<RoutingRule>> {
    let ruleset = match config.routing.routing_mode {
        RoutingMode::Direct => return Ok(Vec::new()),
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
    Ok(ruleset.rules.into_iter().filter(|r| r.enabled).collect())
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
    subs: &[SubItem],
    default_core: CoreType,
) -> Result<(CoreType, Vec<Node>)> {
    if profile.config_type != ConfigType::Group {
        let node = make_node(profile, None, servers, subs)?;
        let core = node_core(&node, default_core)?;
        return Ok((core, vec![node]));
    }

    let mut candidates = Vec::new();
    for member in group_members(profile, servers) {
        let node = make_node(member, Some(profile), servers, subs)?;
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

/// Ids of the servers before and after `profile`: its own setting, or else the one of the
/// group it is used in, or else the one of its subscription.
pub fn chain<'a>(
    profile: &'a ProfileItem,
    group: Option<&'a ProfileItem>,
    subs: &'a [SubItem],
) -> (Option<&'a String>, Option<&'a String>) {
    let sub_id = profile.subscription_id.as_ref();
    let sub = subs.iter().find(|s| Some(&s.id) == sub_id);
    // The chain servers may be members or in the subscription themselves
    let other = |id: &&String| **id != profile.id;
    let via = profile.via.as_ref();
    let via = via.or_else(|| group?.via.as_ref());
    let exit = profile.exit.as_ref();
    let exit = exit.or_else(|| group?.exit.as_ref());
    (
        via.or_else(|| sub?.via.as_ref()).filter(other),
        exit.or_else(|| sub?.exit.as_ref()).filter(other),
    )
}

fn make_node(
    profile: &ProfileItem,
    group: Option<&ProfileItem>,
    servers: &[ProfileItem],
    subs: &[SubItem],
) -> Result<Node> {
    let find = |id: Option<&String>, what: &str| -> Result<Option<ProfileItem>> {
        let Some(id) = id else {
            return Ok(None);
        };
        let server = servers.iter().find(|s| s.id == *id).with_context(|| {
            format!(
                "The {} server of '{}' no longer exists. Choose another one where it was set: \
                 the server, its group or its subscription",
                what,
                profile.label()
            )
        })?;
        if server.config_type == ConfigType::Group {
            bail!("The group '{}' cannot be part of a chain", server.label());
        }
        Ok(Some(server.clone()))
    };
    let (via, exit) = chain(profile, group, subs);
    Ok(Node {
        profile: profile.clone(),
        via: find(via, "front")?,
        exit: find(exit, "exit")?,
    })
}

fn node_core(node: &Node, default_core: CoreType) -> Result<CoreType> {
    let runs = |core: &CoreType| node.hops().all(|h| h.effective_core(*core) == *core);
    let wanted = [Some(&node.profile), node.via.as_ref(), node.exit.as_ref()];
    let mut wanted = wanted
        .into_iter()
        .flatten()
        .map(|hop| hop.effective_core(default_core));
    wanted.find(runs).with_context(|| {
        let names: Vec<String> = node.hops().map(|h| format!("'{}'", h.label())).collect();
        format!("The chain {} needs different cores", names.join(", "))
    })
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
        let (core, nodes) = resolve(&group, &servers, &[], CoreType::Xray).unwrap();
        assert_eq!(core, CoreType::Singbox);
        assert_eq!(nodes.len(), 3);
    }

    #[test]
    fn chain_picks_a_core_both_hops_support() {
        let front = server(ConfigType::Hysteria2);
        let mut exit = server(ConfigType::VLESS);
        exit.via = Some(front.id.clone());
        let servers = vec![front, exit.clone()];
        let (core, _) = resolve(&exit, &servers, &[], CoreType::Xray).unwrap();
        assert_eq!(core, CoreType::Singbox);
        exit.network = Network::Xhttp;
        assert!(resolve(&exit, &servers, &[], CoreType::Xray).is_err());
    }

    #[test]
    fn the_closest_setting_decides_the_chain() {
        let named = |name: &str| {
            let mut s = server(ConfigType::VLESS);
            s.id = name.into();
            s.subscription_id = Some("sub".into());
            s
        };
        let mut own = named("own");
        own.via = Some("b".into());
        let mut servers = vec![named("a"), named("b"), named("c"), named("plain"), own];
        let mut sub = SubItem::new("https://s".into(), "s".into());
        sub.id = "sub".into();
        sub.via = Some("a".into());
        sub.exit = Some("c".into());
        let subs = [sub];
        let hops = |profile: &ProfileItem, servers: &[ProfileItem]| -> Vec<String> {
            let (_, nodes) = resolve(profile, servers, &subs, CoreType::Xray).unwrap();
            let ids = |n: &Node| n.hops().map(|h| h.id.clone()).collect::<Vec<_>>().join("<");
            nodes.iter().map(ids).collect()
        };
        // The chain servers are in the subscription themselves and must not dial themselves
        for (index, expected) in ["c<a", "c<b<a", "c<a", "c<plain<a", "c<own<b"]
            .into_iter()
            .enumerate()
        {
            assert_eq!(hops(&servers[index], &servers), [expected]);
        }

        let mut group = server(ConfigType::Group);
        group.members = vec!["plain".into(), "own".into()];
        group.via = Some("c".into());
        group.exit = Some("a".into());
        assert_eq!(hops(&group, &servers), ["a<plain<c", "a<own<b"]);

        // Never quietly without the hop the user asked for
        servers.remove(0);
        assert!(resolve(&servers[2], &servers, &subs, CoreType::Xray).is_err());
    }
}
