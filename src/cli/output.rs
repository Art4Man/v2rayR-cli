use crate::models::app_config::OutputFormat;
use crate::models::profile::ProfileItem;
use crate::models::routing::RoutingRuleset;
use crate::models::subscription::{SubItem, Usage};
use crate::services::traffic;
use crate::utils::text::{format_bytes, local_time, ordinal, short_id, truncate};
use comfy_table::{ContentArrangement, Table};
use std::sync::atomic::{AtomicBool, Ordering};

static JSON: AtomicBool = AtomicBool::new(false);
static PRINTED: AtomicBool = AtomicBool::new(false);

/// With `--output json`, stdout holds exactly one document.
pub fn use_json() {
    JSON.store(true, Ordering::Relaxed);
}

pub fn is_json() -> bool {
    JSON.load(Ordering::Relaxed)
}

/// Whether the document was printed already.
pub fn is_done() -> bool {
    PRINTED.load(Ordering::Relaxed)
}

/// For commands that print their document themselves.
pub fn mark_done() {
    PRINTED.store(true, Ordering::Relaxed);
}

/// Names and addresses come from strangers and must not control the terminal.
pub fn clean(text: &str) -> String {
    text.replace(|c: char| c.is_control() && !matches!(c, '\n' | '\t'), "")
}

pub fn line(text: &str) {
    match is_json() {
        true => eprintln!("{}", clean(text)),
        false => println!("{}", clean(text)),
    }
}

/// `println!` for people. Goes to stderr when stdout is for a program.
#[macro_export]
macro_rules! say {
    () => { $crate::say!("") };
    ($($text:tt)*) => {
        $crate::cli::output::line(&format!($($text)*))
    };
}

/// Prints the result of a command that says the same to people with `say!`.
pub fn result(value: serde_json::Value) {
    if is_json() {
        print_json(&value);
    }
}

/// Everything about a server except what gives access to it.
fn without_secrets(server: &ProfileItem) -> serde_json::Value {
    let mut json = serde_json::to_value(server).unwrap_or_default();
    if let Some(fields) = json.as_object_mut() {
        for secret in [
            "password",
            "uuid",
            "obfs_password",
            "wg_preshared_key",
            "raw_xray",
            "raw_singbox",
        ] {
            fields.remove(secret);
        }
    }
    json
}

/// Prints servers with their list number, which commands accept in place of an id. `places` are
/// those of the 1st server and of the fallback servers, while these are on.
pub fn print_servers(
    servers: &[(usize, ProfileItem)],
    active_id: Option<&str>,
    places: &[(usize, String)],
    format: &OutputFormat,
) {
    let latency = |s: &ProfileItem| match s.latency {
        Some(ms) => format!("{}ms", ms),
        None if s.test_failed => "failed".to_string(),
        None => "-".to_string(),
    };
    let speed = |s: &ProfileItem| match s.speed {
        Some(speed) => format!("{:.1} MB/s", speed),
        None => "-".to_string(),
    };
    match format {
        OutputFormat::Json => {
            let servers: Vec<_> = servers.iter().map(|(_, s)| without_secrets(s)).collect();
            print_json(&servers);
        }
        OutputFormat::Plain => {
            for (_, s) in servers {
                say!(
                    "{}\t{}\t{}:{}\t{}\t{}\t{}\t{}",
                    short_id(&s.id),
                    s.label(),
                    s.address,
                    s.port,
                    s.config_type,
                    s.network,
                    latency(s),
                    speed(s)
                );
            }
        }
        OutputFormat::Table => {
            let mut table = Table::new();
            table.set_content_arrangement(ContentArrangement::Dynamic);
            let mut header = vec![
                "#", "ID", "Remarks", "Address", "Type", "Network", "TLS", "Latency", "Speed",
            ];
            header.extend((!places.is_empty()).then_some("Place"));
            table.set_header(header);
            for (number, s) in servers {
                let active = active_id == Some(s.id.as_str());
                let mut row = vec![
                    format!("{}{}", number, if active { "*" } else { "" }),
                    short_id(&s.id).to_string(),
                    s.label(),
                    format!("{}:{}", s.address, s.port),
                    s.config_type.to_string(),
                    s.network.to_string(),
                    s.stream_security.to_string(),
                    latency(s),
                    speed(s),
                ];
                let place = places.iter().find(|(_, id)| *id == s.id);
                row.extend(place.map(|(place, _)| ordinal(*place)));
                table.add_row(row);
            }
            say!("{table}");
        }
    }
}

pub fn print_json<T: serde::Serialize + ?Sized>(value: &T) {
    mark_done();
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_default()
    );
}

pub fn print_server_detail(server: &ProfileItem, usage: &traffic::Usage) {
    say!("ID:          {}", server.id);
    say!("Remarks:     {}", server.label());
    say!("Protocol:    {}", server.config_type);
    say!("Address:     {}:{}", server.address, server.port);
    say!("Network:     {}", server.network);
    say!("TLS:         {}", server.stream_security);
    if let Some(ref sni) = server.sni {
        say!("SNI:         {}", sni);
    }
    if let Some(ref path) = server.path {
        say!("Path:        {}", path);
    }
    if let Some(ref host) = server.host {
        say!("Host:        {}", host);
    }
    if let Some(ref alpn) = server.alpn {
        say!("ALPN:        {}", alpn);
    }
    if let Some(ref fp) = server.fingerprint {
        say!("Fingerprint: {}", fp);
    }
    if let Some(ref flow) = server.flow {
        say!("Flow:        {}", flow);
    }
    if let Some(core) = server.core_override {
        say!("Core:        {}", core);
    }
    if let Some(ref via) = server.via {
        say!("Via:         {}", via);
    }
    if let Some(ref exit) = server.exit {
        say!("Exit:        {}", exit);
    }
    if !server.members.is_empty() {
        say!("Members:     {}", server.members.len());
    }
    if let Some(ref sub) = server.member_sub {
        say!("Members:     all servers of subscription {}", sub);
    }
    if let Some(latency) = server.latency {
        say!("Latency:     {}ms", latency);
    } else if server.test_failed {
        say!("Latency:     the last test failed");
    }
    if let Some(speed) = server.speed {
        say!("Speed:       {:.2} MB/s", speed);
    }
    let text = |(up, down)| format!("↓{} ↑{}", format_bytes(down), format_bytes(up));
    if usage.total != (0, 0) {
        say!("Used today:  {}", text(usage.today()));
        say!("Used so far: {}", text(usage.total));
    }
    if let Some(ref sub_id) = server.subscription_id {
        say!("Subscription: {}", sub_id);
    }
}

pub fn print_routing_ruleset(ruleset: &RoutingRuleset, format: &OutputFormat) {
    match format {
        OutputFormat::Json => {
            print_json(ruleset);
        }
        OutputFormat::Plain => {
            say!(
                "{}\t{}\t{} rules",
                ruleset.id,
                ruleset.remarks,
                ruleset.rules.len()
            );
            for (i, rule) in ruleset.rules.iter().enumerate() {
                let status = if rule.enabled { "" } else { " [disabled]" };
                let name = rule.remarks.as_ref();
                say!(
                    "  [{}] {} -> {}{}{}",
                    i,
                    rule.summary(),
                    rule.outbound_tag,
                    status,
                    name.map_or(String::new(), |n| format!(" # {}", n))
                );
            }
        }
        OutputFormat::Table => {
            say!("Ruleset: {} ({})", ruleset.remarks, ruleset.id);
            say!("Everything else: {}", ruleset.final_outbound);
            if let Some(strategy) = &ruleset.domain_strategy {
                say!("Domain strategy: {}", strategy);
            }
            if let Some(url) = &ruleset.url {
                say!("Update address: {}", url);
            }
            say!();

            let mut table = Table::new();
            table.set_content_arrangement(ContentArrangement::Dynamic);
            table.set_header(vec![
                "#", "Outbound", "Domain", "IP", "Port", "Protocol", "Network", "Program",
                "Inbound", "Only for", "Enabled", "Name",
            ]);

            for (i, rule) in ruleset.rules.iter().enumerate() {
                table.add_row(vec![
                    i.to_string().as_str(),
                    &rule.outbound_tag,
                    &rule
                        .domain
                        .as_ref()
                        .map(|d| d.join(", "))
                        .unwrap_or_else(|| "-".to_string()),
                    &rule
                        .ip
                        .as_ref()
                        .map(|i| i.join(", "))
                        .unwrap_or_else(|| "-".to_string()),
                    rule.port.as_deref().unwrap_or("-"),
                    &rule
                        .protocol
                        .as_ref()
                        .map(|p| p.join(", "))
                        .unwrap_or_else(|| "-".to_string()),
                    rule.network.as_deref().unwrap_or("-"),
                    &rule
                        .process
                        .as_ref()
                        .map(|p| p.join(", "))
                        .unwrap_or_else(|| "-".to_string()),
                    &rule
                        .inbound
                        .as_ref()
                        .map(|i| i.join(", "))
                        .unwrap_or_else(|| "-".to_string()),
                    rule.use_for.as_deref().unwrap_or("-"),
                    if rule.enabled { "yes" } else { "no" },
                    rule.remarks.as_deref().unwrap_or("-"),
                ]);
            }

            say!("{table}");
        }
    }
}

pub fn print_routing_rulesets(rulesets: &[RoutingRuleset], active_id: &str, format: &OutputFormat) {
    match format {
        OutputFormat::Json => {
            print_json(rulesets);
        }
        OutputFormat::Plain => {
            for r in rulesets {
                let marker = if r.id == active_id { " *" } else { "" };
                say!("{}\t{}\t{} rules{}", r.id, r.remarks, r.rules.len(), marker);
            }
        }
        OutputFormat::Table => {
            let mut table = Table::new();
            table.set_content_arrangement(ContentArrangement::Dynamic);
            table.set_header(vec!["ID", "Name", "Rules", "Active"]);

            for r in rulesets {
                table.add_row(vec![
                    &r.id,
                    &r.remarks,
                    &r.rules.len().to_string(),
                    &if r.id == active_id {
                        "*".to_string()
                    } else {
                        String::new()
                    },
                ]);
            }

            say!("{table}");
        }
    }
}

pub fn print_subscriptions(subs: &[SubItem], format: &OutputFormat) {
    let usage = |s: &SubItem| s.usage.as_ref().map_or("-".to_string(), Usage::to_string);
    match format {
        OutputFormat::Json => {
            print_json(subs);
        }
        OutputFormat::Plain => {
            for s in subs {
                say!(
                    "{}\t{}\t{}\t{}\t{}",
                    short_id(&s.id),
                    s.remarks,
                    s.profile_count,
                    local_time(s.last_updated, "%Y-%m-%d %H:%M"),
                    usage(s)
                );
            }
        }
        OutputFormat::Table => {
            let mut table = Table::new();
            table.set_content_arrangement(ContentArrangement::Dynamic);
            table.set_header(vec![
                "ID",
                "Remarks",
                "URL",
                "Servers",
                "Last Updated",
                "Quota",
            ]);

            for s in subs {
                let url_display = truncate(&s.url, 50);
                table.add_row(vec![
                    short_id(&s.id),
                    &s.remarks,
                    &url_display,
                    &s.profile_count.to_string(),
                    &local_time(s.last_updated, "%Y-%m-%d %H:%M"),
                    &usage(s),
                ]);
            }

            say!("{table}");
        }
    }
}
