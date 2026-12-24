use crate::utils::text::{format_bytes, local_time};
use anyhow::{bail, Context, Result};
use reqwest::header::{HeaderMap, HeaderName, USER_AGENT};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubItem {
    pub id: String,
    pub remarks: String,
    pub url: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Minutes between automatic updates; never updated automatically when unset.
    pub auto_update_interval: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_updated: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    /// Further addresses whose servers belong to this subscription
    #[serde(default)]
    pub more_urls: Vec<String>,
    /// JSON object with HTTP headers for the requests, e.g. `{"X-HWID": "my-device"}`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<String>,
    /// Id of a server that all servers without one of their own are dialed through
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// Id of a server that is dialed through the servers of this subscription
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default)]
    pub profile_count: usize,
    /// What the provider said about the account in the last update
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// Limits the user was already told about
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warned: Vec<Limit>,
}

/// Bytes used and allowed, and the end of the subscription in Unix seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub upload: u64,
    pub download: u64,
    /// 0 when unlimited or unknown
    pub total: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expire: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Limit {
    Quota,
    Expiry,
}

const WARN_AT_PERCENT: u64 = 90;
const WARN_SECONDS_BEFORE: i64 = 3 * 86400;

impl Usage {
    /// Reads a `subscription-userinfo` header, e.g. `upload=1; download=2; total=3; expire=4`.
    /// Values that make no sense are treated as missing.
    pub fn parse(header: &str) -> Option<Self> {
        let value = |wanted: &str| {
            let (_, value) = header
                .split(';')
                .filter_map(|part| part.split_once('='))
                .find(|(key, _)| key.trim().eq_ignore_ascii_case(wanted))?;
            // Some panels write fractions or exponents
            let value = value.trim().parse::<f64>().ok()?;
            (value.is_finite() && value >= 0.0).then_some(value as u64)
        };
        let (upload, download, total) = (value("upload"), value("download"), value("total"));
        let expire = value("expire")
            .and_then(|t| i64::try_from(t).ok())
            .filter(|t| *t > 0 && chrono::DateTime::from_timestamp(*t, 0).is_some());
        if [upload, download, total].iter().all(Option::is_none) && expire.is_none() {
            return None;
        }
        Some(Self {
            upload: upload.unwrap_or(0),
            download: download.unwrap_or(0),
            total: total.unwrap_or(0),
            expire,
        })
    }

    fn used(&self) -> u64 {
        self.upload.saturating_add(self.download)
    }

    fn percent(&self) -> Option<u64> {
        let percent = u128::from(self.used()) * 100 / u128::from(self.total.max(1));
        (self.total > 0).then(|| u64::try_from(percent).unwrap_or(u64::MAX))
    }

    /// The limits that are nearly reached, or already passed.
    pub fn near_limits(&self, now: i64) -> Vec<Limit> {
        let quota = self.percent().is_some_and(|p| p >= WARN_AT_PERCENT);
        let expiry = self
            .expire
            .is_some_and(|t| t.saturating_sub(now) <= WARN_SECONDS_BEFORE);
        let mut limits = Vec::new();
        limits.extend(quota.then_some(Limit::Quota));
        limits.extend(expiry.then_some(Limit::Expiry));
        limits
    }
}

/// `80% of 100.0 GB used, until 2027-01-31`
impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.percent() {
            Some(percent) => write!(f, "{}% of {} used", percent, format_bytes(self.total))?,
            None => write!(f, "{} used", format_bytes(self.used()))?,
        }
        match self.expire {
            Some(_) => write!(f, ", until {}", local_time(self.expire, "%Y-%m-%d")),
            None => Ok(()),
        }
    }
}

fn default_true() -> bool {
    true
}

impl SubItem {
    pub fn new(url: String, remarks: String) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            remarks,
            url,
            enabled: true,
            user_agent: None,
            auto_update_interval: None,
            last_updated: None,
            filter: None,
            more_urls: Vec::new(),
            headers: None,
            via: None,
            exit: None,
            note: None,
            profile_count: 0,
            usage: None,
            warned: Vec::new(),
        }
    }

    /// Everything that would make an update fail for sure.
    pub fn check(&self) -> Result<()> {
        for address in self.addresses() {
            let url = url::Url::parse(address)
                .with_context(|| format!("Invalid subscription URL '{}'", address))?;
            if !matches!(url.scheme(), "http" | "https") {
                bail!("The subscription URL must start with http:// or https://");
            }
        }
        if let Some(filter) = &self.filter {
            regex::Regex::new(filter).context("Invalid filter regex")?;
        }
        self.request_headers().map(|_| ())
    }

    pub fn addresses(&self) -> impl Iterator<Item = &str> {
        std::iter::once(&self.url)
            .chain(&self.more_urls)
            .map(|url| url.trim())
    }

    /// The headers of the update requests, including the user agent.
    pub fn request_headers(&self) -> Result<HeaderMap> {
        let mut headers = HeaderMap::new();
        if let Some(agent) = self.user_agent.as_deref().filter(|a| !a.is_empty()) {
            headers.insert(USER_AGENT, agent.parse().context("Invalid user agent")?);
        }
        let Some(json) = self.headers.as_deref().filter(|h| !h.trim().is_empty()) else {
            return Ok(headers);
        };
        let custom: HashMap<String, String> = serde_json::from_str(json).context(
            "The headers must be a JSON object with texts, like {\"X-HWID\": \"my-device\"}",
        )?;
        for (name, value) in custom {
            let key = HeaderName::try_from(&name)
                .with_context(|| format!("Invalid header name '{}'", name))?;
            let value = value
                .parse()
                .with_context(|| format!("Invalid value for the header '{}'", name))?;
            headers.insert(key, value);
        }
        Ok(headers)
    }

    /// Whether the automatic update interval has passed.
    pub fn is_due(&self, now: i64) -> bool {
        let Some(minutes) = self.auto_update_interval.filter(|m| *m > 0) else {
            return false;
        };
        let next = self
            .last_updated
            .map_or(0, |t| t.saturating_add_unsigned(minutes.saturating_mul(60)));
        self.enabled && now >= next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_addresses_and_headers_are_refused() {
        let mut sub = SubItem::new("https://a/sub".into(), "a".into());
        sub.user_agent = Some("v2rayN".into());
        assert_eq!(sub.request_headers().unwrap()["user-agent"], "v2rayN");
        sub.headers = Some(r#"{"X-HWID": "1", "User-Agent": "mine"}"#.into());
        let headers = sub.request_headers().unwrap();
        assert_eq!(
            (&headers["x-hwid"], headers.len()),
            (&"1".parse().unwrap(), 2)
        );
        assert_eq!(headers["user-agent"], "mine");
        for bad in [
            "X-HWID: 1",
            r#"{"a b": "1"}"#,
            r#"{"a": 1}"#,
            r#"{"a": "1\n2"}"#,
        ] {
            sub.headers = Some(bad.into());
            assert!(sub.check().is_err(), "{bad}");
        }
        sub.headers = None;
        sub.more_urls = vec!["http://b/sub".into()];
        sub.check().unwrap();
        sub.more_urls.push("ftp://c".into());
        assert!(sub.check().is_err());
    }

    #[test]
    fn reads_usage_headers() {
        let usage = Usage::parse("upload=10; download=80;total=100; expire=2000000000").unwrap();
        assert_eq!((usage.upload, usage.download, usage.total), (10, 80, 100));
        assert_eq!(usage.expire, Some(2_000_000_000));
        assert!(usage
            .to_string()
            .starts_with("90% of 100 B used, until 2033-05-1"));
        assert_eq!(usage.near_limits(0), [Limit::Quota]);
        let day_before = 2_000_000_000 - 86400;
        assert_eq!(usage.near_limits(day_before), [Limit::Quota, Limit::Expiry]);

        let unlimited = Usage::parse("Upload=1.5E3;download=;total=0;expire=0").unwrap();
        assert_eq!((unlimited.upload, unlimited.expire), (1500, None));
        assert!(unlimited.near_limits(i64::MAX).is_empty());

        for useless in [
            "",
            "hello",
            "upload=abc",
            "=;=;",
            "total=-1; expire=NaN",
            "expire=1e300",
        ] {
            assert_eq!(Usage::parse(useless), None, "{useless}");
        }
        let huge = Usage::parse("upload=1e30;download=1e30;total=1").unwrap();
        assert_eq!(huge.near_limits(0), [Limit::Quota]);
        let _ = huge.to_string();
    }
}
