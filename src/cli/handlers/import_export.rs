use crate::services::{share_link, storage};
use anyhow::{Context, Result};

pub fn handle_import(uris: Vec<String>, clipboard: bool, file: Option<String>) -> Result<()> {
    let mut all_uris = uris;

    // Read from clipboard
    if clipboard {
        match arboard::Clipboard::new().and_then(|mut cb| cb.get_text()) {
            Ok(text) => {
                for line in text.lines() {
                    let line = line.trim();
                    if !line.is_empty() {
                        all_uris.push(line.to_string());
                    }
                }
            }
            Err(e) => {
                eprintln!("Failed to read clipboard: {}", e);
            }
        }
    }

    // Read from file
    if let Some(path) = file {
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("Failed to read file: {}", path))?;
        for line in content.lines() {
            let line = line.trim();
            if !line.is_empty() {
                all_uris.push(line.to_string());
            }
        }
    }

    if all_uris.is_empty() {
        println!("No links to import");
        return Ok(());
    }

    let mut imported = 0;
    let mut failed = 0;

    for uri in &all_uris {
        match share_link::parse(uri) {
            Ok(profile) => {
                let label = profile.label();
                storage::add_server(profile)?;
                println!("  + {}", label);
                imported += 1;
            }
            Err(e) => {
                let preview = if uri.len() > 50 {
                    format!("{}...", &uri[..47])
                } else {
                    uri.clone()
                };
                eprintln!("  x {}: {}", preview, e);
                failed += 1;
            }
        }
    }

    println!("\nImported: {}, Failed: {}", imported, failed);
    Ok(())
}

pub fn handle_export(servers: Vec<String>, all: bool) -> Result<()> {
    let profiles = if all || servers.is_empty() {
        storage::load_servers()?
    } else {
        let mut found = Vec::new();
        for query in &servers {
            match storage::find_server(query)? {
                Some(s) => found.push(s),
                None => eprintln!("Server not found: {}", query),
            }
        }
        found
    };

    if profiles.is_empty() {
        println!("No servers to export");
        return Ok(());
    }

    for profile in &profiles {
        match share_link::to_link(profile) {
            Ok(link) => println!("{}", link),
            Err(e) => eprintln!("# Cannot export '{}': {}", profile.label(), e),
        }
    }

    Ok(())
}
