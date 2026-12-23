use crate::cli::output;
use crate::models::app_config::OutputFormat;
use crate::services::conn_log::{self, Event, Visit, Way};
use crate::utils::paths;
use crate::utils::text::printable;
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::Duration;

const POLL: Duration = Duration::from_millis(500);

pub fn visit_line(visit: &Visit) -> String {
    let mark = if visit.is_problem() { '✗' } else { ' ' };
    let site = printable(&visit.site);
    format!("{} {} {:<45} {}", visit.time, mark, site, visit.result())
}

fn event_line(event: &Event) -> String {
    let mark = if event.is_problem { '✗' } else { ' ' };
    format!("{} {} {}", event.time, mark, printable(&event.text))
}

fn visit_json(visit: &Visit) -> Value {
    let way = match &visit.way {
        Way::Server => "server",
        Way::Direct => "direct",
        Way::Blocked => "blocked",
        Way::Other(tag) => tag,
        Way::Unknown => "unknown",
    };
    json!({ "time": visit.time, "site": visit.site, "way": way, "problem": visit.problem })
}

fn event_json(event: &Event) -> Value {
    json!({ "time": event.time, "problem": event.is_problem, "message": event.text })
}

/// Connections that were not shown yet. One that fails later is shown again.
#[derive(Default)]
pub struct NewVisits {
    seen: HashSet<(String, Way)>,
}

impl NewVisits {
    pub fn read(&mut self, max: usize) -> Vec<Visit> {
        let key = |v: &Visit| (v.original.clone(), v.way.clone());
        let mut visits = conn_log::latest(usize::MAX);
        let now: HashSet<_> = visits.iter().map(key).collect();
        visits.retain(|v| !self.seen.contains(&key(v)));
        visits.drain(..visits.len().saturating_sub(max));
        self.seen = now;
        visits
    }
}

pub async fn handle(app: bool, lines: usize, follow: bool, format: &OutputFormat) -> Result<()> {
    let is_json = matches!(format, OutputFormat::Json);
    if follow {
        return follow_log(app, lines, is_json).await;
    }
    if app {
        let events = conn_log::latest_events(lines);
        if is_json {
            output::print_json(&events.iter().map(event_json).collect::<Vec<_>>());
        } else if events.is_empty() {
            println!("Nothing was logged yet, or logging.app_log is false");
        }
        for event in events.iter().filter(|_| !is_json) {
            println!("{}", event_line(event));
        }
        return Ok(());
    }
    let visits = conn_log::latest(lines);
    if is_json {
        output::print_json(&visits.iter().map(visit_json).collect::<Vec<_>>());
    } else if visits.is_empty() {
        println!(
            "No connections were logged. Files: {}",
            paths::log_dir().display()
        );
    }
    for visit in visits.iter().filter(|_| !is_json) {
        println!("{}", visit_line(visit));
    }
    Ok(())
}

/// With `--output json` every line is one object.
async fn follow_log(app: bool, lines: usize, is_json: bool) -> Result<()> {
    let mut visits = NewVisits::default();
    let mut events: Vec<Event> = Vec::new();
    let mut max = lines;
    let mut stop = std::pin::pin!(tokio::signal::ctrl_c());
    loop {
        if app {
            let latest = conn_log::latest_events(usize::MAX);
            // Everything after the last event that was shown
            let known = events.last();
            let position = known.and_then(|k| latest.iter().rposition(|e| e == k));
            let new = &latest[position.map_or(0, |p| p + 1)..];
            for event in &new[new.len().saturating_sub(max)..] {
                match is_json {
                    true => println!("{}", event_json(event)),
                    false => println!("{}", event_line(event)),
                }
            }
            events = latest;
        } else {
            for visit in visits.read(max) {
                match is_json {
                    true => println!("{}", visit_json(&visit)),
                    false => println!("{}", visit_line(&visit)),
                }
            }
        }
        max = usize::MAX;
        tokio::select! {
            _ = tokio::time::sleep(POLL) => {}
            _ = &mut stop => return Ok(()),
        }
    }
}
