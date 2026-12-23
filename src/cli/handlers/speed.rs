use crate::cli::app::SpeedCommands;
use crate::models::profile::ConfigType;
use crate::services::speed_test::{self, TestResult};
use crate::services::storage;
use crate::utils::process;
use crate::utils::text::{printable, truncate};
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
            let report = |index: usize, result: TestResult| {
                let server = &servers[index];
                let text = match &result {
                    Ok(ms) => format!("{}ms", ms),
                    Err(e) => e.to_string(),
                };
                println!(
                    "{:<30} {:<30} {:>10}",
                    truncate(&server.label(), 30),
                    truncate(&format!("{}:{}", server.address, server.port), 30),
                    text
                );
                let mut results = results.lock().unwrap_or_else(|e| e.into_inner());
                results.push((server.id.clone(), result));
            };

            if real {
                let config = storage::load_config()?;
                process::stoppable(speed_test::real_delay_all(&servers, &config, report)).await?;
            } else {
                speed_test::tcp_ping_all(&servers, count, timeout, report);
                if !servers.iter().all(speed_test::supports_tcp_ping) {
                    println!("UDP servers do not answer TCP pings, test them with --real");
                }
            }
            let results = results.into_inner().unwrap_or_else(|e| e.into_inner());
            storage::save_latencies(&results)
        }

        SpeedCommands::Test {
            servers, all, url, ..
        } if all || !servers.is_empty() => {
            let servers = if all {
                let mut stored = storage::load_servers()?;
                stored.retain(|s| s.config_type != ConfigType::Group && !s.test_failed);
                stored
            } else {
                let find = |query: &String| {
                    storage::find_server(query)?
                        .with_context(|| format!("Server not found: {}", query))
                };
                servers.iter().map(find).collect::<Result<Vec<_>>>()?
            };
            let config = storage::load_config()?;
            println!(
                "Measuring {} server(s), up to 10 s and 25 MB of data each...",
                servers.len()
            );
            for server in &servers {
                let test = speed_test::server_speed(server, &config, url.as_deref());
                let result = process::stoppable(test).await;
                let text = match &result {
                    Ok(speed) => format!("{:.2} MB/s", speed),
                    Err(e) => format!("{:#}", e),
                };
                let name = truncate(&printable(&server.label()), 40);
                println!("{:<40} {:>12}", name, text);
                storage::save_speed(&server.id, result.ok())?;
            }
            Ok(())
        }

        SpeedCommands::Test {
            url, socks_port, ..
        } => {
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
