use crate::cli::app::SubCommands;
use crate::cli::output;
use crate::models::app_config::OutputFormat;
use crate::models::subscription::SubItem;
use crate::services::storage;
use crate::services::subscription::{self, Route};
use crate::utils::fields;
use crate::utils::text::{format_bytes, short_id};
use anyhow::{bail, Context, Result};

pub async fn handle(cmd: SubCommands, format: &OutputFormat) -> Result<()> {
    match cmd {
        SubCommands::List => {
            let subs = storage::load_subscriptions()?;
            if subs.is_empty() {
                println!("No subscriptions found. Add one with: v2rayr sub add <url>");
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
            validate(&sub)?;

            let (id, name) = (short_id(&sub.id), &sub.remarks);
            storage::add_subscription(sub.clone())?;
            println!("Subscription added: {} ({})", name, id);
            match subscription::update_subscription(&sub, Route::Direct).await {
                Ok(count) => println!("{} servers. Connect with: v2rayr connect <server>", count),
                Err(e) => eprintln!(
                    "Its servers could not be fetched: {:#}\nTry again with: v2rayr sub update {}",
                    e, id
                ),
            }
        }

        SubCommands::Rm { sub: query } => {
            let found = storage::find_subscription(&query)?;
            match found {
                Some(s) => {
                    storage::remove_subscription(&s.id)?;
                    println!("Subscription removed: {} (and its servers)", s.remarks);
                }
                None => bail!("Subscription not found: {}", query),
            }
        }

        SubCommands::Set {
            sub: query,
            field,
            value,
        } => {
            if field == "id" {
                bail!("The id of a subscription cannot be changed");
            }
            let mut sub = find(&query)?;
            fields::set(&mut sub, &field, &value)?;
            validate(&sub)?;
            storage::modify_subscription(&sub.id, |s| *s = sub.clone())?;
            println!("{} of '{}' updated", field, sub.remarks);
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
                Some(query) => vec![find(query)?],
                None => storage::load_subscriptions()?,
            };
            if due {
                let now = chrono::Utc::now().timestamp();
                subs.retain(|s| s.is_due(now));
            } else if query.is_none() && !all {
                subs.retain(|s| s.enabled);
            }
            if subs.is_empty() {
                println!("No subscriptions to update");
                return Ok(());
            }

            let mut failed = 0;
            for sub in &subs {
                match subscription::update_subscription(sub, route).await {
                    Ok(count) => println!("Updated '{}': {} servers", sub.remarks, count),
                    Err(e) => {
                        failed += 1;
                        eprintln!("Failed to update '{}': {:#}", sub.remarks, e);
                    }
                }
            }
            if failed > 0 {
                bail!(
                    "{} of {} subscriptions were not updated",
                    failed,
                    subs.len()
                );
            }
        }

        SubCommands::Show { sub: query } => {
            let found = storage::find_subscription(&query)?;
            match found {
                Some(s) => {
                    println!("ID:           {}", s.id);
                    println!("Remarks:      {}", s.remarks);
                    println!("URL:          {}", s.url);
                    println!("Enabled:      {}", s.enabled);
                    println!("Servers:      {}", s.profile_count);
                    println!(
                        "Last Updated: {}",
                        crate::utils::text::local_time(s.last_updated, "%Y-%m-%d %H:%M")
                    );
                    if let Some(usage) = &s.usage {
                        println!("Quota:        {}", usage);
                        println!(
                            "Traffic:      ↑ {}  ↓ {}",
                            format_bytes(usage.upload),
                            format_bytes(usage.download)
                        );
                    }
                    if let Some(minutes) = s.auto_update_interval {
                        println!("Auto-update:  every {} minutes", minutes);
                    }
                    if let Some(ref filter) = s.filter {
                        println!("Filter:       {}", filter);
                    }
                }
                None => bail!("Subscription not found: {}", query),
            }
        }
    }

    Ok(())
}

fn find(query: &str) -> Result<SubItem> {
    storage::find_subscription(query)?.with_context(|| format!("Subscription not found: {}", query))
}

fn validate(sub: &SubItem) -> Result<()> {
    let url = url::Url::parse(&sub.url).context("Invalid subscription URL")?;
    if !matches!(url.scheme(), "http" | "https") {
        bail!("The subscription URL must start with http:// or https://");
    }
    if let Some(filter) = &sub.filter {
        regex::Regex::new(filter).context("Invalid filter regex")?;
    }
    Ok(())
}
