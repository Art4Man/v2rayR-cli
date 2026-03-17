use serde::{Deserialize, Serialize};

/// Complete xray-core configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct XrayConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log: Option<LogConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dns: Option<DnsObject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing: Option<RoutingObject>,
    pub inbounds: Vec<InboundObject>,
    pub outbounds: Vec<OutboundObject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stats: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api: Option<ApiObject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub loglevel: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DnsObject {
    pub servers: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "queryStrategy")]
    pub query_strategy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hosts: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutingObject {
    #[serde(rename = "domainStrategy")]
    pub domain_strategy: String,
    pub rules: Vec<RoutingRuleObject>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutingRuleObject {
    #[serde(rename = "type")]
    pub rule_type: String,
    #[serde(rename = "outboundTag")]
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
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "inboundTag")]
    pub inbound_tag: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboundObject {
    pub tag: String,
    pub port: u16,
    pub listen: String,
    pub protocol: String,
    pub settings: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sniffing: Option<SniffingObject>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SniffingObject {
    pub enabled: bool,
    #[serde(rename = "destOverride")]
    pub dest_override: Vec<String>,
    #[serde(rename = "routeOnly", skip_serializing_if = "Option::is_none")]
    pub route_only: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboundObject {
    pub tag: String,
    pub protocol: String,
    pub settings: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "streamSettings")]
    pub stream_settings: Option<StreamSettingsObject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mux: Option<MuxObject>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StreamSettingsObject {
    pub network: String,
    pub security: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "tlsSettings")]
    pub tls_settings: Option<TlsSettingsObject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "realitySettings")]
    pub reality_settings: Option<RealitySettingsObject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "wsSettings")]
    pub ws_settings: Option<WsSettingsObject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "grpcSettings")]
    pub grpc_settings: Option<GrpcSettingsObject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "tcpSettings")]
    pub tcp_settings: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "kcpSettings")]
    pub kcp_settings: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "quicSettings")]
    pub quic_settings: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "httpupgradeSettings")]
    pub httpupgrade_settings: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "httpSettings")]
    pub h2_settings: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "xhttpSettings")]
    pub xhttp_settings: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sockopt: Option<SockoptObject>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SockoptObject {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fragment: Option<FragmentObject>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FragmentObject {
    pub packets: String,
    pub length: String,
    pub interval: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlsSettingsObject {
    #[serde(rename = "serverName")]
    pub server_name: String,
    #[serde(rename = "allowInsecure")]
    pub allow_insecure: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alpn: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RealitySettingsObject {
    #[serde(rename = "serverName")]
    pub server_name: String,
    pub fingerprint: String,
    #[serde(rename = "publicKey")]
    pub public_key: String,
    #[serde(rename = "shortId")]
    pub short_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "spiderX")]
    pub spider_x: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WsSettingsObject {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrpcSettingsObject {
    #[serde(rename = "serviceName")]
    pub service_name: String,
    #[serde(rename = "multiMode")]
    pub multi_mode: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MuxObject {
    pub enabled: bool,
    pub concurrency: i16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiObject {
    pub tag: String,
    pub services: Vec<String>,
}
