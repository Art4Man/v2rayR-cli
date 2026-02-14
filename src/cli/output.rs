use crate::models::app_config::OutputFormat;
use crate::models::profile::ProfileItem;
use crate::models::subscription::SubItem;
use comfy_table::{ContentArrangement, Table};

pub fn print_servers(servers: &[ProfileItem], format: &OutputFormat) {
    match format {
        OutputFormat::Json => {
            println!("{}", serde_json::to_string_pretty(servers).unwrap_or_default());
        }
        OutputFormat::Plain => {
            for s in servers {
                println!(
                    "{}\t{}\t{}:{}\t{}\t{}\t{}",
                    &s.id[..8],
                    s.label(),
                    s.address,
                    s.port,
                    s.config_type,
                    s.network,
                    s.latency.map(|l| format!("{}ms", l)).unwrap_or_else(|| "-".to_string())
                );
            }
        }
        OutputFormat::Table => {
            let mut table = Table::new();
            table.set_content_arrangement(ContentArrangement::Dynamic);
            table.set_header(vec!["ID", "Remarks", "Address", "Type", "Network", "TLS", "Latency"]);

            for s in servers {
                table.add_row(vec![
                    &s.id[..8.min(s.id.len())],
                    &s.label(),
                    &format!("{}:{}", s.address, s.port),
                    &s.config_type.to_string(),
                    &s.network.to_string(),
                    &s.stream_security.to_string(),
                    &s.latency.map(|l| format!("{}ms", l)).unwrap_or_else(|| "-".to_string()),
                ]);
            }

            println!("{table}");
        }
    }
}

pub fn print_server_detail(server: &ProfileItem) {
    println!("ID:          {}", server.id);
    println!("Remarks:     {}", server.label());
    println!("Protocol:    {}", server.config_type);
    println!("Address:     {}:{}", server.address, server.port);
    println!("Network:     {}", server.network);
    println!("TLS:         {}", server.stream_security);
    if let Some(ref sni) = server.sni {
        println!("SNI:         {}", sni);
    }
    if let Some(ref path) = server.path {
        println!("Path:        {}", path);
    }
    if let Some(ref host) = server.host {
        println!("Host:        {}", host);
    }
    if let Some(ref alpn) = server.alpn {
        println!("ALPN:        {}", alpn);
    }
    if let Some(ref fp) = server.fingerprint {
        println!("Fingerprint: {}", fp);
    }
    if let Some(latency) = server.latency {
        println!("Latency:     {}ms", latency);
    }
    if let Some(speed) = server.speed {
        println!("Speed:       {:.2} MB/s", speed);
    }
    if let Some(ref sub_id) = server.subscription_id {
        println!("Subscription: {}", sub_id);
    }
}

pub fn print_subscriptions(subs: &[SubItem], format: &OutputFormat) {
    match format {
        OutputFormat::Json => {
            println!("{}", serde_json::to_string_pretty(subs).unwrap_or_default());
        }
        OutputFormat::Plain => {
            for s in subs {
                println!(
                    "{}\t{}\t{}\t{}",
                    &s.id[..8],
                    s.remarks,
                    s.profile_count,
                    s.last_updated
                        .map(|t| chrono::DateTime::from_timestamp(t, 0)
                            .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                            .unwrap_or_else(|| "-".to_string()))
                        .unwrap_or_else(|| "never".to_string())
                );
            }
        }
        OutputFormat::Table => {
            let mut table = Table::new();
            table.set_content_arrangement(ContentArrangement::Dynamic);
            table.set_header(vec!["ID", "Remarks", "URL", "Servers", "Last Updated"]);

            for s in subs {
                let url_display = if s.url.len() > 50 {
                    format!("{}...", &s.url[..47])
                } else {
                    s.url.clone()
                };
                table.add_row(vec![
                    &s.id[..8.min(s.id.len())],
                    &s.remarks,
                    &url_display,
                    &s.profile_count.to_string(),
                    &s.last_updated
                        .map(|t| chrono::DateTime::from_timestamp(t, 0)
                            .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                            .unwrap_or_else(|| "-".to_string()))
                        .unwrap_or_else(|| "never".to_string()),
                ]);
            }

            println!("{table}");
        }
    }
}
