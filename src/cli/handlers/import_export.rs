use crate::services::{config_parser, share_link, storage};
use anyhow::{Context, Result};

pub fn handle_import(uris: Vec<String>, clipboard: bool, file: Option<String>) -> Result<()> {
    let mut inputs = Vec::new();
    if !uris.is_empty() {
        inputs.push(uris.join("\n"));
    }
    if clipboard {
        let text = arboard::Clipboard::new()
            .and_then(|mut cb| cb.get_text())
            .context("Failed to read clipboard")?;
        inputs.push(text);
    }
    if let Some(path) = file {
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("Failed to read file: {}", path))?;
        inputs.push(content);
    }
    if inputs.is_empty() {
        println!("No input provided. Use --clipboard, --file, or provide URIs.");
        return Ok(());
    }

    let (mut imported, mut duplicates, mut errors) = (0, 0, 0);
    storage::modify_servers(|servers| {
        for input in &inputs {
            let result = config_parser::parse_from_clipboard(input, servers);
            for profile in &result.imported {
                println!("  + {}", profile.label());
            }
            for error in &result.errors {
                eprintln!("  ! {}", error);
            }
            imported += result.imported.len();
            duplicates += result.duplicates.len();
            errors += result.errors.len();
            servers.extend(result.imported);
        }
        Ok(())
    })?;

    print!("\nImported: {}", imported);
    if duplicates > 0 {
        print!(", Duplicates skipped: {}", duplicates);
    }
    if errors > 0 {
        print!(", Errors: {}", errors);
    }
    println!();
    anyhow::ensure!(errors == 0 || imported + duplicates > 0, "Nothing imported");
    Ok(())
}

pub fn handle_export(servers: Vec<String>, all: bool, qr: bool) -> Result<()> {
    let profiles = if all || servers.is_empty() {
        storage::load_servers()?
    } else {
        servers
            .iter()
            .map(|query| {
                storage::find_server(query)?.with_context(|| format!("Server not found: {}", query))
            })
            .collect::<Result<_>>()?
    };
    if profiles.is_empty() {
        println!("No servers to export");
        return Ok(());
    }

    for profile in &profiles {
        let result = share_link::to_link(profile).and_then(|link| {
            Ok(match qr {
                true => format!(
                    "{}\n{}",
                    profile.label(),
                    black_on_white(&share_link::qr_text(&link)?)
                ),
                false => link,
            })
        });
        match result {
            Ok(text) => println!("{}", text),
            Err(e) => eprintln!("# Cannot export '{}': {:#}", profile.label(), e),
        }
    }
    Ok(())
}

/// Scanners need dark modules on a light background, whatever the terminal theme is.
fn black_on_white(qr: &str) -> String {
    let line = |l| format!("\x1b[38;5;16;48;5;231m{}\x1b[0m\n", l);
    qr.lines().map(line).collect()
}
