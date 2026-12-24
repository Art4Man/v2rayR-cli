use crate::cli::app::SpeedCommands;
use crate::cli::output;
use crate::models::profile::ConfigType;
use crate::say;
use crate::services::speed_test::{self, TestResult};
use crate::services::storage;
use crate::utils::process;
use crate::utils::text::{printable, truncate};
use anyhow::{Context, Result};
use serde_json::json;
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
                Some(query) => vec![storage::find_server(&query)?],
                None => storage::load_servers()?,
            };
            if servers.len() > 1 {
                servers.retain(|s| s.config_type != ConfigType::Group);
            }
            if servers.is_empty() {
                say!("No servers to ping");
                output::result(json!([]));
                return Ok(());
            }

            say!("{:<30} {:<30} {:>10}", "Remarks", "Address", "Latency");
            say!("{}", "-".repeat(72));
            let results = Mutex::new(Vec::with_capacity(servers.len()));
            let report = |index: usize, result: TestResult| {
                let server = &servers[index];
                let text = match &result {
                    Ok(ms) => format!("{}ms", ms),
                    Err(e) => e.to_string(),
                };
                say!(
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
                process::stoppable(speed_test::real_delay_all(&servers, &config, false, report))
                    .await?;
            } else {
                let subs = storage::load_subscriptions()?;
                speed_test::tcp_ping_all(&servers, &subs, count, timeout, report);
                if !servers.iter().all(speed_test::supports_tcp_ping) {
                    say!("UDP servers do not answer TCP pings, test them with --real");
                }
                say!("Only the ports were tested, so these times are not kept. --real tests the servers");
            }
            let results = results.into_inner().unwrap_or_else(|e| e.into_inner());
            storage::save_latencies(&results, real)?;
            let as_json = |(id, result): &(String, TestResult)| {
                let name = servers.iter().find(|s| s.id == *id).map(|s| s.label());
                let error = result.as_ref().err().map(ToString::to_string);
                json!({ "id": id, "name": name, "delay_ms": result.as_ref().ok(), "error": error })
            };
            output::result(json!(results.iter().map(as_json).collect::<Vec<_>>()));
            Ok(())
        }

        SpeedCommands::Test {
            servers, all, url, ..
        } if all || !servers.is_empty() => {
            let servers = if all {
                let mut stored = storage::load_servers()?;
                stored.retain(|s| s.config_type != ConfigType::Group && !s.test_failed);
                stored
            } else {
                servers
                    .iter()
                    .map(|query| storage::find_server(query))
                    .collect::<Result<Vec<_>>>()?
            };
            let config = storage::load_config()?;
            say!(
                "Measuring {} server(s), up to 10 s and 25 MB of data each...",
                servers.len()
            );
            let mut results = Vec::new();
            for server in &servers {
                let test = speed_test::server_speed(server, &config, url.as_deref());
                let result = process::stoppable(test).await;
                let text = match &result {
                    Ok(speed) => format!("{:.2} MB/s", speed),
                    Err(e) => format!("{:#}", e),
                };
                let name = truncate(&printable(&server.label()), 40);
                say!("{:<40} {:>12}", name, text);
                results.push(json!({
                    "id": server.id,
                    "name": server.label(),
                    "mb_per_s": result.as_ref().ok(),
                    "error": result.as_ref().err().map(|e| format!("{:#}", e)),
                }));
                storage::save_speed(&server.id, result.ok())?;
            }
            output::result(json!(results));
            Ok(())
        }

        SpeedCommands::Test {
            url, socks_port, ..
        } => {
            let port = match socks_port {
                Some(port) => port,
                None => storage::load_config()?.inbound.socks_port,
            };
            say!("Testing download speed through SOCKS port {}...", port);
            let speed = speed_test::download_speed_test(port, url.as_deref())
                .await
                .context("Speed test failed. Are you connected to a server?")?;
            say!("Download speed: {:.2} MB/s", speed);
            output::result(json!({ "mb_per_s": speed }));
            Ok(())
        }
    }
}
