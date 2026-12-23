//! Turns entries of xray's geosite.dat / geoip.dat into sing-box rule-sets, so both cores
//! route identically and sing-box never has to download anything at startup.

use crate::utils::paths;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Writes the rule-set for `geosite:xx` or `geoip:xx` and returns its path.
pub fn rule_set_file(reference: &str) -> Result<PathBuf> {
    let (kind, name) = reference
        .split_once(':')
        .context("Expected geosite:<name> or geoip:<name>")?;
    let dat = paths::bin_dir().join(format!("{}.dat", kind));
    if !dat.exists() {
        bail!(
            "{} is missing. Download it with: v2rayr core update-geo",
            dat.display()
        );
    }

    let safe: String = name
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '!' | '@') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let dir = paths::config_dir().join("rule-sets");
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join(format!("{}-{}.json", kind, safe));
    if is_newer(&dest, &dat) {
        return Ok(dest);
    }

    let data = std::fs::read(&dat).with_context(|| format!("Failed to read {}", dat.display()))?;
    let rule = match kind {
        "geosite" => geosite_rule(&data, name)?,
        "geoip" => geoip_rule(&data, name)?,
        _ => bail!("Unknown rule type: {}", reference),
    };
    let body = json!({ "version": 3, "rules": [rule] });
    paths::write_atomic(&dest, serde_json::to_string(&body)?.as_bytes())?;
    Ok(dest)
}

/// Checks that `geosite:xx` or `geoip:xx` exists. Without geo files anything passes: they are
/// installed with the core.
pub fn check(reference: &str) -> Result<()> {
    let (kind, name) = match reference.trim_start_matches('!').split_once(':') {
        Some((kind @ ("geosite" | "geoip"), name)) => (kind, name.trim_start_matches('!')),
        _ => return Ok(()),
    };
    let Ok(data) = std::fs::read(paths::bin_dir().join(format!("{}.dat", kind))) else {
        return Ok(());
    };
    match kind {
        "geosite" => geosite_rule(&data, name),
        _ => geoip_rule(&data, name),
    }
    .map(|_| ())
}

fn is_newer(file: &Path, than: &Path) -> bool {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    matches!((modified(file), modified(than)), (Some(a), Some(b)) if a > b)
}

enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

/// Minimal protobuf reader: yields (field number, value).
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self.0.split_first()?;
            self.0 = rest;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(head)
    }
}

impl<'a> Iterator for Reader<'a> {
    type Item = (u64, Field<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.0.is_empty() {
            return None;
        }
        let key = self.varint()?;
        let field = match key & 7 {
            0 => Field::Varint(self.varint()?),
            1 => Field::Bytes(self.take(8)?),
            2 => {
                let len = usize::try_from(self.varint()?).ok()?;
                Field::Bytes(self.take(len)?)
            }
            5 => Field::Bytes(self.take(4)?),
            _ => return None,
        };
        Some((key >> 3, field))
    }
}

/// Finds the list entry whose country code (field 1) matches `code`.
fn find_entry<'a>(data: &'a [u8], code: &str) -> Option<&'a [u8]> {
    Reader(data).find_map(|(number, field)| match (number, field) {
        (1, Field::Bytes(entry)) => {
            let matches = Reader(entry).any(|(n, f)| {
                matches!(f, Field::Bytes(b) if n == 1 && b.eq_ignore_ascii_case(code.as_bytes()))
            });
            matches.then_some(entry)
        }
        _ => None,
    })
}

fn geosite_rule(data: &[u8], name: &str) -> Result<Value> {
    let (code, attribute) = match name.split_once('@') {
        Some((code, attribute)) => (code, Some(attribute)),
        None => (name, None),
    };
    let entry = find_entry(data, code)
        .with_context(|| format!("geosite:{} not found in geosite.dat", code))?;

    let (mut keyword, mut regex, mut suffix, mut full) = (vec![], vec![], vec![], vec![]);
    for (number, field) in Reader(entry) {
        let (2, Field::Bytes(domain)) = (number, field) else {
            continue;
        };
        let mut kind = 0;
        let mut value = "";
        let mut has_attribute = attribute.is_none();
        for (n, f) in Reader(domain) {
            match (n, f) {
                (1, Field::Varint(v)) => kind = v,
                (2, Field::Bytes(b)) => value = std::str::from_utf8(b).unwrap_or_default(),
                (3, Field::Bytes(attr)) => {
                    has_attribute |= Reader(attr).any(|(an, af)| {
                        matches!(af, Field::Bytes(b) if an == 1 && attribute.is_some_and(|a| b.eq_ignore_ascii_case(a.as_bytes())))
                    })
                }
                _ => {}
            }
        }
        if value.is_empty() || !has_attribute {
            continue;
        }
        match kind {
            0 => keyword.push(value),
            1 => regex.push(value),
            2 => suffix.push(value),
            _ => full.push(value),
        }
    }

    let mut rule = json!({});
    for (key, values) in [
        ("domain_keyword", keyword),
        ("domain_regex", regex),
        ("domain_suffix", suffix),
        ("domain", full),
    ] {
        if !values.is_empty() {
            rule[key] = json!(values);
        }
    }
    if rule == json!({}) {
        bail!("geosite:{} is empty", name);
    }
    Ok(rule)
}

fn geoip_rule(data: &[u8], name: &str) -> Result<Value> {
    let entry =
        find_entry(data, name).with_context(|| format!("geoip:{} not found in geoip.dat", name))?;
    let mut cidrs = Vec::new();
    for (number, field) in Reader(entry) {
        let (2, Field::Bytes(cidr)) = (number, field) else {
            continue;
        };
        let mut ip = None;
        let mut prefix = 0;
        for (n, f) in Reader(cidr) {
            match (n, f) {
                (1, Field::Bytes(b)) => {
                    ip = <[u8; 4]>::try_from(b)
                        .map(std::net::IpAddr::from)
                        .or_else(|_| <[u8; 16]>::try_from(b).map(std::net::IpAddr::from))
                        .ok()
                }
                (2, Field::Varint(v)) => prefix = v,
                _ => {}
            }
        }
        if let Some(ip) = ip {
            cidrs.push(format!("{}/{}", ip, prefix));
        }
    }
    if cidrs.is_empty() {
        bail!("geoip:{} is empty", name);
    }
    Ok(json!({ "ip_cidr": cidrs }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(fields: &[(u8, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (number, bytes) in fields {
            out.extend([number << 3 | 2, bytes.len() as u8]);
            out.extend(*bytes);
        }
        out
    }

    fn domain(kind: u8, value: &str, attribute: Option<&str>) -> Vec<u8> {
        let mut out = vec![1 << 3, kind];
        out.extend(message(&[(2, value.as_bytes())]));
        if let Some(a) = attribute {
            out.extend(message(&[(3, &message(&[(1, a.as_bytes())]))]));
        }
        out
    }

    #[test]
    fn reads_geosite_entries_and_attributes() {
        let entry = message(&[
            (1, b"TEST"),
            (2, &domain(2, "example.com", None)),
            (2, &domain(3, "ads.example.com", Some("ads"))),
        ]);
        let dat = message(&[(1, &message(&[(1, b"OTHER")])), (1, &entry)]);
        let rule = geosite_rule(&dat, "test").unwrap();
        assert_eq!(rule["domain_suffix"], json!(["example.com"]));
        assert_eq!(rule["domain"], json!(["ads.example.com"]));
        let ads = geosite_rule(&dat, "test@ads").unwrap();
        assert_eq!(ads, json!({ "domain": ["ads.example.com"] }));
        assert!(geosite_rule(&dat, "missing").is_err());
    }

    #[test]
    fn reads_geoip_entries_and_survives_truncation() {
        let mut cidr = message(&[(1, &[10, 0, 0, 0])]);
        cidr.extend([2 << 3, 8]);
        let dat = message(&[(1, &message(&[(1, b"XX"), (2, &cidr)]))]);
        assert_eq!(
            geoip_rule(&dat, "xx").unwrap(),
            json!({ "ip_cidr": ["10.0.0.0/8"] })
        );
        for len in 0..dat.len() {
            assert!(geoip_rule(&dat[..len], "xx").is_err());
        }
    }
}
