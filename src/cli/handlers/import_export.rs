use crate::cli::output;
use crate::say;
use crate::services::{config_parser, share_link, storage};
use crate::utils::text::printable;
use anyhow::{bail, Context, Result};
use serde_json::json;
use std::io::{IsTerminal, Read};
use std::path::Path;

/// `-`, or a pipe when nothing else is given, reads from stdin. Files can stand between the
/// links, so that `import *.conf` works.
pub fn handle_import(mut uris: Vec<String>, clipboard: bool, file: Option<String>) -> Result<()> {
    // Each text with the path of its file
    let mut inputs = Vec::new();
    let nothing_given = uris.is_empty() && !clipboard && file.is_none();
    if uris.iter().any(|u| u == "-") || (nothing_given && !std::io::stdin().is_terminal()) {
        uris.retain(|u| u != "-");
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .context("Failed to read stdin")?;
        inputs.push((text, String::new()));
    }
    let (files, uris): (Vec<_>, Vec<_>) = uris.into_iter().partition(|u| is_file(u));
    if !uris.is_empty() {
        inputs.push((uris.join("\n"), String::new()));
    }
    if clipboard {
        let text = arboard::Clipboard::new()
            .and_then(|mut cb| cb.get_text())
            .context("Failed to read clipboard")?;
        inputs.push((text, String::new()));
    }
    for path in files.into_iter().chain(file) {
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("Failed to read file: {}", path))?;
        inputs.push((content, path));
    }
    if inputs.iter().all(|(text, _)| text.trim().is_empty()) {
        bail!("Nothing to import. Give links, files, --clipboard, or pipe them in");
    }

    let (mut imported, mut duplicates, mut errors) = (Vec::new(), 0, Vec::new());
    storage::modify_servers(|servers| {
        for (input, path) in &inputs {
            let result = config_parser::parse_file(input, path, servers);
            for profile in &result.imported {
                say!("  + {}", printable(&profile.label()));
                imported.push(json!({ "id": profile.id, "name": profile.label() }));
            }
            for error in &result.errors {
                eprintln!("  ! {}", output::clean(error));
            }
            duplicates += result.duplicates.len();
            errors.extend(result.errors);
            servers.extend(result.imported);
        }
        Ok(())
    })?;

    let mut summary = format!("\nImported: {}", imported.len());
    if duplicates > 0 {
        summary += &format!(", Duplicates skipped: {}", duplicates);
    }
    if !errors.is_empty() {
        summary += &format!(", Errors: {}", errors.len());
    }
    say!("{}", summary);
    if !errors.is_empty() && imported.is_empty() && duplicates == 0 {
        bail!("Nothing imported. {}", errors.join("; "));
    }
    output::result(json!({ "imported": imported, "duplicates": duplicates, "errors": errors }));
    Ok(())
}

/// A name that ends in `.conf` counts even when the file is missing, for a clear message.
fn is_file(argument: &str) -> bool {
    let is_conf = argument.to_lowercase().ends_with(".conf");
    !argument.contains("://") && (is_conf || Path::new(argument).is_file())
}

pub fn handle_export(servers: Vec<String>, all: bool, qr: bool) -> Result<()> {
    let profiles = if all || servers.is_empty() {
        storage::load_servers()?
    } else {
        servers
            .iter()
            .map(|query| storage::find_server(query))
            .collect::<Result<_>>()?
    };
    if profiles.is_empty() {
        say!("No servers to export");
        output::result(json!([]));
        return Ok(());
    }

    let mut links = Vec::new();
    for profile in &profiles {
        let result = share_link::to_link(profile).and_then(|link| {
            Ok(match qr && !output::is_json() {
                true => format!(
                    "{}\n{}",
                    profile.label(),
                    black_on_white(&share_link::qr_text(&link)?)
                ),
                false => link,
            })
        });
        match result {
            Ok(link) if output::is_json() => {
                links.push(json!({ "id": profile.id, "name": profile.label(), "link": link }))
            }
            Ok(text) => println!("{}", text),
            Err(e) => eprintln!("# Cannot export '{}': {:#}", profile.label(), e),
        }
    }
    output::result(json!(links));
    Ok(())
}

/// Scanners need dark modules on a light background, whatever the terminal theme is.
fn black_on_white(qr: &str) -> String {
    let line = |l| format!("\x1b[38;5;16;48;5;231m{}\x1b[0m\n", l);
    qr.lines().map(line).collect()
}
