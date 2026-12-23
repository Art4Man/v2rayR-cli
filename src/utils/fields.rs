use anyhow::{bail, Result};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

/// Sets one field of a serializable struct from text, e.g. `inbound.socks_port` to `1080`.
/// The type comes from the field's current value; an empty value clears an optional field.
pub fn set<T: Serialize + DeserializeOwned>(item: &mut T, path: &str, value: &str) -> Result<()> {
    let base = serde_json::to_value(&*item)?;
    let pointer = format!("/{}", path.replace('.', "/"));
    let (parent, key) = pointer.rsplit_once('/').unwrap_or(("", path));
    if !base.pointer(parent).is_some_and(Value::is_object) {
        bail!("Unknown key: {}", path);
    }

    let list = || -> Value {
        let parts = value.split(',').map(str::trim);
        parts.filter(|s| !s.is_empty()).collect()
    };
    let candidates: Vec<Value> = match base.pointer(&pointer) {
        Some(Value::Object(_)) => bail!("{} is a section, not a value", path),
        Some(Value::Bool(_)) => value.parse().map(Value::Bool).into_iter().collect(),
        Some(Value::Array(_)) if value.is_empty() => vec![Value::Null, Value::Array(Vec::new())],
        Some(Value::Array(_)) => vec![list()],
        _ => {
            // Only an empty value clears a field, so text that fits nowhere must not become null
            let json = serde_json::from_str::<Value>(value).ok();
            let json = json.filter(|j| !j.is_null());
            let is_container = json.as_ref().is_some_and(|j| j.is_object() || j.is_array());
            let text = Value::from(value);
            let mut all: Vec<Value> = std::iter::once(text).chain(json).collect();
            if is_container {
                all.reverse();
            }
            if value.is_empty() {
                all.insert(0, Value::Null);
            }
            all.push(list());
            all
        }
    };

    for candidate in candidates {
        let clears = candidate.is_null();
        let mut changed = base.clone();
        if let Some(Value::Object(section)) = changed.pointer_mut(parent) {
            section.insert(key.to_string(), candidate);
        }
        let Ok(parsed) = serde_json::from_value::<T>(changed) else {
            continue;
        };
        // Unknown keys are ignored when reading, so they are missing after a round trip
        if clears || serde_json::to_value(&parsed)?.pointer(&pointer).is_some() {
            *item = parsed;
            return Ok(());
        }
    }
    if base.pointer(&pointer).is_some() {
        bail!("Invalid value for {}: '{}'", path, value);
    }
    bail!("Unknown key or invalid value: {} = '{}'", path, value)
}

/// Reads a field in the format `set` accepts; empty when it is not set.
pub fn get(item: &Value, path: &str) -> String {
    match item.pointer(&format!("/{}", path.replace('.', "/"))) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) if items.iter().all(Value::is_string) => items
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(","),
        Some(other) => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::app_config::AppConfig;
    use crate::models::profile::{ConfigType, CoreType, ProfileItem};
    use crate::models::routing::RoutingRule;

    #[test]
    fn sets_every_kind_of_field() {
        let mut config = AppConfig::default();
        set(&mut config, "inbound.socks_port", "1080").unwrap();
        set(&mut config, "general.tun_mode", "true").unwrap();
        set(&mut config, "inbound.dest_override", "http, quic").unwrap();
        set(&mut config, "core.default_core", "singbox").unwrap();
        set(&mut config, "core.xray_path", "/opt/xray").unwrap();
        assert_eq!(config.inbound.socks_port, 1080);
        assert!(config.general.tun_mode);
        assert_eq!(config.inbound.dest_override, ["http", "quic"]);
        assert_eq!(config.core.default_core, CoreType::Singbox);
        assert_eq!(config.core.xray_path.as_deref(), Some("/opt/xray"));
        let json = serde_json::to_value(&config).unwrap();
        assert_eq!(get(&json, "inbound.dest_override"), "http,quic");
        assert_eq!(get(&json, "inbound.socks_port"), "1080");
        assert_eq!(get(&json, "core.singbox_path"), "");
        set(&mut config, "core.xray_path", "").unwrap();
        assert_eq!(config.core.xray_path, None);

        for (key, value) in [
            ("inbound.socks_port", "70000"),
            ("general.tun_mode", "maybe"),
            ("core.default_core", "nope"),
            ("inbound.typo", "1"),
            ("inbound.typo", "hello"),
            ("inbound.typo", "null"),
            ("typo.socks_port", "1"),
            ("inbound", "1"),
        ] {
            assert!(set(&mut config, key, value).is_err(), "{key}={value}");
        }

        let mut server = ProfileItem::new(ConfigType::WireGuard, "h".into(), 1);
        set(&mut server, "wg_mtu", "1280").unwrap();
        set(&mut server, "password", "12345").unwrap();
        assert_eq!(server.wg_mtu, Some(1280));
        assert_eq!(server.password, "12345");
        set(&mut server, "core_override", "singbox").unwrap();
        assert!(set(&mut server, "core_override", "singbx").is_err());
        assert_eq!(server.core_override, Some(CoreType::Singbox));
        assert!(set(&mut server, "wg_mtu", "abc").is_err());

        let mut rule = RoutingRule::new("direct");
        set(&mut rule, "ip", "geoip:ir, 10.0.0.0/8").unwrap();
        set(&mut rule, "port", "443").unwrap();
        let ips = ["geoip:ir", "10.0.0.0/8"].map(String::from).to_vec();
        assert_eq!(rule.ip, Some(ips));
        assert_eq!(rule.port.as_deref(), Some("443"));
        set(&mut rule, "ip", "").unwrap();
        assert_eq!(rule.ip, None);
    }
}
