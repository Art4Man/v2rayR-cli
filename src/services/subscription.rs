use crate::core::manager;
use crate::models::app_config::{AppConfig, DroppedServer};
use crate::models::profile::{ProfileItem, SortMode};
use crate::models::subscription::{Limit, SubItem, Usage};
use crate::services::{app_logger, config_parser, fallback, monitor, storage};
use crate::utils::http;
use crate::utils::text::{ordinal, printable};
use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Pause before a failed automatic update is tried again.
const RETRY: Duration = Duration::from_secs(15 * 60);

/// How a subscription server is reached.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Route {
    /// Nobody chose: through the proxy while connected, then directly
    Automatic,
    /// Directly, then through the proxy if connected
    Direct,
    /// The user may not want the provider to see this computer, so never directly
    Proxy,
}

impl Route {
    /// SOCKS ports to try in order, `None` being a direct request. `running` is the port
    /// of the current connection.
    fn attempts(self, running: Option<u16>, configured: u16) -> Vec<Option<u16>> {
        match (self, running) {
            (Self::Proxy, port) => vec![port.or(Some(configured))],
            (_, None) => vec![None],
            (Self::Automatic, port) => vec![port, None],
            (Self::Direct, port) => vec![None, port],
        }
    }
}

/// Fetches and parses the servers of a subscription.
async fn fetch_subscription(
    sub: &SubItem,
    route: Route,
) -> Result<(Vec<ProfileItem>, Option<Usage>)> {
    let configured = storage::load_config()?.inbound.socks_port;
    let attempts = route.attempts(manager::socks_port(), configured);
    let (mut contents, mut usage) = (Vec::new(), None);
    let several = !sub.more_urls.is_empty();
    // One missing part fails the update, or its servers would be removed
    for (i, url) in sub.addresses().enumerate() {
        let answer = download(sub, url, &attempts).await;
        let (content, told) = match answer {
            Err(e) if several => return Err(e.context(format!("Address {}", i + 1))),
            answer => answer?,
        };
        contents.push(content);
        usage = usage.or(told);
    }
    let servers = parse_subscription_content(&contents, &sub.id, sub.filter.as_deref())?;
    Ok((servers, usage))
}

async fn download(
    sub: &SubItem,
    url: &str,
    attempts: &[Option<u16>],
) -> Result<(String, Option<Usage>)> {
    let mut reasons = Vec::new();
    for proxy_port in attempts {
        match request(sub, url, *proxy_port).await {
            Ok(answer) => return Ok(answer),
            Err(e) => {
                let way = match proxy_port {
                    Some(_) => "through the proxy",
                    None => "directly",
                };
                reasons.push(format!("{}: {}", way, e.root_cause()));
            }
        }
    }
    bail!("Failed to fetch the subscription {}", reasons.join("; "))
}

async fn request(
    sub: &SubItem,
    url: &str,
    proxy_port: Option<u16>,
) -> Result<(String, Option<Usage>)> {
    let request = http::client(proxy_port)?
        .timeout(Duration::from_secs(60))
        .build()?
        .get(url)
        .headers(sub.request_headers()?);
    let answer = async {
        let response = request.send().await?.error_for_status()?;
        let usage = response.headers().get("subscription-userinfo");
        let usage = usage.and_then(|v| Usage::parse(v.to_str().ok()?));
        Ok((response.text().await?, usage))
    };
    // The URL is a secret and errors end up in the log
    answer
        .await
        .map_err(|e: reqwest::Error| e.without_url().into())
}

/// Parse what the addresses of a subscription returned: share links (plain or base64) or a
/// JSON config each. A server that several of them offer is only taken once.
fn parse_subscription_content(
    contents: &[String],
    subscription_id: &str,
    filter: Option<&str>,
) -> Result<Vec<ProfileItem>> {
    let filter = filter
        .filter(|f| !f.is_empty())
        .map(regex::Regex::new)
        .transpose()
        .context("Invalid filter regex")?;
    let mut profiles: Vec<ProfileItem> = Vec::new();
    for (i, content) in contents.iter().enumerate() {
        let (mut more, _) = match config_parser::parse(content) {
            Err(e) if contents.len() > 1 => return Err(e.context(format!("Address {}", i + 1))),
            parsed => parsed?,
        };
        let known = &profiles;
        more.retain(|new| {
            let same = |p: &ProfileItem| p.remarks == new.remarks && p.same_endpoint(new);
            !known.iter().any(same)
        });
        profiles.extend(more);
    }
    let found = profiles.len();
    profiles.retain(|p| filter.as_ref().is_none_or(|re| re.is_match(&p.remarks)));
    if profiles.is_empty() {
        bail!("The filter matches none of the {} servers", found);
    }
    for profile in &mut profiles {
        profile.subscription_id = Some(subscription_id.to_string());
    }
    Ok(profiles)
}

/// What an update did.
#[derive(Debug, Default)]
pub struct Update {
    pub servers: usize,
    /// Names of the fallback servers that are no longer offered, with the places they had
    pub lost: Vec<(usize, String)>,
}

impl Update {
    /// The user has to choose other ones.
    pub fn warning(&self) -> Option<String> {
        let sentence = |(place, name): &(usize, String)| {
            let (place, name) = (ordinal(*place), printable(name));
            format!("Your {} server '{}' is no longer offered", place, name)
        };
        let sentences: Vec<String> = self.lost.iter().map(sentence).collect();
        (!sentences.is_empty()).then(|| sentences.join(". "))
    }
}

/// Replaces the servers of a subscription with freshly fetched ones. Existing servers are only
/// touched once new ones have been parsed.
pub async fn update_subscription(sub: &SubItem, route: Route) -> Result<Update> {
    let (fetched, usage) = fetch_subscription(sub, route).await?;
    let count = fetched.len();
    // Also fails when the subscription was deleted in the meantime
    storage::modify_subscription(&sub.id, |s| {
        s.last_updated = Some(chrono::Utc::now().timestamp());
        s.profile_count = count;
        s.usage = usage;
    })?;
    let general = storage::load_config()?.general;
    let (dropped, lost) = storage::modify_servers(|servers| {
        let is_active = |s: &&ProfileItem| Some(&s.id) == general.active_server_id.as_ref();
        let active = servers.iter().find(is_active).cloned();
        let others = fallback::others(&general, servers, "").into_iter();
        let others = others.filter(|(place, _)| *place > 1);
        let others: Vec<(usize, ProfileItem)> = others.map(|(n, s)| (n, s.clone())).collect();
        merge(servers, fetched, &sub.id);
        let is_gone = |server: &ProfileItem| !servers.iter().any(|s| s.id == server.id);
        let lost = others.into_iter().filter(|(_, server)| is_gone(server));
        let lost = lost.map(|(place, server)| (place, server.label()));
        Ok((active.filter(|s| is_gone(s)), lost.collect()))
    })?;
    if let Some(server) = dropped {
        storage::modify_config(|c| {
            c.general.dropped_server = Some(DroppedServer {
                name: server.label(),
                id: server.id,
                subscription_id: sub.id.clone(),
            });
            Ok(())
        })?;
    }
    Ok(Update {
        servers: count,
        lost,
    })
}

/// The server to use in place of `id`, which no longer exists: the 2nd one if the user chose
/// fallback servers. After an update removed it also the fastest known one of the same
/// subscription. Comes with a message, the user has to know about the change.
pub fn replacement<'a>(
    id: &str,
    config: &AppConfig,
    servers: &'a [ProfileItem],
) -> Option<(&'a ProfileItem, String)> {
    let dropped = config.general.dropped_server.as_ref();
    let dropped = dropped.filter(|dropped| dropped.id == id);
    if let Some((_, server)) = fallback::others(&config.general, servers, id).first() {
        let what = match dropped {
            Some(dropped) => format!(
                "'{}' is no longer in its subscription",
                printable(&dropped.name)
            ),
            None => "Your 1st server no longer exists".to_string(),
        };
        let name = printable(&server.label());
        let message = format!("{}. Using your 2nd server '{}' instead", what, name);
        return Some((server, message));
    }
    let dropped = dropped?;
    let server = servers
        .iter()
        .filter(|s| s.subscription_id.as_ref() == Some(&dropped.subscription_id))
        .min_by(|a, b| SortMode::Latency.compare(a, b))?;
    let message = format!(
        "'{}' is no longer in its subscription. Using '{}' instead",
        printable(&dropped.name),
        printable(&server.label())
    );
    Some((server, message))
}

/// Subscriptions whose update interval has passed, except those tried a moment ago.
/// The returned ones are noted in `attempts`.
pub fn take_due(subs: &[SubItem], attempts: &mut HashMap<String, Instant>) -> Vec<SubItem> {
    let now = chrono::Utc::now().timestamp();
    let due: Vec<SubItem> = subs
        .iter()
        .filter(|s| s.is_due(now))
        .filter(|s| attempts.get(&s.id).is_none_or(|t| t.elapsed() > RETRY))
        .cloned()
        .collect();
    attempts.extend(due.iter().map(|s| (s.id.clone(), Instant::now())));
    due
}

/// Keeps subscriptions up to date while connected. Runs in the monitor; the TUI leaves the
/// updates to it. Only the stored servers change, the core keeps running with its own config.
pub async fn run_automatically() {
    let mut attempts = HashMap::new();
    loop {
        // The connection should be up before the first request
        tokio::time::sleep(Duration::from_secs(60)).await;
        if let Err(e) = warn_about_limits() {
            app_logger::warn("sub_usage", &format!("{:#}", e));
        }
        let subs = match storage::load_subscriptions() {
            Ok(subs) => take_due(&subs, &mut attempts),
            Err(e) => {
                app_logger::warn("sub_update", &format!("{:#}", e));
                continue;
            }
        };
        for sub in subs {
            match update_subscription(&sub, Route::Automatic).await {
                Ok(update) => {
                    let message = format!("'{}': {} servers", sub.remarks, update.servers);
                    app_logger::info("sub_update", &message);
                    if let Some(warning) = update.warning() {
                        monitor::notify("Choose another fallback server", &warning);
                    }
                }
                Err(e) => app_logger::warn("sub_update", &format!("'{}': {:#}", sub.remarks, e)),
            }
        }
    }
}

/// Tells the user once when a quota or a subscription is about to end.
fn warn_about_limits() -> Result<()> {
    for sub in storage::load_subscriptions()? {
        let Some(usage) = sub.usage.as_ref().filter(|_| sub.enabled) else {
            continue;
        };
        let near = usage.near_limits(chrono::Utc::now().timestamp());
        if near == sub.warned {
            continue;
        }
        let is_new = |limit: &Limit| near.contains(limit) && !sub.warned.contains(limit);
        let title = match (is_new(&Limit::Quota), is_new(&Limit::Expiry)) {
            (true, _) => Some("Subscription nearly used up"),
            (false, true) => Some("Subscription ends soon"),
            (false, false) => None,
        };
        storage::modify_subscription(&sub.id, |s| s.warned = near)?;
        if let Some(title) = title {
            monitor::notify(title, &format!("{}: {}", sub.remarks, usage));
        }
    }
    Ok(())
}

/// Servers that are still offered keep their id, position, and local settings. New ones go
/// behind the server they follow in the fetched list.
fn merge(servers: &mut Vec<ProfileItem>, mut fetched: Vec<ProfileItem>, sub_id: &str) {
    let is_ours = |s: &ProfileItem| s.subscription_id.as_deref() == Some(sub_id);
    let all = std::mem::take(servers);
    let mut old: Vec<ProfileItem> = all.iter().filter(|s| is_ours(s)).cloned().collect();

    let mut by_address: HashMap<(String, u16), Vec<usize>> = HashMap::new();
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, s) in old.iter().enumerate() {
        by_address
            .entry((s.address.clone(), s.port))
            .or_default()
            .push(i);
        by_name.entry(s.remarks.clone()).or_default().push(i);
    }

    let mut taken = vec![false; old.len()];
    let mut matches = vec![None; fetched.len()];
    for (new, slot) in fetched.iter().zip(&mut matches) {
        let candidates = by_address.get(&(new.address.clone(), new.port));
        *slot = candidates
            .into_iter()
            .flatten()
            .find(|i| !taken[**i] && old[**i].same_endpoint(new))
            .copied();
        if let Some(i) = *slot {
            taken[i] = true;
        }
    }
    // Providers rotate addresses and credentials but keep the names
    for (new, slot) in fetched.iter().zip(&mut matches) {
        if slot.is_none() && !new.remarks.is_empty() {
            let candidates = by_name.get(&new.remarks);
            *slot = candidates
                .into_iter()
                .flatten()
                .find(|i| !taken[**i])
                .copied();
            if let Some(i) = *slot {
                taken[i] = true;
            }
        }
    }

    for (new, index) in fetched.iter_mut().zip(&matches) {
        let Some(previous) = index.map(|i: usize| &mut old[i]) else {
            continue;
        };
        if previous.same_endpoint(new) {
            new.latency = previous.latency;
            new.test_failed = previous.test_failed;
            new.tested_at = previous.tested_at;
            new.speed = previous.speed;
            new.raw_xray = previous.raw_xray.take();
            new.raw_singbox = previous.raw_singbox.take();
        }
        new.id = std::mem::take(&mut previous.id);
        new.core_override = previous.core_override;
        new.via = previous.via.take();
        new.exit = previous.exit.take();
        new.mux_enabled |= previous.mux_enabled;
        new.mux_concurrency = new.mux_concurrency.or(previous.mux_concurrency);
        new.created_at = previous.created_at;
    }

    // The first place holds the new servers that follow no known one
    let mut places: Vec<Vec<ProfileItem>> = vec![Vec::new(); old.len() + 1];
    let mut place = 0;
    for (new, index) in fetched.into_iter().zip(matches) {
        place = index.map_or(place, |i| i + 1);
        places[place].push(new);
    }
    let mut places = places.into_iter();
    let mut leading = places.next();
    for server in all {
        if is_ours(&server) {
            servers.extend(leading.take().into_iter().flatten());
            servers.extend(places.next().into_iter().flatten());
        } else {
            servers.push(server);
        }
    }
    servers.extend(leading.into_iter().flatten());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::profile::{ConfigType, CoreType};

    fn server(address: &str, name: &str, sub: Option<&str>) -> ProfileItem {
        let mut s = ProfileItem::new(ConfigType::VLESS, address.into(), 443);
        s.remarks = name.into();
        s.subscription_id = sub.map(str::to_string);
        s
    }

    #[test]
    fn update_keeps_ids_and_local_settings() {
        let mine = server("mine", "mine", None);
        let mut same = server("a", "old name", Some("s"));
        same.latency = Some(50);
        same.core_override = Some(CoreType::Singbox);
        let mut moved = server("b", "DE 1", Some("s"));
        moved.latency = Some(70);
        let last = server("last", "last", None);
        let mut servers = vec![
            mine.clone(),
            same.clone(),
            moved.clone(),
            server("gone", "gone", Some("s")),
            last.clone(),
        ];

        let fetched = vec![
            server("c", "DE 1", Some("s")),
            server("a", "new name", Some("s")),
            server("new", "new", Some("s")),
        ];
        merge(&mut servers, fetched.clone(), "s");
        // Another program may have fetched the same list at the same time
        let ids = |servers: &[ProfileItem]| -> Vec<String> {
            servers.iter().map(|s| s.id.clone()).collect()
        };
        let before = ids(&servers);
        let fetched = fetched.into_iter().map(|s| ProfileItem {
            id: format!("again-{}", s.id),
            ..s
        });
        merge(&mut servers, fetched.collect(), "s");
        assert_eq!(ids(&servers), before);

        let names: Vec<&str> = servers.iter().map(|s| s.remarks.as_str()).collect();
        assert_eq!(names, ["mine", "new name", "new", "DE 1", "last"]);
        assert_eq!(servers[1].id, same.id);
        assert_eq!(servers[1].latency, Some(50));
        assert_eq!(servers[1].core_override, Some(CoreType::Singbox));
        assert_eq!(servers[3].id, moved.id);
        assert_eq!(servers[3].latency, None);
    }

    #[test]
    fn update_keeps_a_stored_order() {
        let ours = |name: &str| server(name, name, Some("s"));
        let mut servers = vec![ours("c"), server("x", "x", None), ours("a"), ours("b")];
        let fetched = ["first", "a", "after a", "b", "c"].map(ours).to_vec();
        merge(&mut servers, fetched, "s");
        let names: Vec<&str> = servers.iter().map(|s| s.remarks.as_str()).collect();
        assert_eq!(names, ["first", "c", "x", "a", "after a", "b"]);

        let mut empty = vec![server("x", "x", None)];
        merge(&mut empty, vec![ours("1"), ours("2")], "s");
        let names: Vec<&str> = empty.iter().map(|s| s.remarks.as_str()).collect();
        assert_eq!(names, ["x", "1", "2"]);
    }

    #[test]
    fn a_dropped_server_is_replaced_by_the_fastest_of_its_subscription() {
        let known = |name: &str, sub, latency| {
            let mut s = server(name, name, sub);
            s.latency = latency;
            s
        };
        let servers = [
            known("mine", None, Some(1)),
            known("untested", Some("s"), None),
            known("slow", Some("s"), Some(90)),
            known("fast", Some("s"), Some(30)),
        ];
        let mut config = AppConfig::default();
        assert!(replacement("old", &config, &servers).is_none());
        config.general.dropped_server = Some(DroppedServer {
            id: "old".into(),
            name: "DE\x1b 1".into(),
            subscription_id: "s".into(),
        });
        let (server, message) = replacement("old", &config, &servers).unwrap();
        assert_eq!(server.remarks, "fast");
        assert!(
            message.contains("'DE 1'") && message.contains("'fast'"),
            "{message}"
        );
        assert!(replacement("other", &config, &servers).is_none());
        assert!(replacement("old", &config, &servers[..1]).is_none());

        // The user has chosen what comes next
        config.general.active_server_id = Some("old".into());
        config.general.fallback_servers = vec!["gone".into(), servers[2].id.clone()];
        let (server, _) = replacement("old", &config, &servers).unwrap();
        assert_eq!(server.remarks, "fast", "still turned off");
        config.general.fallback = true;
        let (server, message) = replacement("old", &config, &servers).unwrap();
        assert_eq!(server.remarks, "slow");
        assert!(
            message.contains("Using your 2nd server 'slow'"),
            "{message}"
        );
        // Also when the user has deleted the 1st one
        config.general.dropped_server = None;
        assert_eq!(
            replacement("old", &config, &servers).unwrap().0.id,
            server.id
        );
    }

    #[test]
    fn due_subscriptions_are_not_retried_at_once() {
        let mut due = SubItem::new("http://h".into(), "due".into());
        due.auto_update_interval = Some(60);
        let mut fresh = due.clone();
        fresh.id = "fresh".into();
        fresh.last_updated = Some(chrono::Utc::now().timestamp());
        let subs = [due.clone(), fresh];

        let mut attempts = HashMap::new();
        let first = take_due(&subs, &mut attempts);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].id, due.id);
        assert!(take_due(&subs, &mut attempts).is_empty());
    }

    #[test]
    fn a_chosen_proxy_is_never_bypassed() {
        assert_eq!(Route::Automatic.attempts(Some(1), 2), [Some(1), None]);
        assert_eq!(Route::Direct.attempts(Some(1), 2), [None, Some(1)]);
        assert_eq!(Route::Proxy.attempts(Some(1), 2), [Some(1)]);
        assert_eq!(Route::Proxy.attempts(None, 2), [Some(2)]);
        assert_eq!(Route::Automatic.attempts(None, 2), [None]);
        assert_eq!(Route::Direct.attempts(None, 2), [None]);
    }

    #[tokio::test]
    async fn the_second_route_is_tried_and_errors_hide_the_url() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for status in ["200 OK", "403 Forbidden"] {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]);
                let head = "Content-Length: 4\r\nConnection: close";
                write!(stream, "HTTP/1.1 {status}\r\n{head}\r\n\r\nbody").unwrap();
            }
        });
        let unused = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed = unused.local_addr().unwrap().port();
        drop(unused);

        let sub = SubItem::new(format!("http://{address}/secret"), "s".into());
        let routes = [Some(closed), None];
        assert_eq!(download(&sub, &sub.url, &routes).await.unwrap().0, "body");
        let error = format!("{:#}", download(&sub, &sub.url, &routes).await.unwrap_err());
        assert!(error.contains("through the proxy: "), "{error}");
        assert!(error.contains("directly: "), "{error}");
        assert!(error.contains("403"), "{error}");
        assert!(!error.contains("secret"), "{error}");
    }

    #[test]
    fn rejects_pages_without_servers() {
        let parse = |contents: &[&str], filter| {
            let contents: Vec<String> = contents.iter().map(|c| c.to_string()).collect();
            parse_subscription_content(&contents, "s", filter)
        };
        assert!(parse(&["<html>blocked</html>"], None).is_err());
        assert!(parse(&["trojan://p@h:1#US"], Some("DE")).is_err());
        let ok = parse(&["trojan://p@h:1#DE"], Some("DE")).unwrap();
        assert_eq!(ok[0].subscription_id.as_deref(), Some("s"));

        let both = ["trojan://p@h:1#DE", "trojan://p@h:1#DE\ntrojan://p@i:1#DE"];
        assert_eq!(parse(&both, None).unwrap().len(), 2);
        let error = parse(&[both[0], "<html>"], None).unwrap_err();
        assert!(format!("{error:#}").starts_with("Address 2"), "{error:#}");
    }
}
