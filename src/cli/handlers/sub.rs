use crate::cli::app::SubCommands;
use crate::cli::handlers::server::{refuse_in_use, say_how_to_replace};
use crate::cli::output;
use crate::models::app_config::OutputFormat;
use crate::models::profile::ProfileItem;
use crate::models::subscription::SubItem;
use crate::say;
use crate::services::subscription::{self, Route};
use crate::services::{fallback, storage};
use crate::utils::fail::Fail;
use crate::utils::fields;
use crate::utils::text::{format_bytes, short_id};
use anyhow::{bail, Result};
use serde_json::json;

pub async fn handle(cmd: SubCommands, format: &OutputFormat) -> Result<()> {
    match cmd {
        SubCommands::List => {
            let subs = storage::load_subscriptions()?;
            if subs.is_empty() && !output::is_json() {
                say!("No subscriptions found. Add one with: v2rayr sub add <url>");
            } else {
                output::print_subscriptions(&subs, format);
            }
        }

        SubCommands::Add {
            url,
            remarks,
            filter,
            interval,
            user_agent,
        } => {
            let host = url::Url::parse(&url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string));
            let remarks = remarks.or(host).unwrap_or_else(|| url.clone());
            let mut sub = SubItem::new(url, remarks);
            sub.filter = filter;
            sub.auto_update_interval = interval;
            sub.user_agent = user_agent;
            sub.check()?;

            let (id, name) = (short_id(&sub.id), &sub.remarks);
            storage::add_subscription(sub.clone())?;
            say!("Subscription added: {} ({})", name, id);
            let update = subscription::update_subscription(&sub, Route::Direct)
                .await
                .map_err(|e| {
                    Fail::new(
                        "fetch_failed",
                        1,
                        format!(
                            "It was added, but its servers could not be fetched: {:#}",
                            e
                        ),
                        &format!("v2rayr sub update {}", id),
                    )
                })?;
            let count = update.servers;
            say!("{} servers. Connect with: v2rayr connect --fastest", count);
            output::result(json!({ "id": sub.id, "name": name, "servers": count }));
        }

        SubCommands::Rm { sub: query } => {
            let sub = storage::find_subscription(&query)?;
            let (general, stored) = (storage::load_config()?.general, storage::load_servers()?);
            let is_in_sub = |s: &ProfileItem| s.subscription_id.as_ref() == Some(&sub.id);
            let servers = stored.iter().filter(|s| is_in_sub(s)).cloned();
            refuse_in_use(&servers.collect::<Vec<_>>())?;
            storage::remove_subscription(&sub.id)?;
            let also = fallback::places(&general, &stored, is_in_sub);
            let also = also.map(|places| format!(", also {places}"));
            say!(
                "Subscription removed: {} (and its servers{})",
                sub.remarks,
                also.unwrap_or_default()
            );
            say_how_to_replace(&general, &stored, is_in_sub);
        }

        SubCommands::Set {
            sub: query,
            field,
            mut value,
        } => {
            if field == "id" {
                bail!("The id of a subscription cannot be changed");
            }
            let mut sub = storage::find_subscription(&query)?;
            if matches!(field.as_str(), "via" | "exit") && !value.is_empty() {
                value = storage::find_chain_server(&value, &sub.id)?;
            }
            fields::set(&mut sub, &field, &value)?;
            sub.check()?;
            storage::modify_subscription(&sub.id, |s| *s = sub.clone())?;
            say!("{} of '{}' updated", field, sub.remarks);
        }

        SubCommands::Update {
            sub: query,
            all,
            due,
            proxy,
        } => {
            let route = match (proxy, due) {
                (true, _) => Route::Proxy,
                (false, true) => Route::Automatic,
                (false, false) => Route::Direct,
            };
            let mut subs = match &query {
                Some(query) => vec![storage::find_subscription(query)?],
                None => storage::load_subscriptions()?,
            };
            if due {
                let now = chrono::Utc::now().timestamp();
                subs.retain(|s| s.is_due(now));
            } else if query.is_none() && !all {
                subs.retain(|s| s.enabled);
            }
            if subs.is_empty() {
                say!("No subscriptions to update");
                return Ok(());
            }

            let (mut failed, mut results) = (0, Vec::new());
            for sub in &subs {
                let result = subscription::update_subscription(sub, route).await;
                results.push(json!({
                    "id": sub.id,
                    "name": sub.remarks,
                    "servers": result.as_ref().ok().map(|update| update.servers),
                    "error": result.as_ref().err().map(|e| format!("{:#}", e)),
                }));
                match result {
                    Ok(update) => {
                        say!("Updated '{}': {} servers", sub.remarks, update.servers);
                        if let Some(warning) = update.warning() {
                            let hint = "Choose another one with: v2rayr fallback add <server>";
                            eprintln!("Warning: {}. {}", warning, hint);
                        }
                    }
                    Err(e) => {
                        failed += 1;
                        let text = format!("Failed to update '{}': {:#}", sub.remarks, e);
                        eprintln!("{}", output::clean(&text));
                    }
                }
            }
            output::result(json!(results));
            if failed > 0 {
                bail!(
                    "{} of {} subscriptions were not updated",
                    failed,
                    subs.len()
                );
            }
        }

        SubCommands::Show { sub: query } => {
            let s = storage::find_subscription(&query)?;
            say!("ID:           {}", s.id);
            say!("Remarks:      {}", s.remarks);
            say!("URL:          {}", s.url);
            say!("Enabled:      {}", s.enabled);
            say!("Servers:      {}", s.profile_count);
            say!(
                "Last Updated: {}",
                crate::utils::text::local_time(s.last_updated, "%Y-%m-%d %H:%M")
            );
            if let Some(usage) = &s.usage {
                say!("Quota:        {}", usage);
                say!(
                    "Traffic:      ↑ {}  ↓ {}",
                    format_bytes(usage.upload),
                    format_bytes(usage.download)
                );
            }
            if let Some(minutes) = s.auto_update_interval {
                say!("Auto-update:  every {} minutes", minutes);
            }
            if let Some(ref filter) = s.filter {
                say!("Filter:       {}", filter);
            }
            for url in &s.more_urls {
                say!("Also from:    {}", url);
            }
            if let Some(headers) = &s.headers {
                say!("Headers:      {}", headers);
            }
            let servers = storage::load_servers()?;
            for (title, id) in [("Through:     ", &s.via), ("Exit server: ", &s.exit)] {
                if let Some(id) = id {
                    let server = servers.iter().find(|s| s.id == *id);
                    say!(
                        "{} {}",
                        title,
                        server.map_or(format!("{} (deleted)", id), ProfileItem::label)
                    );
                }
            }
            if let Some(note) = &s.note {
                say!("Note:         {}", note);
            }
            output::result(serde_json::to_value(&s)?);
        }
    }

    Ok(())
}
