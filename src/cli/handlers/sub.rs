use crate::cli::app::SubCommands;
use crate::cli::output;
use crate::models::app_config::OutputFormat;
use crate::models::subscription::SubItem;
use crate::services::{storage, subscription};
use anyhow::{bail, Result};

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
        } => {
            let remarks = remarks.unwrap_or_else(|| url.clone());
            let mut sub = SubItem::new(url, remarks);
            sub.filter = filter;

            let id = sub.id.clone();
            let name = sub.remarks.clone();
            storage::add_subscription(sub)?;
            println!("Subscription added: {} ({})", name, &id[..8]);
            println!("Run 'v2rayr sub update {}' to fetch servers", &id[..8]);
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

        SubCommands::Update {
            sub: query,
            all,
            proxy,
        } => {
            let proxy_port = if proxy {
                let config = storage::load_config().unwrap_or_default();
                Some(config.inbound.socks_port)
            } else {
                None
            };

            if all || query.is_none() {
                let mut subs = storage::load_subscriptions()?;
                if subs.is_empty() {
                    println!("No subscriptions to update");
                    return Ok(());
                }
                for sub in &mut subs {
                    print!("Updating '{}'... ", sub.remarks);
                    match subscription::update_subscription(sub, proxy_port).await {
                        Ok(count) => println!("{} servers", count),
                        Err(e) => println!("failed: {}", e),
                    }
                }
                storage::save_subscriptions(&subs)?;
            } else {
                let query = query.unwrap();
                let mut subs = storage::load_subscriptions()?;
                let sub = subs
                    .iter_mut()
                    .find(|s| s.id == query || s.remarks == query || s.id.starts_with(&query))
                    .ok_or_else(|| anyhow::anyhow!("Subscription not found: {}", query))?;

                print!("Updating '{}'... ", sub.remarks);
                match subscription::update_subscription(sub, proxy_port).await {
                    Ok(count) => println!("{} servers", count),
                    Err(e) => println!("failed: {}", e),
                }
                storage::save_subscriptions(&subs)?;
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
                        s.last_updated
                            .map(|t| chrono::DateTime::from_timestamp(t, 0)
                                .map(|dt| dt.format("%Y-%m-%d %H:%M:%S UTC").to_string())
                                .unwrap_or_else(|| "-".to_string()))
                            .unwrap_or_else(|| "never".to_string())
                    );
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
