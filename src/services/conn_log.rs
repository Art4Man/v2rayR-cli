//! The logs of the cores as one line per connection: when, where to, which way.

use crate::models::app_config::CHECK_INBOUND;
use crate::models::routing::SERVER;
use crate::services::{app_logger, storage};
use crate::utils::paths;
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Only the end of a log is read, however large it has grown.
const TAIL_BYTES: u64 = 256 * 1024;
/// The cores never shorten their logs themselves.
const MAX_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Way {
    Server,
    Direct,
    Blocked,
    /// Name of a server in the route, or an outbound of a custom core config
    Other(String),
    /// sing-box says nothing when it blocks, so this is also a connection it is still opening
    Unknown,
}

impl std::fmt::Display for Way {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Server => "through the server",
            Self::Direct => "direct",
            Self::Blocked => "blocked",
            Self::Other(tag) => tag,
            Self::Unknown => "blocked or waiting",
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Visit {
    /// HH:MM:SS
    pub time: String,
    pub site: String,
    pub way: Way,
    pub problem: Option<String>,
    /// What the core wrote, for people who help
    pub original: String,
    /// v2rayr tested the server
    is_check: bool,
}

impl Visit {
    pub fn is_problem(&self) -> bool {
        self.problem.is_some()
    }

    pub fn result(&self) -> String {
        match &self.problem {
            Some(problem) => format!("failed: {}", problem),
            None => self.way.to_string(),
        }
    }
}

fn way(tag: &str) -> Way {
    match tag {
        "direct" => Way::Direct,
        "block" => Way::Blocked,
        tag if tag == "proxy" || tag.starts_with("proxy-") => Way::Server,
        tag => Way::Other(tag.to_string()),
    }
}

/// Text between the first `from` and the next `to`.
fn between<'a>(text: &'a str, from: &str, to: &str) -> Option<&'a str> {
    let rest = &text[text.find(from)? + from.len()..];
    Some(&rest[..rest.find(to)?])
}

fn without_network(site: &str) -> String {
    ["tcp:", "udp:", "//"]
        .iter()
        .find_map(|prefix| site.strip_prefix(prefix))
        .unwrap_or(site)
        .to_string()
}

fn short_reason(reason: &str) -> String {
    let lower = reason.to_lowercase();
    let known = [
        ("timed out", &["timeout", "timed out", "deadline"][..]),
        ("refused", &["refused"]),
        (
            "closed by the other side",
            &["reset by peer", "forcibly closed"],
        ),
        (
            "name not found",
            &["no such host", "nxdomain", "name error"],
        ),
        (
            "no internet",
            &[
                "network is unreachable",
                "no route to host",
                "network is down",
            ],
        ),
        ("certificate problem", &["certificate", "x509"]),
    ];
    for (name, words) in known {
        if words.iter().any(|word| lower.contains(word)) {
            return name.to_string();
        }
    }
    let last = reason
        .rsplit(" > ")
        .find(|part| !part.contains("all retry attempts failed"));
    last.unwrap_or(reason).trim_matches(['[', ']']).to_string()
}

/// `2026/12/23 14:23:45.41 from tcp:127.0.0.1:1 accepted tcp:example.com:443 [socks >> proxy]`
fn xray_visit(line: &str) -> Option<Visit> {
    let (start, rest) = line.split_once(" accepted ")?;
    let (site, route) = rest.split_once(" [").unwrap_or((rest, ""));
    let tag = route.split(']').next()?.split(' ').next_back()?;
    Some(Visit {
        time: start.split(' ').nth(1)?.get(..8)?.to_string(),
        site: without_network(site.trim()),
        way: way(tag),
        problem: None,
        original: line.to_string(),
        is_check: route.starts_with(CHECK_INBOUND),
    })
}

/// Failures are in the other log of Xray, which names the site in an earlier line.
fn add_xray_problems<'a>(visits: &mut [Visit], lines: impl Iterator<Item = &'a str>) {
    let mut sites: HashMap<&str, &str> = HashMap::new();
    for line in lines {
        let Some(id) = between(line, "] [", "] ") else {
            continue;
        };
        if let Some((_, site)) = line.split_once("default route for ") {
            sites.insert(id, site);
        } else if let Some(site) = between(line, "] for [", "]") {
            sites.insert(id, site);
        }
        let Some((_, reason)) = line.split_once("failed to process outbound traffic > ") else {
            continue;
        };
        // The normal end of a connection is reported like this too
        if reason.contains("connection ends") {
            continue;
        }
        let (Some(site), Some(time)) = (sites.get(id), line.get(11..19)) else {
            continue;
        };
        let site = without_network(site);
        let failed =
            |v: &&mut Visit| v.site == site && v.problem.is_none() && v.time.as_str() <= time;
        if let Some(visit) = visits.iter_mut().rev().find(failed) {
            visit.problem = Some(short_reason(reason));
            visit.original = line.to_string();
        }
    }
}

/// `+0330 2026-12-23 14:23:53 INFO [30259 0ms] inbound/socks[socks-in]: inbound connection to …`
fn add_singbox_line<'a>(
    visits: &mut Vec<Visit>,
    open: &mut HashMap<&'a str, usize>,
    line: &'a str,
) {
    let mut words = line.splitn(5, ' ');
    let (Some(time), Some(level), Some(rest)) = (words.nth(2), words.next(), words.next()) else {
        return;
    };
    let Some(id) = rest.strip_prefix('[').and_then(|r| r.split(' ').next()) else {
        return;
    };
    let site = ["inbound connection to ", "inbound packet connection to "]
        .iter()
        .find_map(|text| rest.split_once(text));
    if let Some((_, site)) = site {
        open.insert(id, visits.len());
        visits.push(Visit {
            time: time.to_string(),
            site: site.to_string(),
            way: Way::Unknown,
            problem: None,
            original: line.to_string(),
            is_check: rest.contains(&format!("[{CHECK_INBOUND}]")),
        });
        return;
    }
    let Some(visit) = open.get(id).map(|i| &mut visits[*i]) else {
        return;
    };
    let is_failure = ["open connection to", "open packet connection to", "lookup"];
    if rest.contains("]: outbound ") {
        if let Some(tag) = between(rest, "outbound/", "]").and_then(|t| t.split_once('[')) {
            // With a chain the first line is about the server the program asked for
            if visit.way == Way::Unknown {
                visit.way = way(tag.1);
            }
        }
    } else if level == "ERROR" && is_failure.iter().any(|text| rest.contains(text)) {
        let reason = rest.split_once("]: ").map_or(rest, |(_, reason)| reason);
        visit.problem = Some(short_reason(reason));
        visit.original = line.to_string();
    }
}

/// `access` is the list of connections, `core` everything else Xray had to say.
pub fn parse(access: &str, core: &str) -> Vec<Visit> {
    let mut visits = Vec::new();
    let mut open = HashMap::new();
    for line in access.lines() {
        match xray_visit(line) {
            Some(visit) => visits.push(visit),
            None => add_singbox_line(&mut visits, &mut open, line),
        }
    }
    add_xray_problems(&mut visits, core.lines());
    // Nobody opened these, and they take no notice of the route
    visits.retain(|visit| !visit.is_check);
    visits
}

fn read_tail(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    // The first line is probably cut
    Ok(match text.split_once('\n') {
        Some((_, rest)) if start > 0 => rest.to_string(),
        _ => text.into_owned(),
    })
}

/// Rules can name a server, which has a tag with its id.
fn name_servers(visits: &mut [Visit]) {
    let mut tags = visits.iter_mut().filter_map(|v| match &mut v.way {
        Way::Other(tag) if tag.starts_with(SERVER) => Some(tag),
        _ => None,
    });
    let Some(first) = tags.next() else {
        return;
    };
    let servers = storage::load_servers().unwrap_or_default();
    for tag in std::iter::once(first).chain(tags) {
        let server = servers
            .iter()
            .find(|s| tag[SERVER.len()..].starts_with(&s.id));
        if let Some(server) = server {
            *tag = server.label();
        }
    }
}

/// The latest connections, oldest first.
pub fn latest(max: usize) -> Vec<Visit> {
    let read = |path| read_tail(path).unwrap_or_default();
    let mut visits = parse(
        &read(&paths::access_log_file()),
        &read(&paths::xray_log_file()),
    );
    visits.drain(..visits.len().saturating_sub(max));
    name_servers(&mut visits);
    visits
}

/// An event of v2rayr itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub time: String,
    pub is_problem: bool,
    pub text: String,
}

pub fn latest_events(max: usize) -> Vec<Event> {
    let text = read_tail(&paths::app_log_file()).unwrap_or_default();
    let mut events = VecDeque::new();
    for line in text.lines() {
        let Ok(entry) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let field = |key: &str| entry[key].as_str().unwrap_or_default();
        events.push_back(Event {
            time: field("ts").get(..19).unwrap_or_default().replace('T', " "),
            is_problem: matches!(field("level"), "error" | "warn"),
            text: field("msg").to_string(),
        });
        if events.len() > max {
            events.pop_front();
        }
    }
    events.into()
}

/// Empties logs that grew large. Both cores append, so they can go on writing.
pub fn trim() {
    for path in [paths::access_log_file(), paths::xray_log_file()] {
        let too_large = std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES);
        if !too_large {
            continue;
        }
        if let Err(e) = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&path)
        {
            app_logger::warn(
                "logs",
                &format!("{} was not emptied: {}", path.display(), e),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short(visits: &[Visit]) -> Vec<String> {
        let line = |v: &Visit| format!("{} {} {}", v.time, v.site, v.result());
        visits.iter().map(line).collect()
    }

    #[test]
    fn reads_xray_logs() {
        let access = "\
2026/12/23 14:23:45.410485 from tcp:127.0.0.1:64200 accepted tcp:127.0.0.1:21900 [socks -> direct]
2026/12/23 14:23:45.425998 from tcp:127.0.0.1:64202 accepted tcp:nope.example.com:443 [socks >> proxy]
2026/12/23 14:23:46.448430 from tcp:127.0.0.1:64210 accepted tcp:doubleclick.net:80 [socks -> block]
2026/12/23 14:23:46.458812 from 127.0.0.1:64211 accepted //viahttp.example.com:443 [http >> proxy-2]
2026/12/23 14:23:47.1 from udp:127.0.0.1:64211 accepted udp:[2001:db8::1]:443 [socks >> mine]
2026/12/23 14:23:48.2 from tcp:127.0.0.1:64212 accepted tcp:doubleclick.net:80 [v2rayr-check -> proxy]
";
        let core = "\
2026/12/23 14:23:45.426 [Info] [1262399298] app/dispatcher: default route for tcp:nope.example.com:443
2026/12/23 14:23:45.500 [Info] [7] app/dispatcher: taking detour [direct] for [tcp:127.0.0.1:21900]
2026/12/23 14:23:46.100 [Info] [1262399298] app/proxyman/outbound: app/proxyman/outbound: failed to process outbound traffic > proxy/trojan: failed to find an available destination > common/retry: [transport/internet/raw: failed to dial to dest > dial tcp 127.0.0.1:9: connect: connection refused] > common/retry: all retry attempts failed
2026/12/23 14:23:46.200 [Info] [7] app/proxyman/outbound: app/proxyman/outbound: failed to process outbound traffic > proxy/freedom: connection ends > EOF
2026/12/23 14:23:48.300 [Info] [8] app/dispatcher: taking detour [proxy] for [tcp:doubleclick.net:80]
2026/12/23 14:23:49.300 [Info] [8] app/proxyman/outbound: app/proxyman/outbound: failed to process outbound traffic > proxy/trojan: failed to find an available destination > dial tcp 127.0.0.1:9: connect: connection refused
";
        // The last one is a test by v2rayr, which failed
        assert_eq!(
            short(&parse(access, core)),
            [
                "14:23:45 127.0.0.1:21900 direct",
                "14:23:45 nope.example.com:443 failed: refused",
                "14:23:46 doubleclick.net:80 blocked",
                "14:23:46 viahttp.example.com:443 through the server",
                "14:23:47 [2001:db8::1]:443 mine",
            ]
        );
    }

    #[test]
    fn reads_singbox_logs() {
        let access = "\
+0330 2026-12-23 14:23:53 INFO [649503432 0ms] inbound/socks[socks-in]: inbound connection from 127.0.0.1:64299
+0330 2026-12-23 14:23:53 INFO [649503432 0ms] inbound/socks[socks-in]: inbound connection to 127.0.0.1:21900
+0330 2026-12-23 14:23:53 INFO [649503432 0ms] outbound/direct[direct]: outbound connection to 127.0.0.1:21900
+0330 2026-12-23 14:23:53 INFO [3025964722 0ms] inbound/socks[socks-in]: inbound connection to nope.example.com:443
+0330 2026-12-23 14:23:53 INFO [3025964722 0ms] outbound/trojan[proxy]: outbound connection to nope.example.com:443
+0330 2026-12-23 14:23:53 ERROR [3025964722 0ms] connection: open connection to nope.example.com:443 using outbound/trojan[proxy]: dial tcp 127.0.0.1:9: i/o timeout
+0330 2026-12-23 14:23:54 INFO [2717500458 0ms] inbound/socks[socks-in]: inbound connection to doubleclick.net:80
+0330 2026-12-23 14:23:54 INFO [2717500459 0ms] inbound/socks[v2rayr-check]: inbound connection to doubleclick.net:80
+0330 2026-12-23 14:23:54 INFO [2717500459 0ms] outbound/trojan[proxy]: outbound connection to doubleclick.net:80
+0330 2026-12-23 14:23:54 INFO sing-box started (0.1s)
";
        assert_eq!(
            short(&parse(access, "")),
            [
                "14:23:53 127.0.0.1:21900 direct",
                "14:23:53 nope.example.com:443 failed: timed out",
                "14:23:54 doubleclick.net:80 blocked or waiting",
            ]
        );
    }

    #[test]
    fn reads_only_the_end_of_a_long_log() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log");
        let line = "x".repeat(99);
        let text: String = (0..5000).map(|i| format!("{line}{i:04}\n")).collect();
        std::fs::write(&path, text).unwrap();
        let tail = read_tail(&path).unwrap();
        assert!(tail.len() < TAIL_BYTES as usize);
        assert!(tail.starts_with(&line) && tail.ends_with("4999\n"));
    }
}
