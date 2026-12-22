use crate::cli::app::SpeedCommands;
use crate::models::profile::ConfigType;
use crate::services::{speed_test, storage};
use crate::utils::text::truncate;
use anyhow::{Context, Result};
use std::sync::Mutex;

pub async fn handle(cmd: SpeedCommands) -> Result<()> {
    match cmd {
        SpeedCommands::Ping {
            server,
            all,
            real,
            count,
            timeout,
        } => {
            let mut servers = match server.filter(|_| !all) {
                Some(query) => vec![storage::find_server(&query)?
                    .with_context(|| format!("Server not found: {}", query))?],
                None => storage::load_servers()?,
            };
            if servers.len() > 1 {
                servers.retain(|s| s.config_type != ConfigType::Group);
            }
            if servers.is_empty() {
                println!("No servers to ping");
                return Ok(());
            }

            println!("{:<30} {:<30} {:>10}", "Remarks", "Address", "Latency");
            println!("{}", "-".repeat(72));
            let results = Mutex::new(Vec::with_capacity(servers.len()));
            let report = |index: usize, latency: Option<u32>, text: String| {
                let server = &servers[index];
                println!(
                    "{:<30} {:<30} {:>10}",
                    truncate(&server.label(), 30),
                    truncate(&format!("{}:{}", server.address, server.port), 30),
                    text
                );
                let mut results = results.lock().unwrap_or_else(|e| e.into_inner());
                results.push((server.id.clone(), latency));
            };

            if real {
                let config = storage::load_config()?;
                speed_test::real_delay_all(&servers, &config, |index, result| match result {
                    Ok(ms) => report(index, Some(ms), format!("{}ms", ms)),
                    Err(e) => report(index, None, format!("{:#}", e)),
                })
                .await?;
            } else {
                speed_test::tcp_ping_all(&servers, count, timeout, |index, latency| {
                    let text = match latency {
                        Some(ms) => format!("{}ms", ms),
                        None if !speed_test::supports_tcp_ping(&servers[index]) => {
                            "UDP, use --real".to_string()
                        }
                        None => "timeout".to_string(),
                    };
                    report(index, latency, text);
                });
            }
            let results = results.into_inner().unwrap_or_else(|e| e.into_inner());
            storage::save_latencies(&results)
        }

        SpeedCommands::Test { url, socks_port } => {
            let port = match socks_port {
                Some(port) => port,
                None => storage::load_config()?.inbound.socks_port,
            };
            println!("Testing download speed through SOCKS port {}...", port);
            let speed = speed_test::download_speed_test(port, url.as_deref())
                .await
                .context("Speed test failed. Are you connected to a server?")?;
            println!("Download speed: {:.2} MB/s", speed);
            Ok(())
        }
    }
}
