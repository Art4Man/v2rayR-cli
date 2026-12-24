//! Changes to routing rulesets, shared by the CLI and the TUI.

use crate::core::{geodat, manager};
use crate::models::app_config::{DnsConfig, RoutingMode};
use crate::models::profile::ProfileItem;
use crate::models::routing::{RoutingRule, RoutingRuleset, OUTBOUNDS, SERVER};
use crate::services::storage;
use crate::utils::{http, text::truncate};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::Value;
use std::time::Duration;

/// Position of a ruleset given by id or name.
pub fn position(rulesets: &[RoutingRuleset], query: &str) -> Result<usize> {
    rulesets
        .iter()
        .position(|r| r.id == query || r.remarks == query)
        .with_context(|| {
            let ids: Vec<&str> = rulesets.iter().map(|r| r.id.as_str()).collect();
            format!(
                "Ruleset not found: {}. Available: {}",
                query,
                ids.join(", ")
            )
        })
}

/// Loads a ruleset by id or name, or the active one.
pub fn load(query: Option<&str>) -> Result<RoutingRuleset> {
    let mut rulesets = storage::load_routing_rulesets()?;
    let index = match query {
        Some(query) => position(&rulesets, query)?,
        None => position(&rulesets, &storage::load_config()?.routing.active_ruleset)?,
    };
    Ok(rulesets.swap_remove(index))
}

/// Resolver for the sites a regional ruleset sends directly, found by the countries in it.
fn regional_dns(ruleset: &RoutingRuleset) -> Option<&'static str> {
    let direct = |r: &&RoutingRule| r.enabled && r.outbound_tag == "direct";
    let conditions = ruleset
        .rules
        .iter()
        .filter(direct)
        .flat_map(|r| r.domain.iter().chain(&r.ip).flatten());
    conditions
        .filter_map(|c| c.split_once(':'))
        .find_map(|(_, name)| match name.rsplit('-').next() {
            Some("cn") => Some("223.5.5.5"),
            // Plain DNS to foreign resolvers is intercepted, the public ones inside the country
            // restrict access. The provider's resolver also works while Iran is cut off.
            Some("ir") => Some("localhost"),
            // Yandex: inside the country, so not redirected like 8.8.8.8 and 1.1.1.1 are
            Some("ru") => Some("77.88.8.8"),
            _ => None,
        })
}

/// Makes a ruleset the active one. Direct DNS follows it unless the user chose another
/// server. Returns the ruleset and the new direct DNS server if it changed.
pub fn activate(query: &str) -> Result<(RoutingRuleset, Option<&'static str>)> {
    let mut rulesets = storage::load_routing_rulesets()?;
    let index = position(&rulesets, query)?;
    let dns = storage::modify_config(|config| {
        let old = rulesets
            .iter()
            .find(|r| r.id == config.routing.active_ruleset);
        let unchanged = config.dns.direct_dns == DnsConfig::default().direct_dns
            || old.and_then(regional_dns) == Some(config.dns.direct_dns.as_str());
        let new =
            regional_dns(&rulesets[index]).filter(|dns| unchanged && *dns != config.dns.direct_dns);
        if let Some(dns) = new {
            config.dns.direct_dns = dns.to_string();
        }
        config.routing.active_ruleset = rulesets[index].id.clone();
        config.routing.routing_mode = RoutingMode::Rule;
        Ok(new)
    })?;
    Ok((rulesets.swap_remove(index), dns))
}

fn check_name(rulesets: &[RoutingRuleset], name: &str) -> Result<()> {
    ensure!(!name.is_empty(), "A route needs a name");
    if rulesets.iter().any(|r| r.id == name || r.remarks == name) {
        bail!("There is already a route '{}'", name);
    }
    Ok(())
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Creates a ruleset with the settings made by `change`, empty or as a copy of `copy_from`.
pub fn create(
    name: &str,
    copy_from: Option<&str>,
    change: impl FnOnce(&mut RoutingRuleset) -> Result<()>,
) -> Result<RoutingRuleset> {
    storage::modify_routing_rulesets(|rulesets| {
        let mut ruleset = match copy_from {
            Some(query) => rulesets[position(rulesets, query)?].clone(),
            None => RoutingRuleset::new(""),
        };
        ruleset.id = new_id();
        ruleset.remarks = name.to_string();
        change(&mut ruleset)?;
        ruleset.remarks = ruleset.remarks.trim().to_string();
        check_name(rulesets, &ruleset.remarks)?;
        ruleset.validate()?;
        rulesets.push(ruleset.clone());
        Ok(ruleset)
    })
}

/// Changes the name or the settings of a ruleset. Returns it as it was before.
pub fn edit(
    query: &str,
    change: impl FnOnce(&mut RoutingRuleset) -> Result<()>,
) -> Result<RoutingRuleset> {
    storage::modify_routing_rulesets(|rulesets| {
        let index = position(rulesets, query)?;
        let mut ruleset = rulesets[index].clone();
        change(&mut ruleset)?;
        ruleset.remarks = ruleset.remarks.trim().to_string();
        if rulesets[index].remarks != ruleset.remarks {
            check_name(rulesets, &ruleset.remarks)?;
        }
        ruleset.validate()?;
        Ok(std::mem::replace(&mut rulesets[index], ruleset))
    })
}

pub fn is_preset(id: &str) -> bool {
    RoutingRuleset::presets().iter().any(|p| p.id == id)
}

/// Deletes a ruleset and returns it. A preset comes back as it was shipped, because loading
/// adds the missing ones.
pub fn delete(query: &str) -> Result<RoutingRuleset> {
    storage::modify_routing_rulesets(|rulesets| {
        let index = position(rulesets, query)?;
        if rulesets[index].id == storage::load_config()?.routing.active_ruleset {
            bail!("The active route cannot be deleted. Choose another one first");
        }
        let deleted = rulesets.remove(index);
        if let Some(preset) = RoutingRuleset::presets()
            .into_iter()
            .find(|p| p.id == deleted.id)
        {
            rulesets.insert(index, preset);
        }
        Ok(deleted)
    })
}

/// Changes a ruleset given by id or name.
pub fn modify<R>(query: &str, change: impl FnOnce(&mut RoutingRuleset) -> Result<R>) -> Result<R> {
    storage::modify_routing_rulesets(|rulesets| {
        let index = position(rulesets, query)?;
        change(&mut rulesets[index])
    })
}

/// The outbound tag for what the user typed: `proxy`, `direct`, `block`, or a server or group.
pub fn outbound(text: &str) -> Result<String> {
    let text = text.trim();
    if OUTBOUNDS.contains(&text) {
        return Ok(text.to_string());
    }
    let server = storage::find_server(text.strip_prefix(SERVER).unwrap_or(text));
    let server = server.with_context(|| {
        format!(
            "Send traffic to a server or group, or to one of: {}",
            OUTBOUNDS.join(", ")
        )
    })?;
    Ok(format!("{}{}", SERVER, server.id))
}

/// How to call an outbound tag. Servers have their name instead of the id.
pub fn outbound_name(tag: &str, servers: &[ProfileItem]) -> String {
    let Some(id) = tag.strip_prefix(SERVER) else {
        return tag.to_string();
    };
    let server = servers.iter().find(|s| s.id == id);
    server.map_or("(deleted server)".to_string(), ProfileItem::label)
}

/// The other direction for rules from elsewhere, which name a server.
fn outbound_by_name(name: &str, servers: &[ProfileItem]) -> Result<String> {
    if OUTBOUNDS.contains(&name) {
        return Ok(name.to_string());
    }
    let id = name.strip_prefix(SERVER);
    let is_meant = |s: &&ProfileItem| s.remarks == name || Some(s.id.as_str()) == id;
    let mut found = servers.iter().filter(is_meant);
    match (found.next(), found.next()) {
        (Some(server), None) => Ok(format!("{}{}", SERVER, server.id)),
        (None, _) => bail!("there is no server '{}'", name),
        _ => bail!("several servers are called '{}'", name),
    }
}

/// A route for other computers, where servers have other ids.
pub fn portable(mut ruleset: RoutingRuleset) -> Result<RoutingRuleset> {
    let servers = storage::load_servers()?;
    let tags = ruleset.rules.iter_mut().map(|r| &mut r.outbound_tag);
    for tag in tags.chain(std::iter::once(&mut ruleset.final_outbound)) {
        *tag = outbound_name(tag, &servers);
    }
    Ok(ruleset)
}

/// Everything that can be known about a rule before a core loads it.
pub fn check_rule(rule: &RoutingRule) -> Result<()> {
    rule.validate()?;
    let conditions = rule.domain.iter().chain(&rule.ip).flatten();
    conditions.map(String::as_str).try_for_each(geodat::check)
}

// --- Import ---

#[derive(Debug)]
pub struct Import {
    pub ruleset: RoutingRuleset,
    /// Whether it says what happens to traffic without a rule
    has_final: bool,
    /// What could not be taken over
    pub warnings: Vec<String>,
}

/// Fetches a ruleset, through the proxy while connected.
pub async fn download(url: &str) -> Result<String> {
    let client = http::client(manager::socks_port())?
        .timeout(Duration::from_secs(60))
        .build()?;
    let response = client.get(url).send().await?.error_for_status()?;
    Ok(response.text().await?)
}

/// Adds the rulesets in `text` under new ids. `name` is used where the text has none.
/// `url` is where the text comes from.
pub fn import(text: &str, name: &str, url: Option<&str>) -> Result<Vec<Import>> {
    let mut imports = parse(text, name, &storage::load_servers()?, check_rule)?;
    if let ([import], Some(url)) = (&mut imports[..], url) {
        import.ruleset.url = Some(url.to_string());
    }
    storage::modify_routing_rulesets(|rulesets| {
        for Import { ruleset, .. } in &mut imports {
            let name = ruleset.remarks.clone();
            for n in 2.. {
                if check_name(rulesets, &ruleset.remarks).is_ok() {
                    break;
                }
                ruleset.remarks = format!("{} ({})", name, n);
            }
            rulesets.push(ruleset.clone());
        }
        Ok(())
    })?;
    Ok(imports)
}

/// Changes the place of a ruleset in the list. `to` gets its index and the last index.
pub fn move_to(query: &str, to: impl FnOnce(usize, usize) -> usize) -> Result<usize> {
    let id = load(Some(query))?.id;
    storage::modify_routing_rulesets(|rulesets| {
        let from = rulesets.iter().position(|r| r.id == id);
        let from = from.context("The ruleset is gone")?;
        let last = rulesets.len() - 1;
        let to = to(from, last).min(last);
        let ruleset = rulesets.remove(from);
        rulesets.insert(to, ruleset);
        Ok(to)
    })
}

/// Puts the rules in `text` into a ruleset, in place of its own or behind them.
pub fn import_into(query: &str, text: &str, append: bool) -> Result<Import> {
    let imports = parse(text, "", &storage::load_servers()?, check_rule)?;
    let [mut import] = <[Import; 1]>::try_from(imports)
        .map_err(|all| anyhow!("There are {} rulesets in it, not one", all.len()))?;
    import.ruleset = modify(query, |ruleset| {
        if !append {
            ruleset.rules.clear();
        }
        ruleset.rules.append(&mut import.ruleset.rules);
        if import.has_final {
            ruleset.final_outbound = import.ruleset.final_outbound.clone();
        }
        Ok(ruleset.clone())
    })?;
    Ok(import)
}

/// Replaces the rules with those at the address of the ruleset.
pub async fn update(query: &str) -> Result<Import> {
    let ruleset = load(Some(query))?;
    let url = ruleset
        .url
        .with_context(|| format!("'{}' has no update address", ruleset.remarks))?;
    let text = download(&url).await;
    import_into(
        &ruleset.id,
        &text.context("The rules were not downloaded")?,
        false,
    )
}

type Fields = std::collections::BTreeMap<String, Value>;

/// The set fields of an object. v2rayN and people who write rulesets by hand do not agree on
/// upper and lower case, and our own files use underscores.
fn fields(value: &Value) -> Option<Fields> {
    let is_set =
        |v: &Value| !matches!(v.as_str(), Some("")) && !v.is_null() && *v != Value::Array(vec![]);
    let fields = value.as_object()?.iter().filter(|(_, v)| is_set(v));
    Some(
        fields
            .map(|(key, v)| (key.to_lowercase().replace('_', ""), v.clone()))
            .collect(),
    )
}

/// Reads our own export, a v2rayN rule list, or v2rayN routing settings with a rule list.
fn parse(
    text: &str,
    name: &str,
    servers: &[ProfileItem],
    check: impl Fn(&RoutingRule) -> Result<()>,
) -> Result<Vec<Import>> {
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .context("This is not a ruleset in JSON format")?;
    let has_rules =
        |v: &Value| fields(v).is_some_and(|f| f.contains_key("rules") || f.contains_key("ruleset"));
    let sets = match &value {
        Value::Array(items) if items.iter().any(has_rules) => items.clone(),
        Value::Array(_) => vec![serde_json::json!({ "rules": value })],
        _ => vec![value],
    };
    sets.iter()
        .map(|set| parse_ruleset(set, name, servers, &check))
        .collect()
}

fn parse_ruleset(
    value: &Value,
    name: &str,
    servers: &[ProfileItem],
    check: &impl Fn(&RoutingRule) -> Result<()>,
) -> Result<Import> {
    let mut fields = fields(value).context("Expected a ruleset or a list of rules")?;
    let mut text = |key: &str| Some(fields.remove(key)?.as_str()?.to_string());
    let (remarks, strategy) = (text("remarks"), text("domainstrategy"));
    let url = text("url");
    let last = text("finaloutboundtag").or_else(|| text("finaloutbound"));
    let rules = match fields.remove("rules").or(fields.remove("ruleset")) {
        // v2rayN stores the list as text inside its routing settings
        Some(Value::String(text)) => serde_json::from_str(&text)?,
        Some(rules) => rules,
        None => Value::Null,
    };
    let rules = rules.as_array().filter(|r| !r.is_empty());
    let rules = rules.context("There are no rules in it")?;

    let mut warnings = Vec::new();
    let mut ruleset = RoutingRuleset {
        id: new_id(),
        ..RoutingRuleset::new(remarks.as_deref().unwrap_or(name))
    };
    let mut has_final = last.is_some();
    if let Some(tag) = last {
        match outbound_by_name(&tag, servers) {
            Ok(tag) => ruleset.final_outbound = tag,
            Err(e) => warnings.push(format!(
                "Everything without a rule goes to '{}' there. Here it goes through the connected server: {}",
                tag, e
            )),
        }
    }
    ruleset.url = url;
    if ruleset.validate().is_err() {
        ruleset.url = None;
    }
    if let Some(strategy) = strategy {
        ruleset.domain_strategy = Some(strategy);
        if let Err(e) = ruleset.validate() {
            warnings.push(format!("{:#}. The general setting is used", e));
            ruleset.domain_strategy = None;
        }
    }
    let mut parsed = Vec::new();
    let mut read = Vec::new();
    for (i, value) in rules.iter().enumerate() {
        let (rule, problems) =
            parse_rule(value, servers).with_context(|| format!("Rule {} is not a rule", i))?;
        let is_ours = value.get("outbound_tag").is_some();
        if is_ours || rule.domain.is_none() || rule.ip.is_none() {
            read.push((rule, problems));
            continue;
        }
        warnings.push(format!(
            "Rule '{}' has sites and addresses. It became two rules, so that one of both is enough, as in v2rayN 7",
            rule.remarks.as_deref().unwrap_or_default()
        ));
        read.extend(split(rule).map(|rule| (rule, problems.clone())));
    }
    for (i, (mut rule, mut problems)) in read.into_iter().enumerate() {
        if problems.is_empty() && rule.enabled {
            problems.extend(check(&rule).err().map(|e| format!("{:#}", e)));
        }
        if !problems.is_empty() {
            rule.enabled = false;
            let problems = problems.join(", ");
            let name = rule.remarks.unwrap_or_default();
            let quoted = match name.is_empty() {
                true => String::new(),
                false => format!(" '{}'", name),
            };
            warnings.push(format!("Rule {}{} is turned off: {}", i, quoted, problems));
            let name = format!("{} (not usable: {})", name, truncate(&problems, 80));
            rule.remarks = Some(name.trim().to_string());
        }
        parsed.push(rule);
    }
    // Older lists of v2rayN end with a rule for everything
    let last = parsed
        .iter()
        .position(|r| r.enabled && r.matches_everything());
    if let Some(index) = last {
        ruleset.final_outbound = parsed[index].outbound_tag.clone();
        has_final = true;
        let mut i = 0;
        parsed.retain(|rule| {
            i += 1;
            i <= index || !rule.is_for_routing()
        });
    }
    ruleset.rules = parsed;
    Ok(Import {
        ruleset,
        has_final,
        warnings,
    })
}

fn split(rule: RoutingRule) -> [RoutingRule; 2] {
    let sites = RoutingRule {
        ip: None,
        ..rule.clone()
    };
    let addresses = RoutingRule {
        domain: None,
        ..rule
    };
    [sites, addresses]
}

fn without_star(domain: &str) -> String {
    match domain.strip_prefix("*.") {
        Some(rest) => format!("domain:{}", rest),
        None => domain.to_string(),
    }
}

/// Reads one rule and lists what is lost. Leaving out a condition would send more traffic
/// this way than its author wanted, so the caller turns such a rule off.
fn parse_rule(value: &Value, servers: &[ProfileItem]) -> Result<(RoutingRule, Vec<String>)> {
    let list = |v: &Value| -> Option<Vec<String>> {
        let items = v.as_array()?.iter();
        items
            .map(|i| Some(i.as_str()?.trim().to_string()))
            .filter(|i| i.as_deref() != Some(""))
            .collect()
    };
    let mut rule = RoutingRule::new("proxy");
    let mut problems = Vec::new();
    for (key, value) in fields(value).context("Expected an object")? {
        let text = match &value {
            Value::Number(number) => Some(number.to_string()),
            other => other.as_str().map(str::to_string),
        };
        let known = match key.as_str() {
            "id" => true,
            "type" => text.as_deref() == Some("field"),
            "remarks" => {
                rule.remarks = text;
                true
            }
            "enabled" => {
                rule.enabled = value.as_bool().unwrap_or(true);
                value.is_boolean()
            }
            "outboundtag" => match text {
                Some(name) => {
                    match outbound_by_name(&name, servers) {
                        Ok(tag) => rule.outbound_tag = tag,
                        Err(e) => problems.push(e.to_string()),
                    }
                    true
                }
                None => false,
            },
            "domain" => {
                // v2rayN: `#` starts a comment, and <COMMA> stands for a comma in a regexp
                rule.domain = list(&value).map(|domains| {
                    let used = domains.iter().filter(|d| !d.starts_with('#'));
                    used.map(|d| without_star(&d.replace("<COMMA>", ",")))
                        .collect()
                });
                rule.domain.is_some()
            }
            "ip" => {
                rule.ip = list(&value);
                rule.ip.is_some()
            }
            "protocol" => {
                rule.protocol = list(&value);
                rule.protocol.is_some()
            }
            "port" => {
                rule.port = text;
                rule.port.is_some()
            }
            "network" => {
                rule.network = text;
                rule.network.is_some()
            }
            "process" => {
                rule.process = list(&value);
                rule.process.is_some()
            }
            "inbound" => {
                rule.inbound = list(&value);
                rule.inbound.is_some()
            }
            // v2rayN has one port for SOCKS and HTTP, and calls it socks
            "inboundtag" if value == serde_json::json!(["socks"]) => {
                rule.inbound = Some(vec!["socks".to_string(), "http".to_string()]);
                true
            }
            "usefor" => {
                rule.use_for = text;
                rule.use_for.is_some()
            }
            "ruletype" => {
                let uses = [
                    ("0", "ALL", None),
                    ("1", "Routing", Some("routing")),
                    ("2", "DNS", Some("dns")),
                ];
                let text = text.as_deref().unwrap_or_default();
                let found = uses
                    .iter()
                    .find(|(number, name, _)| [number, name].contains(&&text));
                rule.use_for = found.and_then(|(_, _, value)| value.map(str::to_string));
                found.is_some()
            }
            _ => false,
        };
        if !known {
            problems.push(format!("{} {} is not supported", key, value));
        }
    }
    if problems.is_empty() && !rule.has_condition() {
        // To v2rayN this is the rule for everything else
        rule.network = Some("tcp,udp".to_string());
    }
    Ok((rule, problems))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::profile::ConfigType;

    fn parse_one(text: &str) -> Import {
        let mut imports = parse(text, "x", &[], RoutingRule::validate).unwrap();
        assert_eq!(imports.len(), 1);
        imports.remove(0)
    }

    #[test]
    fn own_export_survives() {
        for preset in RoutingRuleset::presets() {
            let import = parse_one(&serde_json::to_string(&preset).unwrap());
            assert_eq!(import.ruleset.rules, preset.rules);
            assert_eq!(import.ruleset.remarks, preset.remarks);
            assert_ne!(import.ruleset.id, preset.id);
            assert!(import.warnings.is_empty());
        }
        let all = serde_json::to_string(&RoutingRuleset::presets()).unwrap();
        assert_eq!(
            parse(&all, "x", &[], RoutingRule::validate).unwrap().len(),
            4
        );
    }

    #[test]
    fn v2rayn_rules_are_kept_or_turned_off_never_widened() {
        let import = parse_one(
            r##"[
            {"Id":"1","Port":"443","Network":"udp","OutboundTag":"block","Remarks":"udp443","RuleType":null},
            {"outboundTag":"direct","domain":["#note","regexp:^a{1<COMMA>2}$"],"enabled":true},
            {"outboundTag":"direct","ip":["geoip:ir"],"enabled":false},
            {"outboundTag":"direct","process":["xray/"],"domain":["domain:a.com"],"remarks":"p"},
            {"outboundTag":"proxy","inboundTag":["socks2"],"port":"80"},
            {"outboundTag":"My server","domain":["domain:a.com"]},
            {"outboundTag":"direct","domain":["domain:a.com"],"ruleType":2},
            {"outboundTag":"direct","domain":["#only a note"]},
            {"port":"1-99999"},
            {"outboundTag":"direct","inboundTag":["socks"],"process":["curl"]},
            {"outboundtag":"direct","inboundTag":[],"process":null},
            {"outboundTag":"block","port":"1"}
        ]"##,
        );
        let rules = &import.ruleset.rules;
        let enabled: Vec<bool> = rules.iter().map(|r| r.enabled).collect();
        let expected = [
            true, true, false, false, false, false, true, false, false, true,
        ];
        assert_eq!(enabled, expected);
        assert_eq!(rules[6].use_for.as_deref(), Some("dns"));
        assert_eq!(import.warnings.len(), 5, "{:?}", import.warnings);
        assert_eq!(rules[0].remarks.as_deref(), Some("udp443"));
        assert_eq!(rules[1].domain, Some(vec!["regexp:^a{1,2}$".to_string()]));
        assert_eq!(rules[2].remarks, None);
        assert!(import.warnings[0].contains("xray/"));
        assert!(rules[3].remarks.as_ref().unwrap().contains("xray/"));
        assert_eq!(rules[9].summary(), "program:curl from:socks,http");
        assert_eq!(rules.len(), 10);
        assert_eq!(import.ruleset.final_outbound, "direct");
    }

    #[test]
    fn servers_are_found_by_name() {
        let server = |name: &str| {
            let mut server = ProfileItem::new(ConfigType::VLESS, "h".into(), 1);
            server.remarks = name.to_string();
            server
        };
        let servers = [server("DE"), server("US"), server("US")];
        let text = r#"{"finalOutboundTag":"DE","rules":[
            {"outboundTag":"DE","port":"1"},{"outboundTag":"US","port":"2"}]}"#;
        let import = parse(text, "x", &servers, RoutingRule::validate).unwrap();
        let ruleset = &import[0].ruleset;
        let german = format!("{}{}", SERVER, servers[0].id);
        assert_eq!(ruleset.final_outbound, german);
        assert_eq!(ruleset.rules[0].outbound_tag, german);
        assert_eq!(outbound_name(&german, &servers), "DE");
        assert!(ruleset.rules[0].enabled && !ruleset.rules[1].enabled);
        assert_eq!(import[0].warnings.len(), 1);
    }

    #[test]
    fn v2rayn_routing_settings() {
        let import = parse_one(
            r#"{"Remarks":"RU","DomainStrategy":"IPOnDemand","FinalOutboundTag":"direct",
            "RuleSet":"[{\"outboundTag\":\"proxy\",\"domain\":[\"geosite:google\"]}]"}"#,
        );
        assert_eq!(import.ruleset.remarks, "RU");
        assert!(import.warnings.is_empty());
        assert_eq!(import.ruleset.final_outbound, "direct");
        let strategy = import.ruleset.domain_strategy.as_deref();
        assert_eq!(strategy, Some("IPOnDemand"));
        let again = parse_one(&serde_json::to_string(&import.ruleset).unwrap());
        assert_eq!(again.ruleset.final_outbound, "direct");
        assert_eq!(again.ruleset.domain_strategy.as_deref(), strategy);
        for text in ["{}", "[]", "[1]", "nope", r#"{"rules":"x"}"#] {
            assert!(
                parse(text, "x", &[], RoutingRule::validate).is_err(),
                "{text}"
            );
        }
    }

    #[test]
    fn v2rayn_rules_mean_the_same_here() {
        let text = r#"[{"outboundTag":"direct","remarks":"Iran","domain":["domain:ir","*.bmn.ir",""],
            "ip":["geoip:ir"]}]"#;
        let import = parse_one(text);
        let [sites, addresses] = import.ruleset.rules.as_slice() else {
            panic!("{:?}", import.ruleset.rules)
        };
        let expected = ["domain:ir", "domain:bmn.ir"].map(str::to_string);
        assert_eq!(sites.domain.as_deref(), Some(&expected[..]));
        assert_eq!((&sites.ip, &addresses.domain), (&None, &None));
        assert!(sites.enabled && addresses.enabled);
        assert_eq!(import.warnings.len(), 1);
        let ours = parse_one(&text.replace("outboundTag", "outbound_tag"));
        assert_eq!(ours.ruleset.rules.len(), 1);
    }

    #[test]
    fn regional_dns_follows_the_direct_rules() {
        let [china, iran, russia, global] = RoutingRuleset::presets();
        assert_eq!(regional_dns(&china), Some("223.5.5.5"));
        assert_eq!(regional_dns(&iran), Some("localhost"));
        assert_eq!(regional_dns(&russia), Some("77.88.8.8"));
        assert_eq!(regional_dns(&global), None);
    }
}
