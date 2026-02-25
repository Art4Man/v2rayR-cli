use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutingRuleset {
    pub id: String,
    pub remarks: String,
    pub rules: Vec<RoutingRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutingRule {
    pub outbound_tag: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

impl RoutingRuleset {
    pub fn default_bypass_cn() -> Self {
        Self {
            id: "default-bypass-cn".to_string(),
            remarks: "Bypass China".to_string(),
            rules: vec![
                RoutingRule {
                    outbound_tag: "direct".to_string(),
                    domain: Some(vec!["geosite:cn".to_string()]),
                    ip: None,
                    port: None,
                    protocol: None,
                    network: None,
                    enabled: true,
                },
                RoutingRule {
                    outbound_tag: "direct".to_string(),
                    domain: None,
                    ip: Some(vec!["geoip:cn".to_string(), "geoip:private".to_string()]),
                    port: None,
                    protocol: None,
                    network: None,
                    enabled: true,
                },
                RoutingRule {
                    outbound_tag: "block".to_string(),
                    domain: Some(vec!["geosite:category-ads-all".to_string()]),
                    ip: None,
                    port: None,
                    protocol: None,
                    network: None,
                    enabled: true,
                },
            ],
        }
    }

    pub fn default_bypass_iran() -> Self {
        Self {
            id: "default-bypass-iran".to_string(),
            remarks: "Bypass Iran".to_string(),
            rules: vec![
                RoutingRule {
                    outbound_tag: "direct".to_string(),
                    domain: Some(vec!["geosite:category-ir".to_string()]),
                    ip: None,
                    port: None,
                    protocol: None,
                    network: None,
                    enabled: true,
                },
                RoutingRule {
                    outbound_tag: "direct".to_string(),
                    domain: None,
                    ip: Some(vec!["geoip:ir".to_string(), "geoip:private".to_string()]),
                    port: None,
                    protocol: None,
                    network: None,
                    enabled: true,
                },
                RoutingRule {
                    outbound_tag: "block".to_string(),
                    domain: Some(vec!["geosite:category-ads-all".to_string()]),
                    ip: None,
                    port: None,
                    protocol: None,
                    network: None,
                    enabled: true,
                },
            ],
        }
    }

    pub fn default_bypass_russia() -> Self {
        Self {
            id: "default-bypass-russia".to_string(),
            remarks: "Bypass Russia".to_string(),
            rules: vec![
                RoutingRule {
                    outbound_tag: "direct".to_string(),
                    domain: Some(vec!["geosite:category-ru".to_string()]),
                    ip: None,
                    port: None,
                    protocol: None,
                    network: None,
                    enabled: true,
                },
                RoutingRule {
                    outbound_tag: "direct".to_string(),
                    domain: None,
                    ip: Some(vec!["geoip:ru".to_string(), "geoip:private".to_string()]),
                    port: None,
                    protocol: None,
                    network: None,
                    enabled: true,
                },
                RoutingRule {
                    outbound_tag: "block".to_string(),
                    domain: Some(vec!["geosite:category-ads-all".to_string()]),
                    ip: None,
                    port: None,
                    protocol: None,
                    network: None,
                    enabled: true,
                },
            ],
        }
    }

    pub fn default_global() -> Self {
        Self {
            id: "default-global".to_string(),
            remarks: "Global Proxy".to_string(),
            rules: vec![
                RoutingRule {
                    outbound_tag: "direct".to_string(),
                    domain: None,
                    ip: Some(vec!["geoip:private".to_string()]),
                    port: None,
                    protocol: None,
                    network: None,
                    enabled: true,
                },
            ],
        }
    }
}
