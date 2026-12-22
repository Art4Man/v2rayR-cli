use serde::{Deserialize, Serialize};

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
    #[serde(default)]
    pub profile_count: usize,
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
            profile_count: 0,
        }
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
