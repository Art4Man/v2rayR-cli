use crate::cli::app::{ProtocolArg, ServerCommands};
use crate::cli::output;
use crate::models::app_config::OutputFormat;
use crate::models::profile::{ConfigType, Network, ProfileItem, StreamSecurity};
use crate::services::storage;
use anyhow::{bail, Result};

pub fn handle(cmd: ServerCommands, format: &OutputFormat) -> Result<()> {
    match cmd {
        ServerCommands::List => {
            let servers = storage::load_servers()?;
            if servers.is_empty() {
                println!("No servers found. Add one with: v2rayr server add");
            } else {
                output::print_servers(&servers, format);
            }
        }

        ServerCommands::Add {
            protocol,
            address,
            port,
            password,
            remarks,
            network,
            tls,
            sni,
            method,
            path,
            host,
            alpn,
            fingerprint,
            public_key,
            short_id,
        } => {
            let config_type = match protocol {
                ProtocolArg::Vmess => ConfigType::VMess,
                ProtocolArg::Vless => ConfigType::VLESS,
                ProtocolArg::Ss => ConfigType::Shadowsocks,
                ProtocolArg::Trojan => ConfigType::Trojan,
                ProtocolArg::Socks => ConfigType::Socks,
                ProtocolArg::Http => ConfigType::Http,
            };

            let mut profile = ProfileItem::new(config_type, address, port);
            profile.password = password;
            profile.remarks = remarks.unwrap_or_default();
            profile.username = method;
            profile.path = path;
            profile.host = host;
            profile.sni = sni;
            profile.alpn = alpn;
            profile.fingerprint = fingerprint;
            profile.public_key = public_key;
            profile.short_id = short_id;

            if let Some(ref net) = network {
                profile.network = match net.as_str() {
                    "tcp" => Network::Tcp,
                    "ws" => Network::Ws,
                    "grpc" => Network::Grpc,
                    "h2" => Network::H2,
                    "kcp" => Network::Kcp,
                    "quic" => Network::Quic,
                    "httpupgrade" => Network::HttpUpgrade,
                    _ => Network::Tcp,
                };
            }

            if let Some(ref security) = tls {
                profile.stream_security = match security.as_str() {
                    "tls" => StreamSecurity::Tls,
                    "reality" => StreamSecurity::Reality,
                    _ => StreamSecurity::None,
                };
            }

            let id = profile.id.clone();
            storage::add_server(profile)?;
            println!("Server added: {}", &id[..8]);
        }

        ServerCommands::Rm { server } => {
            let found = storage::find_server(&server)?;
            match found {
                Some(s) => {
                    storage::remove_server(&s.id)?;
                    println!("Server removed: {}", s.label());
                }
                None => bail!("Server not found: {}", server),
            }
        }

        ServerCommands::Show { server } => {
            let found = storage::find_server(&server)?;
            match found {
                Some(s) => output::print_server_detail(&s),
                None => bail!("Server not found: {}", server),
            }
        }

        ServerCommands::Select { server } => {
            let found = storage::find_server(&server)?;
            match found {
                Some(s) => {
                    let mut config = storage::load_config()?;
                    config.general.active_server_id = Some(s.id.clone());
                    storage::save_config(&config)?;
                    println!("Active server set to: {}", s.label());
                }
                None => bail!("Server not found: {}", server),
            }
        }
    }

    Ok(())
}
