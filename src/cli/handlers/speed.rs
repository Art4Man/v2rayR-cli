use crate::cli::app::SpeedCommands;
use crate::services::storage;
use anyhow::Result;
use std::net::TcpStream;
use std::time::{Duration, Instant};

pub fn handle(cmd: SpeedCommands) -> Result<()> {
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
                let addr = format!("{}:{}", server.address, server.port);
                let mut times: Vec<u128> = Vec::new();

                for _ in 0..count {
                    let start = Instant::now();
                    match TcpStream::connect_timeout(
                        &addr.parse().unwrap_or_else(|_| {
                            format!("0.0.0.0:{}", server.port).parse().unwrap()
                        }),
                        Duration::from_millis(timeout),
                    ) {
                        Ok(_) => {
                            times.push(start.elapsed().as_millis());
                        }
                        Err(_) => {}
                    }
                }

                let latency_str = if times.is_empty() {
                    "timeout".to_string()
                } else {
                    let avg = times.iter().sum::<u128>() / times.len() as u128;
                    server.latency = Some(avg as u32);
                    format!("{}ms", avg)
                };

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
    }
}
