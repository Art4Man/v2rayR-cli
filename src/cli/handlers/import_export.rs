use crate::services::{config_parser, share_link, storage};
use anyhow::{Context, Result};

pub fn handle_import(uris: Vec<String>, clipboard: bool, file: Option<String>) -> Result<()> {
    let mut all_inputs = uris;

    if clipboard {
        let text = arboard::Clipboard::new()
            .and_then(|mut cb| cb.get_text())
            .context("Failed to read clipboard")?;
        all_inputs.push(text);
    }

    if let Some(path) = file {
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("Failed to read file: {}", path))?;
        all_inputs.push(content);
    }

    if all_inputs.is_empty() {
        println!("No input provided. Use --clipboard, --file, or provide URIs.");
        return Ok(());
    }

    let existing = storage::load_servers().unwrap_or_default();
    let mut total_imported = 0;
    let mut total_duplicates = 0;
    let mut total_errors = 0;

    for input in &all_inputs {
        let result = config_parser::parse_from_clipboard(input, &existing);

        for profile in result.imported {
            let label = profile.label();
            match storage::add_server(profile) {
                Ok(_) => {
                    println!("  + {}", label);
                    total_imported += 1;
                }
                Err(e) => {
                    eprintln!("  x {}: {}", label, e);
                    total_errors += 1;
                }
            }
        }

        total_duplicates += result.duplicates.len();
        for err in result.errors {
            eprintln!("  ! {}", err);
            total_errors += 1;
        }
    }

    print!("\nImported: {}", total_imported);
    if total_duplicates > 0 {
        print!(", Duplicates: {}", total_duplicates);
    }
    if total_errors > 0 {
        print!(", Errors: {}", total_errors);
    }
    println!();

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
