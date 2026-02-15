use crate::cli::app::SpeedCommands;
use crate::services::{speed_test, storage};
use anyhow::Result;

pub async fn handle(cmd: SpeedCommands) -> Result<()> {
    match cmd {
        SpeedCommands::Ping {
            server,
            all,
            count,
            timeout,
        } => {
            let mut servers = if all {
                storage::load_servers()?
            } else if let Some(query) = server {
                match storage::find_server(&query)? {
                    Some(s) => vec![s],
                    None => {
                        eprintln!("Server not found: {}", query);
                        return Ok(());
                    }
                }
            } else {
                storage::load_servers()?
            };

            if servers.is_empty() {
                println!("No servers to ping");
                return Ok(());
            }

            println!(
                "{:<30} {:<20} {:>10}",
                "Remarks", "Address", "Latency"
            );
            println!("{}", "-".repeat(62));

            for server in &mut servers {
                let latency =
                    speed_test::tcp_ping_avg(&server.address, server.port, count, timeout);

                let latency_str = if let Some(avg) = latency {
                    server.latency = Some(avg);
                    format!("{}ms", avg)
                } else {
                    "timeout".to_string()
                };

                let addr = format!("{}:{}", server.address, server.port);
                println!(
                    "{:<30} {:<20} {:>10}",
                    server.label(),
                    &addr[..20.min(addr.len())],
                    latency_str
                );
            }

            // Save latency results
            storage::save_servers(&servers)?;

            Ok(())
        }

        SpeedCommands::Test { url, socks_port } => {
            let port = match socks_port {
                Some(p) => p,
                None => {
                    let config = storage::load_config()?;
                    config.inbound.socks_port
                }
            };

            println!("Testing download speed through SOCKS5 proxy on port {}...", port);

            match speed_test::download_speed_test(port, url.as_deref()).await {
                Ok(speed) => {
                    println!("Download speed: {:.2} MB/s", speed);
                }
                Err(e) => {
                    eprintln!("Speed test failed: {}", e);
                    eprintln!("Make sure you are connected to a server first.");
                }
            }

            Ok(())
        }
    }
}
