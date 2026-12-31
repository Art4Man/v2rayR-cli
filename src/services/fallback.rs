//! The servers that take over when the connected one stops answering, in the order the user
//! chose. The 1st is the server the user connects to, the settings hold the ones behind it.

use crate::core::manager;
use crate::core::plan::{chain, group_members};
use crate::core::session::{Replaced, SessionInfo};
use crate::models::app_config::{AppConfig, GeneralConfig};
use crate::models::profile::{ConfigType, ProfileItem};
use crate::models::subscription::SubItem;
use crate::services::speed_test::{self, Failure, TestResult};
use crate::services::{app_logger, storage};
use crate::utils::text::ordinal;
use anyhow::{bail, ensure, Result};
use std::cell::RefCell;
use std::net::IpAddr;
use std::pin::pin;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::Instant;

/// Servers behind the 1st. With more of them it would take too long to try all
pub const MAX: usize = 8;
/// Members of a group that are tested to find out whether the group works
const GROUP_TESTS: usize = 30;
/// How long the servers further up may still answer, once one behind them has
const PREFERENCE: Duration = Duration::from_secs(3);

/// The 2nd server and those behind it, without the ones that were deleted since.
pub fn chosen<'a>(general: &GeneralConfig, servers: &'a [ProfileItem]) -> Vec<&'a ProfileItem> {
    let mut chosen: Vec<&ProfileItem> = Vec::new();
    for id in &general.fallback_servers {
        let is_new = general.active_server_id.as_ref() != Some(id)
            && !chosen.iter().any(|server| server.id == *id);
        chosen.extend(servers.iter().find(|s| is_new && s.id == *id));
    }
    chosen
}

/// The 1st server and those behind it, with their places.
pub fn order<'a>(
    general: &GeneralConfig,
    servers: &'a [ProfileItem],
) -> Vec<(usize, &'a ProfileItem)> {
    let is_first = |s: &&ProfileItem| Some(&s.id) == general.active_server_id.as_ref();
    let first = servers.iter().find(is_first).map(|s| (1, s));
    let others = (2..).zip(chosen(general, servers));
    first.into_iter().chain(others).collect()
}

/// The servers to try when `current` stops answering. None while this is turned off.
pub fn others<'a>(
    general: &GeneralConfig,
    servers: &'a [ProfileItem],
    current: &str,
) -> Vec<(usize, &'a ProfileItem)> {
    if !general.fallback {
        return Vec::new();
    }
    let mut order = order(general, servers);
    order.retain(|(_, server)| server.id != current);
    order
}

/// The servers to try when the one of this connection stops answering. None when nothing can
/// tell whether it still does.
pub fn next<'a>(
    general: &GeneralConfig,
    servers: &'a [ProfileItem],
    session: &SessionInfo,
) -> Vec<(usize, &'a ProfileItem)> {
    match session.can_check {
        true => others(general, servers, &session.server_id),
        false => Vec::new(),
    }
}

/// "your 2nd and 3rd server" when these have a place, to say what is lost with them.
pub fn places(
    general: &GeneralConfig,
    servers: &[ProfileItem],
    of: impl Fn(&ProfileItem) -> bool,
) -> Option<String> {
    let order = order(general, servers).into_iter();
    let places = order.filter(|(_, server)| general.fallback && of(server));
    let places: Vec<String> = places.map(|(place, _)| ordinal(place)).collect();
    (!places.is_empty()).then(|| format!("your {} server", places.join(" and ")))
}

/// "Amsterdam, then Paris", for the user.
pub fn names(servers: &[(usize, &ProfileItem)]) -> Option<String> {
    let names: Vec<String> = servers.iter().map(|(_, server)| server.label()).collect();
    (!names.is_empty()).then(|| names.join(", then "))
}

/// Makes this server the 1st. When it was one of the others, the old 1st gets its place, so
/// that none of the chosen servers is lost. One that was deleted since gets none.
pub fn make_first(general: &mut GeneralConfig, servers: &[ProfileItem], id: &str) {
    let old = general.active_server_id.replace(id.to_string());
    let others = &mut general.fallback_servers;
    let Some(place) = others.iter().position(|other| other == id) else {
        return;
    };
    // Turned off, the list only waits to be used again
    if !general.fallback {
        return;
    }
    let exists = |id: &String| servers.iter().any(|server| server.id == *id);
    match old.filter(|old| old != id && exists(old) && !others.contains(old)) {
        Some(old) => others[place] = old,
        None => {
            others.remove(place);
        }
    }
}

/// Puts servers at a place (2 is the first) and behind it. One that already has a place moves.
/// A new one replaces the server there. Several move the others down, because nobody expects
/// to lose as many of them.
pub fn put(
    general: &mut GeneralConfig,
    servers: &[ProfileItem],
    place: usize,
    ids: &[String],
) -> Result<()> {
    let mut list = chosen_ids(general, servers);
    let index = place.saturating_sub(2);
    if matches!(ids, [id] if !list.contains(id)) && index < list.len() {
        list.remove(index);
    }
    list.retain(|other| !ids.contains(other));
    let mut index = index.min(list.len());
    for id in ids {
        // The shell takes the same server twice
        if !list.contains(id) {
            list.insert(index, id.clone());
            index += 1;
        }
    }
    ensure!(
        list.len() <= MAX,
        "There is only room for {} servers behind the 1st",
        MAX
    );
    general.fallback_servers = list;
    Ok(())
}

/// Takes a server out. Those behind it move up.
pub fn remove(general: &mut GeneralConfig, servers: &[ProfileItem], id: &str) {
    general.fallback_servers = chosen_ids(general, servers);
    general.fallback_servers.retain(|other| other != id);
}

fn chosen_ids(general: &GeneralConfig, servers: &[ProfileItem]) -> Vec<String> {
    let chosen = chosen(general, servers).into_iter();
    chosen.map(|server| server.id.clone()).collect()
}

/// Refuses a server that nothing can test, because it would never be used.
pub fn check(server: &ProfileItem, config: &AppConfig) -> Result<()> {
    let core = server.effective_core(config.core.default_core);
    if server.raw_config(core).is_some_and(manager::is_full_config) {
        bail!(
            "'{}' is a complete custom config. Nothing can test it, so it cannot take over",
            server.label()
        );
    }
    Ok(())
}

/// Servers that must survive when the list is cleaned up, the most important first.
pub fn in_use(general: &GeneralConfig) -> Vec<String> {
    let connected = SessionInfo::load().map(|s| s.server_id);
    let others = general.fallback_servers.iter().filter(|_| general.fallback);
    let first = general.active_server_id.iter();
    let chosen = first.chain(others).cloned();
    connected.into_iter().chain(chosen).collect()
}

/// What `new` stands in for: the 1st server, unless it is that one itself. Also while fallback
/// servers are turned off, so that a reconnect does not make the stand-in the 1st for good.
pub fn replaced(
    general: &GeneralConfig,
    servers: &[ProfileItem],
    new: &ProfileItem,
) -> Option<Replaced> {
    let first = general.active_server_id.as_ref();
    let first = servers.iter().find(|s| Some(&s.id) == first)?;
    (first.id != new.id).then(|| Replaced {
        id: first.id.clone(),
        name: first.label(),
    })
}

/// The hosts that this computer talks to when one of the chosen servers takes over. TUN goes on
/// running then, so it has to know them from the start.
pub fn hosts(general: &GeneralConfig, servers: &[ProfileItem], subs: &[SubItem]) -> Vec<String> {
    let find = |id: &String| servers.iter().find(|s| s.id == *id);
    let others = others(general, servers, "").into_iter();
    let parts = others.flat_map(|(_, server)| parts(server, servers));
    let hosts = parts.map(|part| {
        let front = chain(&part, None, subs).0.and_then(find);
        front.unwrap_or(&part).address.clone()
    });
    hosts.collect()
}

/// Whether an address has to be looked up.
pub fn is_name(address: &str) -> bool {
    !address.is_empty() && address.parse::<IpAddr>().is_err()
}

/// Whether the running connection could not use the chosen servers: TUN does not know the name
/// of one, or an older version that has no fallback servers made the connection.
pub fn needs_reconnect(
    session: &SessionInfo,
    general: &GeneralConfig,
    servers: &[ProfileItem],
    subs: &[SubItem],
) -> bool {
    let Some(known) = &session.tun_names else {
        return !others(general, servers, &session.server_id).is_empty();
    };
    let is_new = |host: &String| is_name(host) && !known.contains(host);
    session.tun && hosts(general, servers, subs).iter().any(is_new)
}

/// The servers to test for a list of servers and groups. A group works when a member does.
struct Tests {
    servers: Vec<ProfileItem>,
    /// Index in the list for each of them
    owners: Vec<usize>,
    count: usize,
}

impl Tests {
    fn new(list: &[&ProfileItem], stored: &[ProfileItem]) -> Self {
        let parts = |(owner, server)| {
            let parts = parts(server, stored).into_iter().take(GROUP_TESTS);
            parts.map(move |part| (owner, part))
        };
        let (owners, servers) = list.iter().copied().enumerate().flat_map(parts).unzip();
        Self {
            servers,
            owners,
            count: list.len(),
        }
    }

    /// One result for everything in the list. `None` while it is not known.
    fn results(&self, results: &[(usize, TestResult)]) -> Vec<Option<TestResult>> {
        let result = |owner: usize| {
            let expected = self.owners.iter().filter(|o| **o == owner).count();
            let of_owner = results.iter().filter(|(i, _)| self.owners[*i] == owner);
            let results: Vec<&TestResult> = of_owner.map(|(_, result)| result).collect();
            let fastest = results.iter().filter_map(|r| r.as_ref().ok()).min();
            match (fastest, results.last()) {
                (Some(delay), _) => Some(Ok(*delay)),
                (None, _) if results.len() < expected => None,
                (None, Some(result)) => Some((*result).clone()),
                (None, None) => Some(Err(Failure::NotTested("The group is empty".to_string()))),
            }
        };
        (0..self.count).map(result).collect()
    }

    fn save(&self, results: Vec<(usize, TestResult)>) -> Result<()> {
        // When nobody answers, that says more about the network than about the servers
        if !results.iter().any(|(_, result)| result.is_ok()) {
            return Ok(());
        }
        storage::save_latencies(&speed_test::by_id(&self.servers, results), true)
    }
}

/// What has to be tested to know whether a server works: itself, or the members of a group.
fn parts(server: &ProfileItem, stored: &[ProfileItem]) -> Vec<ProfileItem> {
    if server.config_type != ConfigType::Group {
        return vec![server.clone()];
    }
    let member = |member: &ProfileItem| ProfileItem {
        via: member.via.clone().or_else(|| server.via.clone()),
        exit: member.exit.clone().or_else(|| server.exit.clone()),
        ..member.clone()
    };
    let members = group_members(server, stored);
    members.into_iter().map(member).collect()
}

/// Tests all servers. The results are in the same order.
pub async fn test(servers: &[&ProfileItem], config: &AppConfig) -> Result<Vec<TestResult>> {
    let tests = Tests::new(servers, &storage::load_servers()?);
    let results = speed_test::real_delays(&tests.servers, config, false).await?;
    let all = tests.results(&results).into_iter().flatten().collect();
    tests.save(results)?;
    Ok(all)
}

/// Tests the servers all at once and returns the first one in their order that works, with its
/// delay.
pub async fn first_working(
    servers: &[&ProfileItem],
    config: &AppConfig,
) -> Result<Option<(usize, u32)>> {
    let tests = Tests::new(servers, &storage::load_servers()?);
    let results = RefCell::new(Vec::new());
    let news = Notify::new();
    let found = {
        let report = |index, result| {
            results.borrow_mut().push((index, result));
            news.notify_one();
        };
        let run = speed_test::real_delay_all(&tests.servers, config, false, report);
        let mut run = pin!(run);
        let mut patience = pin!(tokio::time::sleep(PREFERENCE));
        let mut has_answer = false;
        loop {
            let is_over = tokio::select! {
                result = &mut run => {
                    result?;
                    true
                }
                _ = news.notified() => false,
                _ = &mut patience, if has_answer => true,
            };
            let results = tests.results(&results.borrow());
            let found = decide(&results, is_over);
            if found.is_some() || is_over {
                break found;
            }
            if !has_answer && results.iter().any(|r| matches!(r, Some(Ok(_)))) {
                has_answer = true;
                patience.as_mut().reset(Instant::now() + PREFERENCE);
            }
        }
    };
    let results = results.into_inner();
    for (server, result) in servers.iter().zip(tests.results(&results)) {
        if let Some(Err(e)) = result {
            let message = format!("'{}' cannot take over: {}", server.label(), e);
            app_logger::warn("fallback", &message);
        }
    }
    tests.save(results)?;
    Ok(found)
}

/// The first server that works. One further up that may still answer is waited for, unless
/// the time for that is over.
fn decide(results: &[Option<TestResult>], is_over: bool) -> Option<(usize, u32)> {
    for (index, result) in results.iter().enumerate() {
        match result {
            Some(Ok(delay)) => return Some((index, *delay)),
            None if !is_over => return None,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn servers() -> Vec<ProfileItem> {
        let server = |id: &str| {
            let mut server = ProfileItem::new(ConfigType::VLESS, format!("{id}.example"), 443);
            (server.id, server.remarks) = (id.to_string(), id.to_uppercase());
            server
        };
        ["a", "b", "c", "d"].map(server).to_vec()
    }

    fn general(first: Option<&str>, others: &[&str]) -> GeneralConfig {
        GeneralConfig {
            active_server_id: first.map(String::from),
            fallback: true,
            fallback_servers: others.iter().map(|id| id.to_string()).collect(),
            ..Default::default()
        }
    }

    fn session(server: &str) -> SessionInfo {
        serde_json::from_value(serde_json::json!({
            "server": "", "server_id": server, "core": "xray", "binary": "", "config_path": "",
            "tun": false, "can_check": true, "started_at": 0, "tun_names": [],
        }))
        .unwrap()
    }

    fn places(general: &GeneralConfig) -> Vec<String> {
        let servers = servers();
        let order = order(general, &servers);
        order.iter().map(|(n, s)| format!("{n}{}", s.id)).collect()
    }

    #[test]
    fn the_order_leaves_out_what_cannot_be_used() {
        assert_eq!(places(&general(Some("a"), &["b", "c"])), ["1a", "2b", "3c"]);
        let general = general(Some("a"), &["gone", "a", "b", "b", "c"]);
        assert_eq!(places(&general), ["1a", "2b", "3c"]);
        // Before the first connection there is no 1st server
        let general = GeneralConfig {
            active_server_id: None,
            ..general
        };
        assert_eq!(places(&general), ["2a", "3b", "4c"]);
    }

    #[test]
    fn everybody_but_the_current_server_can_take_over() {
        let servers = servers();
        let ids = |general: &GeneralConfig, current| -> Vec<&str> {
            let next = next(general, &servers, &session(current)).into_iter();
            next.map(|(_, s)| s.id.as_str()).collect()
        };
        let mut general = general(Some("a"), &["b", "c"]);
        assert_eq!(ids(&general, "a"), ["b", "c"]);
        assert_eq!(ids(&general, "b"), ["a", "c"], "the 1st one first");
        assert_eq!(ids(&general, "d"), ["a", "b", "c"]);
        // Like a complete custom config, of which nobody knows whether it still works
        let mut unknown = session("a");
        unknown.can_check = false;
        assert!(next(&general, &servers, &unknown).is_empty());
        general.fallback = false;
        assert!(ids(&general, "a").is_empty());
    }

    #[test]
    fn a_new_first_server_changes_places_with_the_old_one() {
        let servers = servers();
        let mut general = general(Some("a"), &["b", "c"]);
        make_first(&mut general, &servers, "c");
        assert_eq!(places(&general), ["1c", "2b", "3a"]);
        make_first(&mut general, &servers, "a");
        assert_eq!(places(&general), ["1a", "2b", "3c"]);
        // One that was not chosen only takes the 1st place
        make_first(&mut general, &servers, "d");
        assert_eq!(places(&general), ["1d", "2b", "3c"]);
        make_first(&mut general, &servers, "d");
        assert_eq!(places(&general), ["1d", "2b", "3c"]);

        general.fallback = false;
        make_first(&mut general, &servers, "b");
        assert_eq!(general.fallback_servers, ["b", "c"], "kept for later");
        assert_eq!(places(&general), ["1b", "2c"]);
        // The 1st one stands in the list since then
        general.fallback = true;
        make_first(&mut general, &servers, "c");
        assert_eq!(places(&general), ["1c", "2b"]);
        // A server that was deleted does not come back into the list
        general.active_server_id = Some("gone".to_string());
        make_first(&mut general, &servers, "b");
        assert!(general.fallback_servers.is_empty());
        assert_eq!(places(&general), ["1b"]);
    }

    #[test]
    fn servers_are_put_at_a_place() {
        let servers = servers();
        let mut general = general(Some("a"), &["gone"]);
        let mut put = |place, ids: &[&str]| {
            let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
            super::put(&mut general, &servers, place, &ids).unwrap();
            general.fallback_servers.join("")
        };
        assert_eq!(put(3, &["b"]), "b", "no place stays empty");
        assert_eq!(put(3, &["c"]), "bc");
        assert_eq!(put(2, &["d"]), "dc", "replaced");
        assert_eq!(put(2, &["c"]), "cd", "moved");
        assert_eq!(put(3, &["c"]), "dc", "moved");
        assert_eq!(put(2, &["b", "d"]), "bdc", "several replace nobody");
        assert_eq!(put(3, &["c", "b", "c"]), "dcb");
        remove(&mut general, &servers, "c");
        assert_eq!(general.fallback_servers, ["d", "b"]);

        let lost = |general: &GeneralConfig, ids: &[&str]| {
            super::places(general, &servers, |s| ids.contains(&s.id.as_str()))
        };
        let expected = Some("your 1st and 3rd server".to_string());
        assert_eq!(lost(&general, &["b", "a", "c"]), expected);
        assert_eq!(lost(&general, &["c"]), None);
        general.fallback = false;
        assert_eq!(lost(&general, &["b"]), None);
    }

    #[test]
    fn there_is_room_for_a_few_servers_only() {
        let many: Vec<ProfileItem> = (0..=MAX)
            .map(|i| ProfileItem::new(ConfigType::VLESS, format!("{i}.example"), 443))
            .collect();
        let ids: Vec<String> = many.iter().map(|s| s.id.clone()).collect();
        let mut general = general(None, &[]);
        put(&mut general, &many, 2, &ids[..MAX]).unwrap();
        assert!(put(&mut general, &many, 2 + MAX, &ids[MAX..]).is_err());
        assert_eq!(general.fallback_servers, ids[..MAX]);
    }

    #[test]
    fn a_server_stands_in_for_the_first_one() {
        let servers = servers();
        let mut general = general(Some("a"), &["b"]);
        let replaced = |general: &GeneralConfig, new: usize| {
            super::replaced(general, &servers, &servers[new]).map(|r| r.name)
        };
        assert_eq!(replaced(&general, 1).as_deref(), Some("A"));
        assert_eq!(replaced(&general, 0), None, "it is back");
        general.fallback = false;
        assert_eq!(
            replaced(&general, 1).as_deref(),
            Some("A"),
            "off for a while"
        );
        general.active_server_id = Some("gone".to_string());
        assert_eq!(replaced(&general, 1), None);
    }

    #[test]
    fn a_reconnect_is_only_needed_for_what_the_connection_does_not_know() {
        let mut servers = servers();
        servers[2].address = "192.0.2.1".to_string();
        let session = |tun: bool, names: Option<&[&str]>| SessionInfo {
            tun,
            tun_names: names.map(|names| names.iter().map(|n| n.to_string()).collect()),
            ..session("a")
        };
        let general = general(Some("a"), &["b", "c"]);
        let needed = |session: SessionInfo| needs_reconnect(&session, &general, &servers, &[]);
        assert!(!needed(session(false, Some(&[]))));
        assert!(!needed(session(true, Some(&["a.example", "b.example"]))));
        assert!(needed(session(true, Some(&["a.example"]))));
        assert!(needed(session(false, None)), "made by an older version");

        let off = GeneralConfig {
            fallback: false,
            ..general.clone()
        };
        let older = session(false, None);
        assert!(!needs_reconnect(&older, &off, &servers, &[]));
    }

    #[test]
    fn the_hosts_are_those_this_computer_talks_to() {
        let mut servers = servers();
        // Reached through "d", so only that one is looked up here
        servers[1].via = Some("d".to_string());
        servers[2].address = "192.0.2.1".to_string();
        let general = general(Some("a"), &["b", "c"]);
        let hosts = hosts(&general, &servers, &[]);
        assert_eq!(hosts, ["a.example", "d.example", "192.0.2.1"]);
    }

    fn failed() -> TestResult {
        Err(Failure::NoAnswer("timeout".to_string()))
    }

    #[test]
    fn the_first_that_works_is_used() {
        let all = [Some(failed()), Some(Ok(300)), Some(Ok(20))];
        assert_eq!(decide(&all, false), Some((1, 300)), "not the fastest");
        let slow = [None, Some(Ok(20))];
        assert_eq!(decide(&slow, false), None);
        assert_eq!(decide(&slow, true), Some((1, 20)));
        assert_eq!(decide(&[Some(failed()), Some(failed())], true), None);
    }

    #[test]
    fn a_group_works_when_one_member_does() {
        let mut stored = servers();
        let mut group = ProfileItem::new(ConfigType::Group, "group".into(), 0);
        group.members = ["b", "c", "gone"].map(String::from).to_vec();
        let empty = ProfileItem {
            members: Vec::new(),
            ..group.clone()
        };
        stored.extend([group.clone(), empty.clone()]);
        let tests = Tests::new(&[&stored[0], &group, &empty], &stored);
        let tested: Vec<&str> = tests.servers.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(tested, ["a", "b", "c"]);

        let mut results = vec![(1, failed())];
        let all = tests.results(&results);
        assert!(all[0].is_none() && all[1].is_none());
        assert!(matches!(all[2], Some(Err(Failure::NotTested(_)))));
        results.extend([(2, Ok(50)), (0, failed())]);
        let all = tests.results(&results);
        assert!(matches!(all[0], Some(Err(Failure::NoAnswer(_)))));
        assert!(matches!(all[1], Some(Ok(50))));
    }

    #[test]
    fn members_are_tested_with_the_chain_of_their_group() {
        let mut stored = servers();
        stored[1].via = Some("d".to_string());
        let mut group = ProfileItem::new(ConfigType::Group, "group".into(), 0);
        group.members = ["a", "b", "gone"].map(String::from).to_vec();
        group.via = Some("c".to_string());
        let parts = parts(&group, &stored);
        let via: Vec<Option<&str>> = parts.iter().map(|p| p.via.as_deref()).collect();
        assert_eq!(via, [Some("c"), Some("d")]);
    }
}
