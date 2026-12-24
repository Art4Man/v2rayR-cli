use crate::core::plan;
use crate::core::session::SessionInfo;
use crate::models::profile::CoreType;
use crate::models::routing::SERVER;
use crate::services::{app_logger, storage};
use crate::utils::{http, paths};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::Mutex;

/// A lost monitor costs at most the traffic of this time.
const SAVE_INTERVAL: Duration = Duration::from_secs(30);

/// Traffic of one server in bytes.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Local date the two values of today belong to
    day: String,
    today: (u64, u64),
    /// Upload and download since the first use
    pub total: (u64, u64),
}

impl Usage {
    /// Upload and download of the current day.
    pub fn today(&self) -> (u64, u64) {
        match self.day == today() {
            true => self.today,
            false => (0, 0),
        }
    }

    fn add(&mut self, day: &str, up: u64, down: u64) {
        if self.day != day {
            self.day = day.to_string();
            self.today = (0, 0);
        }
        self.today = (self.today.0 + up, self.today.1 + down);
        self.total = (self.total.0 + up, self.total.1 + down);
    }
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Ids of servers by their outbound tag.
type Tags = HashMap<String, String>;

/// Traffic of all servers, and how far the counters of the running core were read.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Book {
    servers: HashMap<String, Usage>,
    /// Start time and server, because the monitor may switch the server
    #[serde(default)]
    connection: (i64, String),
    /// Ids of the servers behind the outbounds `proxy-0`, `proxy-1`...
    #[serde(default)]
    nodes: Vec<String>,
    /// Servers that the route names
    #[serde(default)]
    others: Tags,
    #[serde(default)]
    seen: HashMap<String, (u64, u64)>,
}

impl Book {
    fn load() -> Self {
        let json = std::fs::read(paths::traffic_file()).unwrap_or_default();
        serde_json::from_slice(&json).unwrap_or_default()
    }

    fn begin(&mut self, connection: (i64, String), nodes: Vec<String>, others: Tags) {
        self.connection = connection;
        self.others = others;
        self.nodes = nodes;
        self.seen.clear();
    }

    /// Adds what the counters gained since the last time. Returns whether that is anything.
    fn count(&mut self, day: &str, counters: Vec<(String, (u64, u64))>) -> bool {
        let mut changed = false;
        for (tag, new) in counters {
            let old = self.seen.insert(tag.clone(), new).unwrap_or_default();
            // A core that was started again counts from zero
            let gained = |new: u64, old: u64| if new < old { new } else { new - old };
            let (up, down) = (gained(new.0, old.0), gained(new.1, old.1));
            let node = tag.strip_prefix("proxy-").and_then(|n| n.parse().ok());
            let id = match self.others.get(&tag) {
                Some(id) => Some(id),
                None => self.nodes.get(node.unwrap_or(0)),
            };
            if let Some(id) = id.filter(|_| up + down > 0) {
                let usage = self.servers.entry(id.clone()).or_default();
                usage.add(day, up, down);
                changed = true;
            }
        }
        changed
    }
}

/// Traffic by server id, as the monitor saved it.
pub fn by_server() -> HashMap<String, Usage> {
    Book::load().servers
}

/// Keeps the traffic of the connection for the monitor.
pub async fn save_automatically() {
    loop {
        save().await;
        tokio::time::sleep(SAVE_INTERVAL).await;
    }
}

pub async fn save() {
    static BUSY: Mutex<()> = Mutex::const_new(());
    let _guard = BUSY.lock().await;
    if let Err(e) = try_save().await {
        app_logger::warn("traffic", &format!("{:#}", e));
    }
}

async fn try_save() -> Result<()> {
    let Some(session) = SessionInfo::load() else {
        return Ok(());
    };
    let Some(port) = session.stats_port else {
        return Ok(());
    };
    let mut book = Book::load();
    let connection = (session.started_at, session.server_id.clone());
    let is_new = book.connection != connection;
    if is_new {
        let (nodes, others) =
            node_ids(&session).unwrap_or_else(|_| (vec![session.server_id.clone()], Tags::new()));
        book.begin(connection, nodes, others);
    }
    let client = http::client(None)?
        .no_proxy()
        .timeout(Duration::from_secs(1))
        .build()?;
    // The core may be starting or restarting
    let Ok(counters) = counters(&client, session.core, port, book.nodes.len() > 1).await else {
        return Ok(());
    };
    if book.count(&today(), counters) || is_new {
        paths::write_atomic(&paths::traffic_file(), &serde_json::to_vec_pretty(&book)?)
            .context("Failed to save the traffic")?;
    }
    Ok(())
}

/// Ids of the servers in use: of the connected one or the members of its group, and by tag
/// those that the route names.
fn node_ids(session: &SessionInfo) -> Result<(Vec<String>, Tags)> {
    let server = storage::find_server(&session.server_id)?;
    let plan = plan::build(&server, &session.config)?;
    let nodes = plan.nodes.iter().map(|n| n.profile.id.clone()).collect();
    let others = plan.targets.iter().flat_map(plan::Target::tagged);
    let others = others.map(|(tag, node)| (tag, node.profile.id.clone()));
    Ok((nodes, others.collect()))
}

async fn counters(
    client: &reqwest::Client,
    core: CoreType,
    port: u16,
    is_group: bool,
) -> Result<Vec<(String, (u64, u64))>> {
    let json = read(client, core, port).await?;
    if core != CoreType::Singbox {
        return Ok(parse_outbounds(&json));
    }
    let mut tag = "proxy".to_string();
    if is_group {
        // sing-box only has one counter, so it goes to the server in use, also for what the
        // route sends to others
        let url = format!("http://127.0.0.1:{}/proxies/proxy", port);
        let proxy: serde_json::Value = client.get(url).send().await?.json().await?;
        tag = proxy["now"].as_str().unwrap_or("proxy-0").to_string();
    }
    Ok(vec![(tag, parse_traffic(core, &json))])
}

/// Upload and download totals of the running core in bytes.
pub async fn totals(client: &reqwest::Client, core: CoreType, port: u16) -> Result<(u64, u64)> {
    Ok(parse_traffic(core, &read(client, core, port).await?))
}

async fn read(client: &reqwest::Client, core: CoreType, port: u16) -> Result<serde_json::Value> {
    let path = match core {
        CoreType::Singbox => "connections",
        _ => "debug/vars",
    };
    let url = format!("http://127.0.0.1:{}/{}", port, path);
    Ok(client.get(url).send().await?.json().await?)
}

fn number(json: &serde_json::Value) -> u64 {
    json.as_u64().unwrap_or(0)
}

fn parse_traffic(core: CoreType, json: &serde_json::Value) -> (u64, u64) {
    if core == CoreType::Singbox {
        return (number(&json["uploadTotal"]), number(&json["downloadTotal"]));
    }
    parse_outbounds(json)
        .into_iter()
        .fold((0, 0), |sum, (_, (up, down))| (sum.0 + up, sum.1 + down))
}

fn parse_outbounds(json: &serde_json::Value) -> Vec<(String, (u64, u64))> {
    let outbounds = json["stats"]["outbound"].as_object();
    outbounds
        .into_iter()
        .flatten()
        .filter(|(tag, _)| tag.starts_with("proxy") || tag.starts_with(SERVER))
        .map(|(tag, v)| (tag.clone(), (number(&v["uplink"]), number(&v["downlink"]))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traffic_is_read_from_both_cores() {
        let xray = serde_json::json!({"stats": {"outbound": {
            "proxy-0": {"uplink": 1, "downlink": 10},
            "proxy-1": {"uplink": 2, "downlink": 20},
            "direct": {"uplink": 100, "downlink": 100},
        }}});
        assert_eq!(parse_traffic(CoreType::Xray, &xray), (3, 30));
        let singbox = serde_json::json!({"uploadTotal": 5, "downloadTotal": 6});
        assert_eq!(parse_traffic(CoreType::Singbox, &singbox), (5, 6));
        assert_eq!(
            parse_traffic(CoreType::Xray, &serde_json::json!({})),
            (0, 0)
        );
    }
    #[test]
    fn traffic_belongs_to_the_server_that_carried_it() {
        let mut book = Book::default();
        book.begin((1, "g".into()), vec!["a".into(), "b".into()], Tags::new());
        book.others.insert("server-x".into(), "x".into());
        assert!(book.count("mon", vec![("server-x".into(), (1, 2))]));
        assert_eq!(book.servers["x"].total, (1, 2));
        let read = |a: u64, b: u64| vec![("proxy-0".into(), (0, a)), ("proxy-1".into(), (1, b))];
        assert!(book.count("mon", read(100, 10)));
        assert!(!book.count("mon", read(100, 10)));
        assert!(book.count("tue", read(150, 10)));
        assert_eq!(book.servers["a"].total, (0, 150));
        assert_eq!(book.servers["a"].today, (0, 50));
        assert_eq!(book.servers["b"].total, (1, 10));
        assert_eq!(book.servers["b"].today(), (0, 0), "yesterday");

        // The core crashed and was started again
        assert!(book.count("tue", read(30, 10)));
        assert_eq!(book.servers["a"].total, (0, 180));

        book.begin((1, "c".into()), vec!["c".into()], Tags::new());
        assert!(book.count("tue", vec![("proxy".into(), (5, 7))]));
        assert_eq!(book.servers["c"].total, (5, 7));
    }

    #[test]
    fn a_stats_file_survives_being_saved() {
        let mut book = Book::default();
        book.begin((1, "a".into()), vec!["a".into()], Tags::new());
        book.count(&today(), vec![("proxy".into(), (1, 2))]);
        let json = serde_json::to_string(&book).unwrap();
        let book: Book = serde_json::from_str(&json).unwrap();
        assert_eq!(book.servers["a"].today(), (1, 2));
    }
}
