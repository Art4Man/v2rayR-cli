use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Clear, Paragraph, Row, Table, TableState, Tabs, Wrap},
};
use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::mpsc;

use crate::core::{config_gen, manager, process};
use crate::models::profile::{ConfigType, CoreType, Network, ProfileItem, StreamSecurity};
use crate::models::subscription::SubItem;
use crate::services::{core_updater, storage};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tab {
    Servers,
    Subscriptions,
    Settings,
    Update,
    Logs,
}

#[derive(Debug, Clone)]
enum StatusMessage {
    Info(String),
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    Normal,
    ServerForm,
    SubForm,
    Settings,
    Search,
    RulesetSelector,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum SortMode {
    #[default]
    Default,
    Name,
    Latency,
    Protocol,
}

impl SortMode {
    fn next(self) -> Self {
        match self {
            SortMode::Default => SortMode::Name,
            SortMode::Name => SortMode::Latency,
            SortMode::Latency => SortMode::Protocol,
            SortMode::Protocol => SortMode::Default,
        }
    }

    fn label(self) -> &'static str {
        match self {
            SortMode::Default => "Default",
            SortMode::Name => "Name",
            SortMode::Latency => "Latency",
            SortMode::Protocol => "Protocol",
        }
    }
}

#[derive(Debug, Clone)]
enum TreeItem {
    Sub {
        index: usize,
        id: String,
    },
    Server {
        sub_index: usize,
        server_index: usize,
        server_id: String,
    },
}

#[derive(Debug, Clone)]
enum PendingAction {
    Connect(ProfileItem, crate::models::app_config::AppConfig),
    Disconnect,
}

// --- Server Form ---

const SERVER_FIELD_NAMES: &[&str] = &[
    "Protocol",    // 0
    "Remarks",     // 1
    "Address",     // 2
    "Port",        // 3
    "Password",    // 4
    "Flow",        // 5  (VLESS: xtls-rprx-vision; leave blank for others)
    "Network",     // 6
    "TLS",         // 7
    "SNI",         // 8
    "Path",        // 9
    "Host",        // 10
    "ALPN",        // 11
    "Fingerprint", // 12
];
const SERVER_FIELD_COUNT: usize = 13;

struct ServerForm {
    fields: [String; SERVER_FIELD_COUNT],
    active_field: usize,
    editing_id: Option<String>, // None = new server
}

impl ServerForm {
    fn new() -> Self {
        let mut fields: [String; SERVER_FIELD_COUNT] = Default::default();
        fields[0] = "vmess".to_string();
        fields[3] = "443".to_string();
        fields[6] = "tcp".to_string();
        fields[7] = "none".to_string();
        Self {
            fields,
            active_field: 0,
            editing_id: None,
        }
    }

    fn from_profile(profile: &ProfileItem) -> Self {
        let fields = [
            profile.config_type.to_string(),
            profile.remarks.clone(),
            profile.address.clone(),
            profile.port.to_string(),
            profile.password.clone(),
            profile.flow.clone().unwrap_or_default(),
            profile.network.to_string(),
            profile.stream_security.to_string(),
            profile.sni.clone().unwrap_or_default(),
            profile.path.clone().unwrap_or_default(),
            profile.host.clone().unwrap_or_default(),
            profile.alpn.clone().unwrap_or_default(),
            profile.fingerprint.clone().unwrap_or_default(),
        ];
        Self {
            fields,
            active_field: 0,
            editing_id: Some(profile.id.clone()),
        }
    }

    fn is_dropdown_field(&self) -> bool {
        matches!(self.active_field, 0 | 6 | 7)
    }

    fn cycle_dropdown(&mut self, forward: bool) {
        match self.active_field {
            0 => {
                let opts = ["vmess", "vless", "ss", "trojan", "socks", "http"];
                self.cycle_options(&opts, forward);
            }
            6 => {
                let opts = [
                    "tcp",
                    "ws",
                    "grpc",
                    "h2",
                    "httpupgrade",
                    "kcp",
                    "quic",
                    "xhttp",
                ];
                self.cycle_options(&opts, forward);
            }
            7 => {
                let opts = ["none", "tls", "reality"];
                self.cycle_options(&opts, forward);
            }
            _ => {}
        }
    }

    fn cycle_options(&mut self, opts: &[&str], forward: bool) {
        let current = &self.fields[self.active_field];
        let idx = opts.iter().position(|o| o == current).unwrap_or(0);
        let next = if forward {
            (idx + 1) % opts.len()
        } else {
            idx.checked_sub(1).unwrap_or(opts.len() - 1)
        };
        self.fields[self.active_field] = opts[next].to_string();
    }

    fn to_profile(&self) -> Result<ProfileItem> {
        let config_type = match self.fields[0].as_str() {
            "vmess" => ConfigType::VMess,
            "vless" => ConfigType::VLESS,
            "ss" => ConfigType::Shadowsocks,
            "trojan" => ConfigType::Trojan,
            "socks" => ConfigType::Socks,
            "http" => ConfigType::Http,
            _ => ConfigType::VMess,
        };

        let address = self.fields[2].trim().to_string();
        if address.is_empty() {
            anyhow::bail!("Address is required");
        }

        let port: u16 = self.fields[3]
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("Invalid port"))?;

        let mut profile = if let Some(ref id) = self.editing_id {
            // Editing: preserve the existing ID and timestamps
            let mut p = ProfileItem::new(config_type, address, port);
            p.id = id.clone();
            p
        } else {
            ProfileItem::new(config_type, address, port)
        };

        profile.remarks = self.fields[1].trim().to_string();
        profile.password = self.fields[4].trim().to_string();

        let opt = |s: &str| -> Option<String> {
            let s = s.trim();
            if s.is_empty() {
                None
            } else {
                Some(s.to_string())
            }
        };

        profile.flow = opt(&self.fields[5]);

        profile.network = match self.fields[6].as_str() {
            "tcp" => Network::Tcp,
            "ws" => Network::Ws,
            "grpc" => Network::Grpc,
            "h2" => Network::H2,
            "httpupgrade" => Network::HttpUpgrade,
            "kcp" => Network::Kcp,
            "quic" => Network::Quic,
            "xhttp" => Network::Xhttp,
            _ => Network::Tcp,
        };

        profile.stream_security = match self.fields[7].as_str() {
            "tls" => StreamSecurity::Tls,
            "reality" => StreamSecurity::Reality,
            _ => StreamSecurity::None,
        };

        profile.sni = opt(&self.fields[8]);
        profile.path = opt(&self.fields[9]);
        profile.host = opt(&self.fields[10]);
        profile.alpn = opt(&self.fields[11]);
        profile.fingerprint = opt(&self.fields[12]);

        Ok(profile)
    }
}

// --- Subscription Form ---

const SUB_FIELD_NAMES: &[&str] = &["Remarks", "URL", "Filter (regex)"];
const SUB_FIELD_COUNT: usize = 3;

struct SubForm {
    fields: [String; SUB_FIELD_COUNT],
    active_field: usize,
    editing_id: Option<String>,
}

impl SubForm {
    fn new() -> Self {
        Self {
            fields: Default::default(),
            active_field: 0,
            editing_id: None,
        }
    }

    fn from_sub(sub: &SubItem) -> Self {
        Self {
            fields: [
                sub.remarks.clone(),
                sub.url.clone(),
                sub.filter.clone().unwrap_or_default(),
            ],
            active_field: 0,
            editing_id: Some(sub.id.clone()),
        }
    }

    fn to_sub(&self) -> Result<SubItem> {
        let url = self.fields[1].trim().to_string();
        if url.is_empty() {
            anyhow::bail!("URL is required");
        }
        let remarks = self.fields[0].trim().to_string();
        let remarks = if remarks.is_empty() {
            "Unnamed".to_string()
        } else {
            remarks
        };

        let filter = {
            let s = self.fields[2].trim();
            if s.is_empty() {
                None
            } else {
                // Validate regex
                regex::Regex::new(s).map_err(|e| anyhow::anyhow!("Invalid filter regex: {}", e))?;
                Some(s.to_string())
            }
        };

        let mut sub = if let Some(ref id) = self.editing_id {
            let mut s = SubItem::new(url, remarks);
            s.id = id.clone();
            s
        } else {
            SubItem::new(url, remarks)
        };
        sub.filter = filter;
        Ok(sub)
    }
}

// --- Settings Form ---

const SETTINGS_FIELD_NAMES: &[&str] = &[
    // Inbound
    "SOCKS Port",    // 0
    "HTTP Port",     // 1
    "Allow LAN",     // 2
    "Sniffing",      // 3
    "Dest Override", // 4
    // Core
    "Log Level",      // 5
    "Xray Path",      // 6
    "Stats API",      // 7
    "Stats API Port", // 8
    "Default Core",   // 9
    // DNS
    "Remote DNS",     // 10
    "Direct DNS",     // 11
    "Bootstrap DNS",  // 12
    "FakeIP",         // 13
    "Query Strategy", // 14
    // Routing
    "Domain Strategy", // 15
    // Fragment
    "Fragment",          // 16
    "Fragment Packets",  // 17
    "Fragment Length",   // 18
    "Fragment Interval", // 19
    // General
    "System Proxy", // 20
    "TUN Mode",     // 21
    // Logging
    "App Log",            // 22
    "App Log Max Lines",  // 23
    "Xray Log Panel",     // 24
    "Xray Log Max Lines", // 25
    "Log Key Events",     // 26
    // Ping
    "HTTP Ping URL",    // 27
    "Custom Ping URL",  // 28
    "Ping Timeout (s)", // 29
];
const SETTINGS_FIELD_COUNT: usize = 30;

struct SettingsForm {
    fields: [String; 30],
    active_field: usize,
}

impl SettingsForm {
    fn from_config(config: &crate::models::app_config::AppConfig) -> Self {
        let bool_str = |b: bool| if b { "true" } else { "false" }.to_string();
        let fields = [
            config.inbound.socks_port.to_string(),                // 0
            config.inbound.http_port.to_string(),                 // 1
            bool_str(config.inbound.allow_lan),                   // 2
            bool_str(config.inbound.sniffing),                    // 3
            config.inbound.dest_override.join(","),               // 4
            config.core.log_level.clone(),                        // 5
            config.core.xray_path.clone().unwrap_or_default(),    // 6
            bool_str(config.core.enable_stats_api),               // 7
            config.core.stats_api_port.to_string(),               // 8
            config.core.default_core.to_string(),                 // 9
            config.dns.remote_dns.clone(),                        // 10
            config.dns.direct_dns.clone(),                        // 11
            config.dns.bootstrap_dns.clone().unwrap_or_default(), // 12
            bool_str(config.dns.fake_ip),                         // 13
            config.dns.query_strategy.clone(),                    // 14
            config.routing.domain_strategy.clone(),               // 15
            bool_str(config.fragment.enabled),                    // 16
            config.fragment.packets.clone(),                      // 17
            config.fragment.length.clone(),                       // 18
            config.fragment.interval.clone(),                     // 19
            bool_str(config.general.system_proxy_enabled),        // 20
            bool_str(config.general.tun_mode),                    // 21
            bool_str(config.logging.app_log_enabled),             // 22
            config.logging.app_log_max_lines.to_string(),         // 23
            bool_str(config.logging.network_log_enabled),         // 24
            config.logging.network_log_max_lines.to_string(),     // 25
            bool_str(config.logging.app_log_key_events),          // 26
            config.ping.http_ping_url.clone(),                    // 27
            config.ping.http_ping_custom_url.clone(),             // 28
            config.ping.http_ping_timeout_secs.to_string(),       // 29
        ];
        Self {
            fields,
            active_field: 0,
        }
    }

    fn is_dropdown_field(&self) -> bool {
        matches!(
            self.active_field,
            2 | 3 | 5 | 7 | 9 | 13 | 14 | 15 | 16 | 20 | 21 | 22 | 24 | 26 | 27
        )
    }

    fn cycle_dropdown(&mut self, forward: bool) {
        match self.active_field {
            2 | 3 | 7 | 13 | 16 | 20 | 21 | 22 | 24 | 26 => {
                let opts = ["false", "true"];
                self.cycle_options(&opts, forward);
            }
            5 => {
                let opts = ["debug", "info", "warning", "error", "none"];
                self.cycle_options(&opts, forward);
            }
            9 => {
                let opts = ["xray", "sing-box"];
                self.cycle_options(&opts, forward);
            }
            14 => {
                let opts = ["UseIP", "UseIPv4", "UseIPv6", "UseIPv4v6", "UseIPv6v4"];
                self.cycle_options(&opts, forward);
            }
            15 => {
                let opts = ["AsIs", "IPIfNonMatch", "IPOnDemand"];
                self.cycle_options(&opts, forward);
            }
            27 => {
                let opts = [
                    "google",
                    "cloudflare",
                    "apple",
                    "gstatic",
                    "ubuntu",
                    "microsoft",
                    "custom",
                ];
                self.cycle_options(&opts, forward);
            }
            _ => {}
        }
    }

    fn cycle_options(&mut self, opts: &[&str], forward: bool) {
        let current = &self.fields[self.active_field];
        let idx = opts.iter().position(|o| o == current).unwrap_or(0);
        let next = if forward {
            (idx + 1) % opts.len()
        } else {
            idx.checked_sub(1).unwrap_or(opts.len() - 1)
        };
        self.fields[self.active_field] = opts[next].to_string();
    }

    fn to_config(&self) -> anyhow::Result<crate::models::app_config::AppConfig> {
        use crate::models::app_config::*;

        let socks_port: u16 = self.fields[0]
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("Invalid SOCKS port"))?;
        let http_port: u16 = self.fields[1]
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("Invalid HTTP port"))?;

        if socks_port == http_port {
            anyhow::bail!("SOCKS and HTTP ports must be different");
        }

        let stats_port: u16 = self.fields[8]
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("Invalid Stats API port"))?;

        let xray_path = {
            let s = self.fields[6].trim();
            if s.is_empty() {
                None
            } else {
                Some(s.to_string())
            }
        };

        let default_core = match self.fields[9].as_str() {
            "sing-box" => CoreType::Singbox,
            _ => CoreType::Xray,
        };

        let bootstrap_dns = {
            let s = self.fields[12].trim();
            if s.is_empty() {
                None
            } else {
                Some(s.to_string())
            }
        };

        let dest_override: Vec<String> = self.fields[4]
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        // Preserve active_server_id from existing config
        let existing = storage::load_config().unwrap_or_default();

        Ok(AppConfig {
            inbound: InboundConfig {
                socks_port,
                http_port,
                allow_lan: self.fields[2] == "true",
                sniffing: self.fields[3] == "true",
                dest_override,
            },
            core: CoreConfig {
                xray_path,
                singbox_path: existing.core.singbox_path.clone(),
                log_level: self.fields[5].clone(),
                enable_stats_api: self.fields[7] == "true",
                stats_api_port: stats_port,
                default_core,
            },
            dns: DnsConfig {
                remote_dns: self.fields[10].clone(),
                direct_dns: self.fields[11].clone(),
                bootstrap_dns,
                fake_ip: self.fields[13] == "true",
                query_strategy: self.fields[14].clone(),
            },
            general: GeneralConfig {
                active_server_id: existing.general.active_server_id,
                system_proxy_enabled: self.fields[20] == "true",
                tun_mode: self.fields[21] == "true",
                output_format: existing.general.output_format,
            },
            routing: RoutingPrefs {
                domain_strategy: self.fields[15].clone(),
                active_ruleset: existing.routing.active_ruleset,
                routing_mode: existing.routing.routing_mode,
            },
            fragment: FragmentConfig {
                enabled: self.fields[16] == "true",
                packets: self.fields[17].clone(),
                length: self.fields[18].clone(),
                interval: self.fields[19].clone(),
            },
            logging: crate::models::app_config::LoggingConfig {
                app_log_enabled: self.fields[22] == "true",
                app_log_max_lines: self.fields[23].trim().parse().unwrap_or(250),
                network_log_enabled: self.fields[24] == "true",
                network_log_max_lines: self.fields[25].trim().parse().unwrap_or(250),
                app_log_key_events: self.fields[26] == "true",
            },
            ping: PingConfig {
                http_ping_url: self.fields[27].clone(),
                http_ping_custom_url: self.fields[28].clone(),
                http_ping_timeout_secs: self.fields[29].trim().parse().unwrap_or(10),
            },
        })
    }

    fn section_for_field(idx: usize) -> Option<&'static str> {
        match idx {
            0 => Some("Inbound"),
            5 => Some("Core"),
            10 => Some("DNS"),
            15 => Some("Routing"),
            16 => Some("Fragment"),
            20 => Some("General"),
            22 => Some("Logging"),
            27 => Some("Ping"),
            _ => None,
        }
    }
}

// --- Update Tab Messages ---

enum UpdateMsg {
    InstalledVersion(Option<String>),
    LatestVersion(Result<String, String>),
    InstallComplete(Result<String, String>),
    GeoLatestVersion(Result<String, String>),
    GeoInstallComplete(Result<String, String>),
    SingboxInstalledVersion(Option<String>),
    SingboxLatestVersion(Result<String, String>),
    SingboxInstallComplete(Result<String, String>),
    Progress(String),
}

enum TrafficMsg {
    Stats(u64, u64), // (uplink_bytes, downlink_bytes)
}

enum SubUpdateMsg {
    /// Progress: (subscription_remarks, result)
    Progress(String, Result<usize, String>),
    /// All updates finished
    Done,
}

// --- App ---

struct App {
    active_tab: Tab,
    servers: Vec<ProfileItem>,
    subscriptions: Vec<SubItem>,
    selected: usize,
    sub_selected: usize,
    should_quit: bool,
    connected_server_id: Option<String>,
    connected_pid: Option<u32>,
    connected_core_type: Option<CoreType>,
    status_message: Option<StatusMessage>,
    status_expires_at: Option<std::time::Instant>,
    confirm_delete: bool,
    mode: Mode,
    server_form: Option<ServerForm>,
    sub_form: Option<SubForm>,
    settings_form: Option<SettingsForm>,
    // Latency test state
    latency_results: HashMap<String, String>, // server_id -> "123ms" or "timeout"
    latency_testing: Option<String>,          // server_id currently being tested
    latency_rx: Option<mpsc::Receiver<(String, String)>>,
    // Update tab state
    installed_version: Option<String>,
    latest_version: Option<String>,
    update_checking: bool,
    update_installing: bool,
    update_rx: Option<mpsc::Receiver<UpdateMsg>>,
    // Geo files update state
    geo_installed: bool,
    geo_latest_version: Option<String>,
    geo_checking: bool,
    geo_installing: bool,
    // sing-box update state
    singbox_installed_version: Option<String>,
    singbox_latest_version: Option<String>,
    singbox_checking: bool,
    singbox_installing: bool,
    singbox_last_checked: Option<chrono::DateTime<chrono::Local>>,
    // Last checked timestamps
    xray_last_checked: Option<chrono::DateTime<chrono::Local>>,
    geo_last_checked: Option<chrono::DateTime<chrono::Local>>,
    // Current download progress message (shown in Update tab and status bar)
    download_status: Option<String>,
    // Update tab selection (0=xray-core, 1=geo-files)
    update_selected_item: usize,
    // IP check state
    ip_rx: Option<mpsc::Receiver<Result<String, String>>>,
    // HTTP ping state
    http_ping_rx: Option<mpsc::Receiver<Result<u32, String>>>,
    // Subscription update state
    sub_updating: bool,
    sub_update_rx: Option<mpsc::Receiver<SubUpdateMsg>>,
    // Tree view state
    expanded_subs: HashSet<String>,
    // Traffic stats state
    traffic_up: u64,
    traffic_down: u64,
    traffic_rx: Option<mpsc::Receiver<TrafficMsg>>,
    // Animated traffic display
    display_traffic_up: u64,
    display_traffic_down: u64,
    traffic_animation_start: Option<std::time::Instant>,
    traffic_animation_from_up: u64,
    traffic_animation_from_down: u64,
    // Deferred connect/disconnect action
    pending_action: Option<PendingAction>,
    // Periodic liveness check for connected process
    last_liveness_check: std::time::Instant,
    // Table scroll state
    servers_table_state: TableState,
    subs_table_state: TableState,
    // Search & sort
    search_query: String,
    display_indices: Vec<usize>,
    sort_mode: SortMode,
    // Ruleset selector state
    ruleset_list: Vec<(String, String)>, // (id, remarks)
    ruleset_selected: usize,
    // Ruleset cache for status bar (avoid disk I/O every frame)
    ruleset_cache: HashMap<String, String>, // id -> remarks
    // Network log (access.log)
    access_log_lines: Vec<String>,
    access_log_scroll: u16,
    access_log_auto_scroll: bool,
    last_access_log_read: std::time::Instant,
    network_log_visible: bool,
    // App log (app.log)
    app_log_lines: Vec<String>,
    app_log_scroll: u16,
    app_log_auto_scroll: bool,
    last_app_log_read: std::time::Instant,
    // Cached logging config
    app_log_enabled: bool,
    network_log_enabled: bool,
    app_log_max_lines: u32,
    network_log_max_lines: u32,
    app_log_key_events: bool,
}

impl App {
    fn new() -> Result<Self> {
        let servers = storage::load_servers().unwrap_or_default();
        let subscriptions = storage::load_subscriptions().unwrap_or_default();
        let running = manager::get_running_core();
        let config = storage::load_config().unwrap_or_default();
        let (connected_id, pid, core_type) = if let Some((ct, p)) = running {
            (config.general.active_server_id, Some(p), Some(ct))
        } else {
            (None, None, None)
        };

        let installed_version = core_updater::get_installed_version();
        let server_count = servers.len();

        let logging_cfg = config.logging.clone();

        let mut app = Self {
            active_tab: Tab::Servers,
            servers,
            subscriptions,
            selected: 0,
            sub_selected: 0,
            should_quit: false,
            connected_server_id: connected_id,
            connected_pid: pid,
            connected_core_type: core_type,
            status_message: None,
            status_expires_at: None,
            confirm_delete: false,
            mode: Mode::Normal,
            server_form: None,
            sub_form: None,
            settings_form: None,
            latency_results: HashMap::new(),
            latency_testing: None,
            latency_rx: None,
            installed_version,
            latest_version: None,
            update_checking: false,
            update_installing: false,
            update_rx: None,
            geo_installed: core_updater::get_geo_files_status(),
            geo_latest_version: None,
            geo_checking: false,
            geo_installing: false,
            singbox_installed_version: crate::services::singbox_updater::get_installed_version(),
            singbox_latest_version: None,
            singbox_checking: false,
            singbox_installing: false,
            singbox_last_checked: None,
            xray_last_checked: None,
            geo_last_checked: None,
            download_status: None,
            update_selected_item: 0,
            ip_rx: None,
            http_ping_rx: None,
            sub_updating: false,
            sub_update_rx: None,
            expanded_subs: HashSet::new(),
            traffic_up: 0,
            traffic_down: 0,
            traffic_rx: None,
            display_traffic_up: 0,
            display_traffic_down: 0,
            traffic_animation_start: None,
            traffic_animation_from_up: 0,
            traffic_animation_from_down: 0,
            pending_action: None,
            last_liveness_check: std::time::Instant::now(),
            servers_table_state: TableState::default().with_selected(0),
            subs_table_state: TableState::default().with_selected(0),
            search_query: String::new(),
            display_indices: (0..server_count).collect(),
            sort_mode: SortMode::Default,
            ruleset_list: Vec::new(),
            ruleset_selected: 0,
            ruleset_cache: HashMap::new(),
            access_log_lines: Vec::new(),
            access_log_scroll: 0,
            access_log_auto_scroll: true,
            last_access_log_read: std::time::Instant::now(),
            network_log_visible: logging_cfg.network_log_enabled,
            app_log_lines: Vec::new(),
            app_log_scroll: 0,
            app_log_auto_scroll: true,
            last_app_log_read: std::time::Instant::now(),
            app_log_enabled: logging_cfg.app_log_enabled,
            network_log_enabled: logging_cfg.network_log_enabled,
            app_log_max_lines: logging_cfg.app_log_max_lines,
            network_log_max_lines: logging_cfg.network_log_max_lines,
            app_log_key_events: logging_cfg.app_log_key_events,
        };

        // Initialize ruleset cache on startup (no disk I/O in render loop)
        app.cache_rulesets();

        Ok(app)
    }

    fn next_tab(&mut self) {
        self.active_tab = match self.active_tab {
            Tab::Servers => Tab::Subscriptions,
            Tab::Subscriptions => Tab::Settings,
            Tab::Settings => Tab::Update,
            Tab::Update => {
                if self.app_log_enabled {
                    Tab::Logs
                } else {
                    Tab::Servers
                }
            }
            Tab::Logs => Tab::Servers,
        };
        self.confirm_delete = false;
        if self.app_log_enabled {
            crate::services::app_logger::info(
                "tab_switch",
                &format!("Switched to {:?} tab", self.active_tab),
            );
        }
    }

    fn prev_tab(&mut self) {
        self.active_tab = match self.active_tab {
            Tab::Servers => {
                if self.app_log_enabled {
                    Tab::Logs
                } else {
                    Tab::Update
                }
            }
            Tab::Subscriptions => Tab::Servers,
            Tab::Settings => Tab::Subscriptions,
            Tab::Update => Tab::Settings,
            Tab::Logs => Tab::Update,
        };
        self.confirm_delete = false;
        if self.app_log_enabled {
            crate::services::app_logger::info(
                "tab_switch",
                &format!("Switched to {:?} tab", self.active_tab),
            );
        }
    }

    fn select_next(&mut self) {
        match self.active_tab {
            Tab::Servers => {
                if !self.display_indices.is_empty() {
                    self.selected = (self.selected + 1) % self.display_indices.len();
                    self.servers_table_state.select(Some(self.selected));
                    self.confirm_delete = false;
                }
            }
            Tab::Subscriptions => {
                let tree = self.build_sub_tree();
                if !tree.is_empty() {
                    self.sub_selected = (self.sub_selected + 1) % tree.len();
                    self.subs_table_state.select(Some(self.sub_selected));
                    self.confirm_delete = false;
                }
            }
            Tab::Update => {
                self.update_selected_item = (self.update_selected_item + 1) % 3;
            }
            _ => {}
        }
    }

    fn select_prev(&mut self) {
        match self.active_tab {
            Tab::Servers => {
                if !self.display_indices.is_empty() {
                    self.selected = self
                        .selected
                        .checked_sub(1)
                        .unwrap_or(self.display_indices.len() - 1);
                    self.servers_table_state.select(Some(self.selected));
                    self.confirm_delete = false;
                }
            }
            Tab::Subscriptions => {
                let tree = self.build_sub_tree();
                if !tree.is_empty() {
                    self.sub_selected = self.sub_selected.checked_sub(1).unwrap_or(tree.len() - 1);
                    self.subs_table_state.select(Some(self.sub_selected));
                    self.confirm_delete = false;
                }
            }
            Tab::Update => {
                self.update_selected_item = self.update_selected_item.checked_sub(1).unwrap_or(2);
            }
            _ => {}
        }
    }

    fn compute_display_indices(&mut self) {
        let mut indices: Vec<usize> = (0..self.servers.len()).collect();

        // Filter by search query
        if !self.search_query.is_empty() {
            let q = self.search_query.to_lowercase();
            indices.retain(|&i| {
                let s = &self.servers[i];
                s.remarks.to_lowercase().contains(&q)
                    || s.address.to_lowercase().contains(&q)
                    || s.config_type.to_string().to_lowercase().contains(&q)
                    || s.network.to_string().to_lowercase().contains(&q)
            });
        }

        // Sort
        match self.sort_mode {
            SortMode::Default => {}
            SortMode::Name => {
                indices.sort_by(|&a, &b| {
                    self.servers[a]
                        .remarks
                        .to_lowercase()
                        .cmp(&self.servers[b].remarks.to_lowercase())
                });
            }
            SortMode::Latency => {
                indices.sort_by(|&a, &b| {
                    let lat_a = self.parse_latency_ms(&self.servers[a].id);
                    let lat_b = self.parse_latency_ms(&self.servers[b].id);
                    lat_a.cmp(&lat_b)
                });
            }
            SortMode::Protocol => {
                indices.sort_by(|&a, &b| {
                    self.servers[a]
                        .config_type
                        .to_string()
                        .cmp(&self.servers[b].config_type.to_string())
                });
            }
        }

        self.display_indices = indices;

        // Clamp selected
        if self.display_indices.is_empty() {
            self.selected = 0;
        } else if self.selected >= self.display_indices.len() {
            self.selected = self.display_indices.len() - 1;
        }
        self.servers_table_state.select(Some(self.selected));
    }

    fn parse_latency_ms(&self, server_id: &str) -> u32 {
        self.latency_results
            .get(server_id)
            .and_then(|s| s.trim_end_matches("ms").parse::<u32>().ok())
            .or_else(|| {
                self.servers
                    .iter()
                    .find(|s| s.id == server_id)
                    .and_then(|s| s.latency)
            })
            .unwrap_or(u32::MAX)
    }

    fn actual_server_index(&self) -> Option<usize> {
        self.display_indices.get(self.selected).copied()
    }

    fn refresh(&mut self) {
        self.servers = storage::load_servers().unwrap_or_default();
        self.subscriptions = storage::load_subscriptions().unwrap_or_default();
        if let Some((ct, pid)) = manager::get_running_core() {
            self.connected_pid = Some(pid);
            self.connected_core_type = Some(ct);
        } else {
            self.connected_pid = None;
            self.connected_core_type = None;
            self.connected_server_id = None;
        }
        self.compute_display_indices();
        let tree_len = self.build_sub_tree().len();
        if self.sub_selected >= tree_len && tree_len > 0 {
            self.sub_selected = tree_len - 1;
        }
        self.set_info_transient("Refreshed", std::time::Duration::from_secs(2));
    }

    fn connect_selected(&mut self) {
        let idx = match self.actual_server_index() {
            Some(i) => i,
            None => {
                self.set_error("No servers available");
                return;
            }
        };

        let profile = self.servers[idx].clone();
        let config = match storage::load_config() {
            Ok(c) => c,
            Err(e) => {
                self.set_error(&format!("Config error: {}", e));
                return;
            }
        };

        self.pending_action = Some(PendingAction::Connect(profile, config));
        self.set_info("Connecting...");
    }

    fn do_connect(&mut self, profile: ProfileItem, config: crate::models::app_config::AppConfig) {
        if self.connected_pid.is_some() {
            let _ = manager::stop();
            self.traffic_rx = None; // drop old poller
        }

        let core_type = profile.effective_core(config.core.default_core);

        // Enable stats API for TUI without persisting to config.json
        let mut tui_config = config.clone();
        tui_config.core.enable_stats_api = true;
        let stats_api_port = tui_config.core.stats_api_port;

        match manager::start(&profile, &tui_config, core_type) {
            Ok((ct, pid)) => {
                self.connected_server_id = Some(profile.id.clone());
                self.connected_pid = Some(pid);
                self.connected_core_type = Some(ct);

                // Start traffic poller (xray stats API for xray, skip for others for now)
                if ct == CoreType::Xray {
                    self.start_traffic_poller(stats_api_port);
                }

                // Enable TUN if configured
                if config.general.tun_mode {
                    if crate::services::tun::check_privileges() {
                        let tproxy_port = config.inbound.socks_port.wrapping_add(100);
                        if let Err(e) =
                            crate::services::tun::enable_tun(tproxy_port, &profile.address)
                        {
                            self.set_error(&format!("Connected but TUN failed: {}", e));
                        }
                    }
                }

                let mut config = config;
                config.general.active_server_id = Some(profile.id.clone());
                let _ = storage::save_config(&config);

                let tun_label = if config.general.tun_mode {
                    " [TUN]"
                } else {
                    ""
                };
                if self.app_log_enabled {
                    crate::services::app_logger::info(
                        "connect",
                        &format!(
                            "Connected to '{}' via {} (PID {})",
                            profile.label(),
                            ct,
                            pid
                        ),
                    );
                }
                self.set_info(&format!(
                    "Connected to '{}' via {} (PID: {}){}",
                    profile.label(),
                    ct,
                    pid,
                    tun_label
                ));
            }
            Err(e) => {
                if self.app_log_enabled {
                    crate::services::app_logger::error(
                        "connect_fail",
                        &format!("Failed to start: {}", e),
                    );
                }
                self.set_error(&format!("Failed to start: {}", e));
            }
        }
    }

    fn disconnect(&mut self) {
        if self.connected_pid.is_none() {
            self.set_error("Not connected");
            return;
        }

        self.pending_action = Some(PendingAction::Disconnect);
        self.set_info("Disconnecting...");
    }

    fn do_disconnect(&mut self) {
        // Disable TUN if it was on
        let config = storage::load_config().unwrap_or_default();
        if config.general.tun_mode {
            if crate::services::tun::check_privileges() {
                let _ = crate::services::tun::disable_tun();
            }
        }

        // Disable system proxy if it was on
        if config.general.system_proxy_enabled {
            let _ = crate::services::system_proxy::unset_system_proxy();
            let mut config = config;
            config.general.system_proxy_enabled = false;
            let _ = storage::save_config(&config);
        }

        match manager::stop() {
            Ok(()) => {
                if self.app_log_enabled {
                    let server_label = self
                        .connected_server_id
                        .as_ref()
                        .and_then(|id| self.servers.iter().find(|s| &s.id == id))
                        .map(|s| s.label())
                        .unwrap_or_else(|| "unknown".to_string());
                    crate::services::app_logger::info(
                        "disconnect",
                        &format!("Disconnected from '{}'", server_label),
                    );
                }
                self.connected_server_id = None;
                self.connected_pid = None;
                self.connected_core_type = None;
                self.traffic_rx = None; // drop receiver → thread exits
                self.traffic_up = 0;
                self.traffic_down = 0;
                self.display_traffic_up = 0;
                self.display_traffic_down = 0;
                self.traffic_animation_start = None;
                self.set_info("Disconnected");
            }
            Err(e) => {
                self.set_error(&format!("Disconnect failed: {}", e));
            }
        }
    }

    fn cycle_core_override(&mut self) {
        let idx = match self.actual_server_index() {
            Some(i) => i,
            None => {
                self.set_error("No server selected");
                return;
            }
        };

        let current = self.servers[idx].core_override;
        let next = match current {
            None => Some(CoreType::Xray),
            Some(ct) => ct.next().map(Some).unwrap_or(None),
        };

        self.servers[idx].core_override = next;
        self.servers[idx].updated_at = chrono::Utc::now().timestamp();

        if let Err(e) = storage::save_servers(&self.servers) {
            self.set_error(&format!("Failed to save: {}", e));
            return;
        }

        let label = match next {
            None => "default".to_string(),
            Some(ct) => ct.to_string(),
        };
        self.set_info_transient(
            &format!("Core: {}", label),
            std::time::Duration::from_secs(2),
        );
    }

    fn toggle_tun_mode(&mut self) {
        let mut config = match storage::load_config() {
            Ok(c) => c,
            Err(e) => {
                self.set_error(&format!("Config error: {}", e));
                return;
            }
        };

        let new_state = !config.general.tun_mode;
        config.general.tun_mode = new_state;

        if let Err(e) = storage::save_config(&config) {
            self.set_error(&format!("Failed to save: {}", e));
            return;
        }

        if new_state {
            // If currently connected, enable TUN now
            if self.connected_pid.is_some() {
                if !crate::services::tun::check_privileges() {
                    self.set_error("TUN mode ON (requires restart with sudo to take effect)");
                    return;
                }
                if let Some(ref server_id) = self.connected_server_id {
                    if let Ok(Some(server)) = storage::find_server(server_id) {
                        let tproxy_port = config.inbound.socks_port.wrapping_add(100);
                        match crate::services::tun::enable_tun(tproxy_port, &server.address) {
                            Ok(()) => {
                                self.set_info("TUN mode ON — all traffic routed through proxy");
                            }
                            Err(e) => {
                                self.set_error(&format!("TUN enable failed: {}", e));
                            }
                        }
                    }
                }
            } else {
                self.set_info("TUN mode ON (will activate on next connect)");
            }
        } else {
            // Disable TUN
            if crate::services::tun::check_privileges() {
                let _ = crate::services::tun::disable_tun();
            }
            self.set_info("TUN mode OFF — proxy on configured ports only");
        }
    }

    fn set_routing_mode(&mut self, mode: crate::models::app_config::RoutingMode) {
        let mut config = match storage::load_config() {
            Ok(c) => c,
            Err(e) => {
                self.set_error(&format!("Config error: {}", e));
                return;
            }
        };

        if config.routing.routing_mode == mode {
            return;
        }

        config.routing.routing_mode = mode;

        if let Err(e) = storage::save_config(&config) {
            self.set_error(&format!("Failed to save: {}", e));
            return;
        }

        let label = format!("{}", mode).to_uppercase();

        // If connected, trigger reconnect with new routing
        if self.connected_pid.is_some() {
            if let Some(ref server_id) = self.connected_server_id.clone() {
                if let Some(server) = self.servers.iter().find(|s| &s.id == server_id) {
                    if self.app_log_enabled {
                        crate::services::app_logger::info(
                            "routing_mode_change",
                            &format!(
                                "Routing mode → {} (reconnecting '{}')",
                                mode,
                                server.label()
                            ),
                        );
                    }
                    let profile = server.clone();
                    self.pending_action = Some(PendingAction::Connect(profile, config));
                    self.set_info(&format!("Routing: {} — reconnecting...", label));
                    return;
                }
            }
        }

        if self.app_log_enabled {
            crate::services::app_logger::info(
                "routing_mode_change",
                &format!("Routing mode → {} (not connected)", mode),
            );
        }
        self.set_info(&format!("Routing: {}", label));
    }

    fn delete_selected(&mut self) {
        match self.active_tab {
            Tab::Servers => self.delete_selected_server(),
            Tab::Subscriptions => self.delete_selected_sub(),
            _ => {}
        }
    }

    fn delete_selected_server(&mut self) {
        let idx = match self.actual_server_index() {
            Some(i) => i,
            None => return,
        };

        if !self.confirm_delete {
            self.confirm_delete = true;
            self.set_info("Press 'x' again to confirm delete");
            return;
        }

        let server = &self.servers[idx];
        let label = server.label();
        let id = server.id.clone();

        if self.connected_server_id.as_deref() == Some(&id) {
            self.set_error("Cannot delete connected server. Disconnect first.");
            self.confirm_delete = false;
            return;
        }

        match storage::remove_server(&id) {
            Ok(true) => {
                if self.app_log_enabled {
                    crate::services::app_logger::info(
                        "server_deleted",
                        &format!("Deleted server '{}'", label),
                    );
                }
                self.set_info(&format!("Deleted '{}'", label));
                self.refresh();
            }
            Ok(false) => self.set_error("Server not found"),
            Err(e) => self.set_error(&format!("Delete failed: {}", e)),
        }
        self.confirm_delete = false;
    }

    fn delete_selected_sub(&mut self) {
        if self.subscriptions.is_empty() {
            return;
        }

        if !self.confirm_delete {
            self.confirm_delete = true;
            self.set_info("Press 'x' again to confirm delete");
            return;
        }

        let sub = match self.get_selected_tree_item() {
            Some(TreeItem::Sub { index, .. }) => self.subscriptions.get(index),
            Some(TreeItem::Server { sub_index, .. }) => self.subscriptions.get(sub_index),
            None => None,
        };

        if let Some(sub) = sub {
            let name = sub.remarks.clone();
            let id = sub.id.clone();

            match storage::remove_subscription(&id) {
                Ok(true) => {
                    self.set_info(&format!("Deleted subscription '{}' and its servers", name));
                    self.refresh();
                }
                Ok(false) => self.set_error("Subscription not found"),
                Err(e) => self.set_error(&format!("Delete failed: {}", e)),
            }
        }
        self.confirm_delete = false;
    }

    fn toggle_selected_sub_enabled(&mut self) {
        let sub_id = match self.get_selected_tree_item() {
            Some(TreeItem::Sub { id, .. }) => Some(id),
            Some(TreeItem::Server { sub_index, .. }) => {
                self.subscriptions.get(sub_index).map(|s| s.id.clone())
            }
            None => None,
        };

        let Some(sub_id) = sub_id else { return };

        let mut subs = storage::load_subscriptions().unwrap_or_default();
        if let Some(sub) = subs.iter_mut().find(|s| s.id == sub_id) {
            let new_state = !sub.enabled;
            sub.enabled = new_state;
            let label = if new_state { "enabled" } else { "disabled" };
            match storage::save_subscriptions(&subs) {
                Ok(_) => {
                    self.set_info(&format!("Subscription {}", label));
                    self.refresh();
                }
                Err(e) => self.set_error(&format!("Save failed: {}", e)),
            }
        }
    }

    fn build_sub_tree(&self) -> Vec<TreeItem> {
        let mut items = Vec::new();
        for (i, sub) in self.subscriptions.iter().enumerate() {
            items.push(TreeItem::Sub {
                index: i,
                id: sub.id.clone(),
            });
            if self.expanded_subs.contains(&sub.id) && sub.profile_count > 0 {
                let servers: Vec<_> = self
                    .servers
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.subscription_id.as_deref() == Some(&sub.id))
                    .collect();
                for (server_index, server) in servers {
                    items.push(TreeItem::Server {
                        sub_index: i,
                        server_index,
                        server_id: server.id.clone(),
                    });
                }
            }
        }
        items
    }

    fn toggle_sub_expansion(&mut self) {
        if self.subscriptions.is_empty() {
            return;
        }
        let tree = self.build_sub_tree();
        if let Some(item) = tree.get(self.sub_selected) {
            match item {
                TreeItem::Sub { id, .. } => {
                    let sub = self.subscriptions.iter().find(|s| &s.id == id);
                    let has_servers = sub.map(|s| s.profile_count > 0).unwrap_or(false);
                    if has_servers {
                        if self.expanded_subs.contains(id) {
                            self.expanded_subs.remove(id);
                        } else {
                            self.expanded_subs.insert(id.clone());
                        }
                    }
                }
                TreeItem::Server { .. } => {}
            }
        }
    }

    fn get_selected_tree_item(&self) -> Option<TreeItem> {
        let tree = self.build_sub_tree();
        tree.get(self.sub_selected).cloned()
    }

    fn connect_selected_tree_server(&mut self) {
        if let Some(TreeItem::Server { server_id, .. }) = self.get_selected_tree_item() {
            if let Some(server) = self.servers.iter().find(|s| s.id == server_id) {
                let profile = server.clone();

                let config = match storage::load_config() {
                    Ok(c) => c,
                    Err(e) => {
                        self.set_error(&format!("Config error: {}", e));
                        return;
                    }
                };

                self.pending_action = Some(PendingAction::Connect(profile, config));
                self.set_info("Connecting...");
            }
        }
    }

    fn open_add_form(&mut self) {
        match self.active_tab {
            Tab::Servers => {
                self.server_form = Some(ServerForm::new());
                self.mode = Mode::ServerForm;
            }
            Tab::Subscriptions => {
                self.sub_form = Some(SubForm::new());
                self.mode = Mode::SubForm;
            }
            _ => {}
        }
        self.status_message = None;
    }

    fn open_edit_form(&mut self) {
        match self.active_tab {
            Tab::Servers => {
                if let Some(&idx) = self.display_indices.get(self.selected) {
                    if let Some(server) = self.servers.get(idx) {
                        self.server_form = Some(ServerForm::from_profile(server));
                        self.mode = Mode::ServerForm;
                    }
                }
            }
            Tab::Subscriptions => {
                let sub = match self.get_selected_tree_item() {
                    Some(TreeItem::Sub { index, .. }) => self.subscriptions.get(index),
                    Some(TreeItem::Server { sub_index, .. }) => self.subscriptions.get(sub_index),
                    None => None,
                };
                if let Some(sub) = sub {
                    self.sub_form = Some(SubForm::from_sub(sub));
                    self.mode = Mode::SubForm;
                }
            }
            _ => {}
        }
        self.status_message = None;
    }

    fn save_server_form(&mut self) {
        let form = match self.server_form.take() {
            Some(f) => f,
            None => return,
        };

        match form.to_profile() {
            Ok(profile) => {
                let label = profile.label();
                let is_edit = form.editing_id.is_some();

                if self.app_log_enabled {
                    if is_edit {
                        let old = form
                            .editing_id
                            .as_ref()
                            .and_then(|id| self.servers.iter().find(|s| &s.id == id));
                        if let Some(old) = old {
                            let mut changes = Vec::new();
                            if old.remarks != profile.remarks {
                                changes.push(format!(
                                    "remarks: '{}' → '{}'",
                                    old.remarks, profile.remarks
                                ));
                            }
                            if old.address != profile.address {
                                changes.push(format!(
                                    "address: {} → {}",
                                    old.address, profile.address
                                ));
                            }
                            if old.port != profile.port {
                                changes.push(format!("port: {} → {}", old.port, profile.port));
                            }
                            if old.password != profile.password {
                                changes.push("password: changed".to_string());
                            }
                            if old.network != profile.network {
                                changes.push(format!(
                                    "network: {} → {}",
                                    old.network, profile.network
                                ));
                            }
                            if old.stream_security != profile.stream_security {
                                changes.push(format!(
                                    "tls: {} → {}",
                                    old.stream_security, profile.stream_security
                                ));
                            }
                            if old.sni != profile.sni {
                                changes.push(format!("sni: {:?} → {:?}", old.sni, profile.sni));
                            }
                            let msg = if changes.is_empty() {
                                format!("Server '{}' saved (no changes)", label)
                            } else {
                                format!("Server '{}' edited: {}", label, changes.join(", "))
                            };
                            crate::services::app_logger::info("server_edited", &msg);
                        }
                    } else {
                        crate::services::app_logger::info(
                            "server_added",
                            &format!(
                                "Added server '{}' ({}:{})",
                                label, profile.address, profile.port
                            ),
                        );
                    }
                }

                let result = if is_edit {
                    storage::update_server(&profile).map(|_| ())
                } else {
                    storage::add_server(profile)
                };

                match result {
                    Ok(()) => {
                        let action = if is_edit { "Updated" } else { "Added" };
                        self.set_info(&format!("{} server '{}'", action, label));
                        self.refresh();
                    }
                    Err(e) => {
                        self.set_error(&format!("Save failed: {}", e));
                        self.server_form = Some(form);
                        return;
                    }
                }
            }
            Err(e) => {
                self.set_error(&format!("{}", e));
                self.server_form = Some(form);
                return;
            }
        }
        self.mode = Mode::Normal;
    }

    fn save_sub_form(&mut self) {
        let form = match self.sub_form.take() {
            Some(f) => f,
            None => return,
        };

        match form.to_sub() {
            Ok(sub) => {
                let name = sub.remarks.clone();
                let is_edit = form.editing_id.is_some();
                let new_sub_id = if !is_edit { Some(sub.id.clone()) } else { None };

                let result = if is_edit {
                    let mut subs = storage::load_subscriptions().unwrap_or_default();
                    if let Some(existing) = subs.iter_mut().find(|s| s.id == sub.id) {
                        existing.remarks = sub.remarks;
                        existing.url = sub.url;
                        existing.filter = sub.filter;
                    }
                    storage::save_subscriptions(&subs)
                } else {
                    storage::add_subscription(sub)
                };

                match result {
                    Ok(()) => {
                        if is_edit {
                            self.set_info(&format!("Updated subscription '{}'", name));
                            self.refresh();
                        } else if let Some(id) = new_sub_id {
                            self.refresh();
                            if let Some(index) = self.subscriptions.iter().position(|s| s.id == id)
                            {
                                self.sub_selected = index;
                                self.set_info(&format!("Added '{}' — fetching servers...", name));
                                if !self.sub_updating {
                                    self.update_selected_sub(false);
                                }
                            } else {
                                self.set_info(&format!("Added subscription '{}'", name));
                            }
                        }
                    }
                    Err(e) => {
                        self.set_error(&format!("Save failed: {}", e));
                        self.sub_form = Some(form);
                        return;
                    }
                }
            }
            Err(e) => {
                self.set_error(&format!("{}", e));
                self.sub_form = Some(form);
                return;
            }
        }
        self.mode = Mode::Normal;
    }

    fn cancel_form(&mut self) {
        self.server_form = None;
        self.sub_form = None;
        self.mode = Mode::Normal;
        self.status_message = None;
    }

    fn open_settings(&mut self) {
        let config = storage::load_config().unwrap_or_default();
        self.settings_form = Some(SettingsForm::from_config(&config));
        self.mode = Mode::Settings;
        self.status_message = None;
    }

    fn save_settings(&mut self) {
        let old_config = storage::load_config().unwrap_or_default();
        let form = match self.settings_form.take() {
            Some(f) => f,
            None => return,
        };

        match form.to_config() {
            Ok(config) => match storage::save_config(&config) {
                Ok(()) => {
                    let app_log_toggled =
                        old_config.logging.app_log_enabled != config.logging.app_log_enabled;
                    if app_log_toggled {
                        let _ = std::fs::File::create(crate::utils::paths::app_log_file());
                        self.app_log_lines.clear();
                    }
                    self.app_log_enabled = config.logging.app_log_enabled;
                    self.network_log_enabled = config.logging.network_log_enabled;
                    self.app_log_max_lines = config.logging.app_log_max_lines;
                    self.network_log_max_lines = config.logging.network_log_max_lines;
                    self.app_log_key_events = config.logging.app_log_key_events;
                    if !self.network_log_enabled {
                        self.network_log_visible = false;
                    }
                    if !self.app_log_enabled && self.active_tab == Tab::Logs {
                        self.active_tab = Tab::Servers;
                    }
                    if self.app_log_enabled {
                        let changes = settings_diff(&old_config, &config);
                        let msg = if changes.is_empty() {
                            "Settings saved (no changes)".to_string()
                        } else {
                            format!("Settings saved: {}", changes.join(", "))
                        };
                        crate::services::app_logger::info("settings_saved", &msg);
                    }
                    self.set_info("Settings saved");
                }
                Err(e) => {
                    self.set_error(&format!("Save failed: {}", e));
                    self.settings_form = Some(form);
                    return;
                }
            },
            Err(e) => {
                self.set_error(&format!("{}", e));
                self.settings_form = Some(form);
                return;
            }
        }
        self.mode = Mode::Normal;
    }

    fn cancel_settings(&mut self) {
        self.settings_form = None;
        self.mode = Mode::Normal;
        self.status_message = None;
    }

    fn reset_settings(&mut self) {
        let config = crate::models::app_config::AppConfig::default();
        match storage::save_config(&config) {
            Ok(()) => {
                self.settings_form = Some(SettingsForm::from_config(&config));
                self.set_info("Settings reset to defaults");
            }
            Err(e) => {
                self.set_error(&format!("Reset failed: {}", e));
            }
        }
    }

    fn refresh_log_buffers(&mut self) {
        let now = std::time::Instant::now();
        let throttle = std::time::Duration::from_secs(1);

        if now.duration_since(self.last_access_log_read) >= throttle {
            self.last_access_log_read = now;
            let path = crate::utils::paths::access_log_file();
            if path.exists() {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    let max = self.network_log_max_lines as usize;
                    let lines: Vec<String> = content
                        .lines()
                        .rev()
                        .take(max)
                        .map(|s| s.to_string())
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    self.access_log_lines = lines;
                }
            }
        }

        if self.active_tab == Tab::Logs && self.app_log_enabled {
            if now.duration_since(self.last_app_log_read) >= throttle {
                self.last_app_log_read = now;
                let path = crate::utils::paths::app_log_file();
                if path.exists() {
                    if let Ok(content) = std::fs::read_to_string(&path) {
                        let max = self.app_log_max_lines as usize;
                        let lines: Vec<String> = content
                            .lines()
                            .rev()
                            .take(max)
                            .map(|s| s.to_string())
                            .collect::<Vec<_>>()
                            .into_iter()
                            .rev()
                            .collect();
                        self.app_log_lines = lines;
                        if self.app_log_auto_scroll && !self.app_log_lines.is_empty() {
                            self.app_log_scroll =
                                (self.app_log_lines.len() as u16).saturating_sub(1);
                        }
                    }
                }
            }
        }
    }

    fn test_selected_latency(&mut self) {
        if self.latency_testing.is_some() {
            return;
        }
        let idx = match self.actual_server_index() {
            Some(i) => i,
            None => return,
        };
        let server = &self.servers[idx];
        let id = server.id.clone();
        let address = server.address.clone();
        let port = server.port;

        self.latency_testing = Some(id.clone());
        self.latency_results
            .insert(id.clone(), "testing...".to_string());
        self.set_info(&format!("Testing latency for {}...", server.label()));

        let (tx, rx) = mpsc::channel();
        self.latency_rx = Some(rx);

        std::thread::spawn(move || {
            use crate::services::speed_test;
            let result = match speed_test::tcp_ping_avg(&address, port, 3, 3000) {
                Some(ms) => format!("{}ms", ms),
                None => "timeout".to_string(),
            };
            let _ = tx.send((id, result));
        });
    }

    fn test_all_latency(&mut self) {
        if self.servers.is_empty() || self.latency_testing.is_some() {
            return;
        }

        // Mark all as testing
        let servers: Vec<(String, String, u16)> = self
            .servers
            .iter()
            .map(|s| (s.id.clone(), s.address.clone(), s.port))
            .collect();

        for (id, _, _) in &servers {
            self.latency_results
                .insert(id.clone(), "testing...".to_string());
        }

        // Use first server id as the "testing" sentinel
        self.latency_testing = Some("__all__".to_string());
        self.set_info(&format!(
            "Testing latency for {} server(s)...",
            servers.len()
        ));

        let (tx, rx) = mpsc::channel();
        self.latency_rx = Some(rx);

        std::thread::spawn(move || {
            use crate::services::speed_test;
            for (id, address, port) in servers {
                let result = match speed_test::tcp_ping_avg(&address, port, 3, 3000) {
                    Some(ms) => format!("{}ms", ms),
                    None => "timeout".to_string(),
                };
                let _ = tx.send((id, result));
            }
        });
    }

    fn test_tree_server_latency(&mut self) {
        if self.latency_testing.is_some() {
            return;
        }
        let server_id = match self.get_selected_tree_item() {
            Some(TreeItem::Server { server_id, .. }) => server_id,
            _ => return,
        };
        let server = match self.servers.iter().find(|s| s.id == server_id) {
            Some(s) => s,
            None => return,
        };
        let id = server.id.clone();
        let address = server.address.clone();
        let port = server.port;

        self.latency_testing = Some(id.clone());
        self.latency_results
            .insert(id.clone(), "testing...".to_string());
        self.set_info(&format!("Testing latency for {}...", server.label()));

        let (tx, rx) = mpsc::channel();
        self.latency_rx = Some(rx);

        std::thread::spawn(move || {
            use crate::services::speed_test;
            let result = match speed_test::tcp_ping_avg(&address, port, 3, 3000) {
                Some(ms) => format!("{}ms", ms),
                None => "timeout".to_string(),
            };
            let _ = tx.send((id, result));
        });
    }

    fn test_sub_servers_latency(&mut self) {
        if self.latency_testing.is_some() {
            return;
        }
        // Get the subscription ID from the selected tree item
        let sub_id = match self.get_selected_tree_item() {
            Some(TreeItem::Sub { id, .. }) => id,
            Some(TreeItem::Server { sub_index, .. }) => self
                .subscriptions
                .get(sub_index)
                .map(|s| s.id.clone())
                .unwrap_or_default(),
            None => return,
        };

        let servers: Vec<(String, String, u16)> = self
            .servers
            .iter()
            .filter(|s| s.subscription_id.as_deref() == Some(&sub_id))
            .map(|s| (s.id.clone(), s.address.clone(), s.port))
            .collect();

        if servers.is_empty() {
            return;
        }

        for (id, _, _) in &servers {
            self.latency_results
                .insert(id.clone(), "testing...".to_string());
        }

        self.latency_testing = Some("__all__".to_string());
        self.set_info(&format!(
            "Testing latency for {} server(s)...",
            servers.len()
        ));

        let (tx, rx) = mpsc::channel();
        self.latency_rx = Some(rx);

        std::thread::spawn(move || {
            use crate::services::speed_test;
            for (id, address, port) in servers {
                let result = match speed_test::tcp_ping_avg(&address, port, 3, 3000) {
                    Some(ms) => format!("{}ms", ms),
                    None => "timeout".to_string(),
                };
                let _ = tx.send((id, result));
            }
        });
    }

    fn poll_latency_messages(&mut self) {
        let rx = match self.latency_rx.take() {
            Some(rx) => rx,
            None => return,
        };

        let mut last_id = None;
        let mut last_result = None;
        let mut count = 0u32;
        while let Ok((id, result)) = rx.try_recv() {
            if self.app_log_enabled && result != "testing..." {
                let name = self
                    .servers
                    .iter()
                    .find(|s| s.id == id)
                    .map(|s| s.label())
                    .unwrap_or_else(|| id.clone());
                crate::services::app_logger::info(
                    "latency_result",
                    &format!("{}: {}", name, result),
                );
            }
            last_id = Some(id.clone());
            last_result = Some(result.clone());
            self.latency_results.insert(id, result);
            count += 1;
        }

        // Check if there are still pending results
        let still_testing = self.latency_results.values().any(|v| v == "testing...");
        if still_testing {
            self.latency_rx = Some(rx);
        } else if count > 0 {
            let testing_id = self.latency_testing.take();
            // Single server test: show the actual latency
            if testing_id.as_deref() != Some("__all__") {
                if let (Some(id), Some(result)) = (last_id, last_result) {
                    let name = self
                        .servers
                        .iter()
                        .find(|s| s.id == id)
                        .map(|s| s.label())
                        .unwrap_or_else(|| "server".to_string());
                    self.set_info_transient(
                        &format!("{}: {}", name, result),
                        std::time::Duration::from_secs(3),
                    );
                }
            } else {
                self.status_message = None;
            }
        } else {
            self.latency_testing = None;
        }
    }

    fn check_for_update(&mut self) {
        if self.update_checking
            || self.update_installing
            || self.geo_checking
            || self.geo_installing
            || self.singbox_checking
            || self.singbox_installing
        {
            return;
        }
        self.update_checking = true;
        self.geo_checking = true;
        self.singbox_checking = true;
        self.set_info("Checking for updates...");

        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);

        // Check installed xray version
        let tx1 = tx.clone();
        std::thread::spawn(move || {
            let ver = core_updater::get_installed_version();
            let _ = tx1.send(UpdateMsg::InstalledVersion(ver));
        });

        // Check latest xray version
        let tx2 = tx.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let result = rt.block_on(core_updater::fetch_latest_version());
            let _ = tx2.send(UpdateMsg::LatestVersion(result.map_err(|e| e.to_string())));
        });

        // Check latest geo files version
        let tx3 = tx.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let result = rt.block_on(core_updater::fetch_latest_geo_version());
            let _ = tx3.send(UpdateMsg::GeoLatestVersion(
                result.map_err(|e| e.to_string()),
            ));
        });

        // Check installed sing-box version
        let tx4 = tx.clone();
        std::thread::spawn(move || {
            let ver = crate::services::singbox_updater::get_installed_version();
            let _ = tx4.send(UpdateMsg::SingboxInstalledVersion(ver));
        });

        // Check latest sing-box version
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let result = rt.block_on(crate::services::singbox_updater::fetch_latest_version());
            let _ = tx.send(UpdateMsg::SingboxLatestVersion(
                result.map_err(|e| e.to_string()),
            ));
        });
    }

    fn install_update(&mut self) {
        if self.update_installing || self.update_checking {
            return;
        }
        self.update_installing = true;
        self.set_info("Installing xray-core...");

        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);

        std::thread::spawn(move || {
            let tx_progress = tx.clone();
            let rt = tokio::runtime::Runtime::new().unwrap();
            let result = rt.block_on(core_updater::install(None, move |msg| {
                let _ = tx_progress.send(UpdateMsg::Progress(msg));
            }));
            let _ = tx.send(UpdateMsg::InstallComplete(
                result.map_err(|e| e.to_string()),
            ));
        });
    }

    fn install_geo(&mut self) {
        if self.update_installing
            || self.geo_installing
            || self.update_checking
            || self.geo_checking
        {
            return;
        }
        self.geo_installing = true;
        self.set_info("Downloading geo files...");

        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);

        std::thread::spawn(move || {
            let tx_progress = tx.clone();
            let rt = tokio::runtime::Runtime::new().unwrap();
            let result = rt.block_on(core_updater::update_geo_files(move |msg| {
                let _ = tx_progress.send(UpdateMsg::Progress(msg));
            }));
            let _ = tx.send(UpdateMsg::GeoInstallComplete(
                result.map_err(|e| e.to_string()),
            ));
        });
    }

    fn install_singbox(&mut self) {
        if self.singbox_installing
            || self.singbox_checking
            || self.update_installing
            || self.geo_installing
        {
            return;
        }
        self.singbox_installing = true;
        self.set_info("Installing sing-box...");

        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);

        std::thread::spawn(move || {
            let tx_progress = tx.clone();
            let rt = tokio::runtime::Runtime::new().unwrap();
            let result = rt.block_on(crate::services::singbox_updater::install(
                None,
                move |msg| {
                    let _ = tx_progress.send(UpdateMsg::Progress(msg));
                },
            ));
            let _ = tx.send(UpdateMsg::SingboxInstallComplete(
                result.map_err(|e| e.to_string()),
            ));
        });
    }

    fn poll_update_messages(&mut self) {
        let rx = match self.update_rx.take() {
            Some(rx) => rx,
            None => return,
        };

        while let Ok(msg) = rx.try_recv() {
            match msg {
                UpdateMsg::InstalledVersion(ver) => {
                    self.installed_version = ver;
                }
                UpdateMsg::LatestVersion(result) => {
                    self.update_checking = false;
                    self.xray_last_checked = Some(chrono::Local::now());
                    match result {
                        Ok(ver) => self.latest_version = Some(ver),
                        Err(e) => self.set_error(&format!("xray check failed: {}", e)),
                    }
                    if !self.geo_checking {
                        self.set_info_transient(
                            "Version check complete",
                            std::time::Duration::from_secs(3),
                        );
                    }
                }
                UpdateMsg::GeoLatestVersion(result) => {
                    self.geo_checking = false;
                    self.geo_last_checked = Some(chrono::Local::now());
                    match result {
                        Ok(ver) => self.geo_latest_version = Some(ver),
                        Err(e) => self.set_error(&format!("Geo check failed: {}", e)),
                    }
                    if !self.update_checking {
                        self.set_info_transient(
                            "Version check complete",
                            std::time::Duration::from_secs(3),
                        );
                    }
                }
                UpdateMsg::Progress(msg) => {
                    self.download_status = Some(msg.clone());
                    self.set_info(&msg);
                }
                UpdateMsg::InstallComplete(result) => {
                    self.update_installing = false;
                    self.download_status = None;
                    match result {
                        Ok(tag) => {
                            self.installed_version = core_updater::get_installed_version();
                            self.latest_version = Some(tag);
                            self.set_info_transient(
                                "xray-core installed successfully",
                                std::time::Duration::from_secs(4),
                            );
                        }
                        Err(e) => {
                            self.status_message =
                                Some(StatusMessage::Error(format!("Install failed: {}", e)));
                        }
                    }
                }
                UpdateMsg::GeoInstallComplete(result) => {
                    self.geo_installing = false;
                    self.download_status = None;
                    match result {
                        Ok(tag) => {
                            self.geo_installed = core_updater::get_geo_files_status();
                            self.geo_latest_version = Some(tag);
                            self.set_info_transient(
                                "Geo files updated successfully",
                                std::time::Duration::from_secs(4),
                            );
                        }
                        Err(e) => {
                            self.status_message =
                                Some(StatusMessage::Error(format!("Geo update failed: {}", e)));
                        }
                    }
                }
                UpdateMsg::SingboxInstalledVersion(ver) => {
                    self.singbox_installed_version = ver;
                }
                UpdateMsg::SingboxLatestVersion(result) => {
                    self.singbox_checking = false;
                    self.singbox_last_checked = Some(chrono::Local::now());
                    match result {
                        Ok(ver) => self.singbox_latest_version = Some(ver),
                        Err(e) => self.set_error(&format!("sing-box check failed: {}", e)),
                    }
                }
                UpdateMsg::SingboxInstallComplete(result) => {
                    self.singbox_installing = false;
                    self.download_status = None;
                    match result {
                        Ok(tag) => {
                            self.singbox_installed_version =
                                crate::services::singbox_updater::get_installed_version();
                            self.singbox_latest_version = Some(tag);
                            self.set_info_transient(
                                "sing-box installed successfully",
                                std::time::Duration::from_secs(4),
                            );
                        }
                        Err(e) => {
                            self.status_message = Some(StatusMessage::Error(format!(
                                "sing-box install failed: {}",
                                e
                            )));
                        }
                    }
                }
            }
        }

        // Keep receiver alive as long as any operation is in progress
        if self.update_checking
            || self.geo_checking
            || self.update_installing
            || self.geo_installing
        {
            self.update_rx = Some(rx);
        }
    }

    fn check_ip(&mut self) {
        if self.ip_rx.is_some() {
            return;
        }
        let proxy_port = if self.connected_pid.is_some() {
            let port = storage::load_config()
                .map(|c| c.inbound.socks_port)
                .unwrap_or(10808);
            Some(port)
        } else {
            None
        };
        let label = if proxy_port.is_some() {
            "proxy"
        } else {
            "direct"
        };
        self.set_info(&format!("Checking IP via {}...", label));
        let (tx, rx) = mpsc::channel();
        self.ip_rx = Some(rx);
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let result = rt.block_on(crate::services::ip_check::check_ip(proxy_port));
            let _ = tx.send(result.map(|i| i.display()).map_err(|e| e.to_string()));
        });
    }

    fn poll_ip_check(&mut self) {
        let rx = match self.ip_rx.take() {
            Some(r) => r,
            None => return,
        };
        match rx.try_recv() {
            Ok(Ok(display)) => {
                self.set_info_transient(
                    &format!("IP: {}", display),
                    std::time::Duration::from_secs(8),
                );
            }
            Ok(Err(e)) => {
                self.set_error(&format!("IP check failed: {}", e));
            }
            Err(mpsc::TryRecvError::Empty) => {
                self.ip_rx = Some(rx);
            }
            Err(mpsc::TryRecvError::Disconnected) => {}
        }
    }

    fn http_ping(&mut self) {
        if self.http_ping_rx.is_some() {
            return;
        }
        if self.connected_pid.is_none() {
            self.set_info("Not connected — HTTP ping requires an active proxy");
            return;
        }
        let config = match storage::load_config() {
            Ok(c) => c,
            Err(_) => return,
        };
        let socks_port = config.inbound.socks_port;
        let url = config.ping.effective_url().to_string();
        let timeout = config.ping.http_ping_timeout_secs;
        self.set_info(&format!("HTTP ping → {}...", url));
        let (tx, rx) = mpsc::channel();
        self.http_ping_rx = Some(rx);
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let result = rt.block_on(crate::services::speed_test::http_ping(
                socks_port, &url, timeout,
            ));
            let _ = tx.send(result.map_err(|e| e.to_string()));
        });
    }

    fn poll_http_ping(&mut self) {
        let rx = match self.http_ping_rx.take() {
            Some(r) => r,
            None => return,
        };
        match rx.try_recv() {
            Ok(Ok(ms)) => {
                self.set_info_transient(
                    &format!("HTTP ping: {}ms (through proxy)", ms),
                    std::time::Duration::from_secs(5),
                );
            }
            Ok(Err(e)) => {
                self.set_error(&format!("HTTP ping failed: {}", e));
            }
            Err(mpsc::TryRecvError::Empty) => {
                self.http_ping_rx = Some(rx);
            }
            Err(mpsc::TryRecvError::Disconnected) => {}
        }
    }

    fn set_info(&mut self, msg: &str) {
        self.status_message = Some(StatusMessage::Info(msg.to_string()));
        self.status_expires_at = None;
    }

    fn set_info_transient(&mut self, msg: &str, duration: std::time::Duration) {
        self.status_message = Some(StatusMessage::Info(msg.to_string()));
        self.status_expires_at = Some(std::time::Instant::now() + duration);
    }

    fn set_error(&mut self, msg: &str) {
        if self.app_log_enabled {
            crate::services::app_logger::error("error", msg);
        }
        self.status_message = Some(StatusMessage::Error(msg.to_string()));
        self.status_expires_at = None;
    }

    fn cache_rulesets(&mut self) {
        match storage::load_routing_rulesets() {
            Ok(rulesets) => {
                self.ruleset_cache = rulesets.into_iter().map(|r| (r.id, r.remarks)).collect();
            }
            Err(_) => {
                // Cache remains as-is on error; status bar uses empty string fallback
                self.ruleset_cache.clear();
            }
        }
    }

    fn open_ruleset_selector(&mut self) {
        match storage::load_routing_rulesets() {
            Ok(rulesets) => {
                if rulesets.is_empty() {
                    self.set_error("No rulesets available");
                    return;
                }
                self.ruleset_list = rulesets.into_iter().map(|r| (r.id, r.remarks)).collect();
                self.ruleset_selected = 0;
                self.mode = Mode::RulesetSelector;
            }
            Err(e) => self.set_error(&format!("Failed to load rulesets: {}", e)),
        }
    }

    fn check_status_expiry(&mut self) {
        if let Some(expires_at) = self.status_expires_at {
            if std::time::Instant::now() >= expires_at {
                self.status_message = None;
                self.status_expires_at = None;
            }
        }
    }

    fn update_selected_sub(&mut self, use_proxy: bool) {
        if self.subscriptions.is_empty() || self.sub_updating {
            return;
        }

        let sub = match self.get_selected_tree_item() {
            Some(TreeItem::Sub { index, .. }) => self.subscriptions.get(index).cloned(),
            Some(TreeItem::Server { sub_index, .. }) => self.subscriptions.get(sub_index).cloned(),
            None => None,
        };

        let Some(sub) = sub else { return };

        if !sub.enabled {
            self.set_info("Subscription is disabled");
            return;
        }
        self.sub_updating = true;
        let proxy_label = if use_proxy { " (via proxy)" } else { "" };
        if self.app_log_enabled {
            crate::services::app_logger::info(
                "sub_update_start",
                &format!("Updating subscription '{}'{}", sub.remarks, proxy_label),
            );
        }
        self.set_info(&format!("Updating '{}'{}...", sub.remarks, proxy_label));

        let proxy_port = if use_proxy {
            Some(
                storage::load_config()
                    .unwrap_or_default()
                    .inbound
                    .socks_port,
            )
        } else {
            None
        };

        let (tx, rx) = mpsc::channel();
        self.sub_update_rx = Some(rx);

        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let mut sub = sub;
            let result = rt.block_on(crate::services::subscription::update_subscription(
                &mut sub, proxy_port,
            ));
            match result {
                Ok(count) => {
                    // Save updated subscription metadata
                    if let Ok(mut subs) = storage::load_subscriptions() {
                        if let Some(existing) = subs.iter_mut().find(|s| s.id == sub.id) {
                            existing.last_updated = sub.last_updated;
                            existing.profile_count = sub.profile_count;
                        }
                        let _ = storage::save_subscriptions(&subs);
                    }
                    let _ = tx.send(SubUpdateMsg::Progress(sub.remarks, Ok(count)));
                }
                Err(e) => {
                    let _ = tx.send(SubUpdateMsg::Progress(sub.remarks, Err(e.to_string())));
                }
            }
            let _ = tx.send(SubUpdateMsg::Done);
        });
    }

    fn update_all_subs(&mut self, use_proxy: bool) {
        if self.subscriptions.is_empty() || self.sub_updating {
            return;
        }
        let subs: Vec<SubItem> = self
            .subscriptions
            .iter()
            .filter(|s| s.enabled)
            .cloned()
            .collect();
        if subs.is_empty() {
            self.set_info("No enabled subscriptions to update");
            return;
        }
        self.sub_updating = true;
        let proxy_label = if use_proxy { " (via proxy)" } else { "" };
        if self.app_log_enabled {
            crate::services::app_logger::info(
                "sub_update_all_start",
                &format!("Updating {} subscription(s){}", subs.len(), proxy_label),
            );
        }
        self.set_info(&format!(
            "Updating {} subscription(s){}...",
            subs.len(),
            proxy_label
        ));

        let proxy_port = if use_proxy {
            Some(
                storage::load_config()
                    .unwrap_or_default()
                    .inbound
                    .socks_port,
            )
        } else {
            None
        };

        let (tx, rx) = mpsc::channel();
        self.sub_update_rx = Some(rx);

        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let mut all_subs_meta: Vec<(String, Option<i64>, usize)> = Vec::new();

            for mut sub in subs {
                let result = rt.block_on(crate::services::subscription::update_subscription(
                    &mut sub, proxy_port,
                ));
                match result {
                    Ok(count) => {
                        all_subs_meta.push((sub.id.clone(), sub.last_updated, sub.profile_count));
                        let _ = tx.send(SubUpdateMsg::Progress(sub.remarks, Ok(count)));
                    }
                    Err(e) => {
                        let _ = tx.send(SubUpdateMsg::Progress(sub.remarks, Err(e.to_string())));
                    }
                }
            }

            // Save all updated subscription metadata at once
            if let Ok(mut stored_subs) = storage::load_subscriptions() {
                for (id, last_updated, profile_count) in all_subs_meta {
                    if let Some(existing) = stored_subs.iter_mut().find(|s| s.id == id) {
                        existing.last_updated = last_updated;
                        existing.profile_count = profile_count;
                    }
                }
                let _ = storage::save_subscriptions(&stored_subs);
            }

            let _ = tx.send(SubUpdateMsg::Done);
        });
    }

    fn poll_sub_update_messages(&mut self) {
        let rx = match self.sub_update_rx.take() {
            Some(rx) => rx,
            None => return,
        };

        let mut last_msg: Option<String> = None;
        let mut done = false;

        while let Ok(msg) = rx.try_recv() {
            match msg {
                SubUpdateMsg::Progress(name, result) => {
                    let summary = match &result {
                        Ok(count) => format!("'{}': {} servers", name, count),
                        Err(e) => format!("'{}': failed — {}", name, e),
                    };
                    if self.app_log_enabled {
                        match &result {
                            Ok(count) => crate::services::app_logger::info(
                                "sub_update_result",
                                &format!("'{}' updated: {} servers fetched", name, count),
                            ),
                            Err(e) => crate::services::app_logger::error(
                                "sub_update_result",
                                &format!("'{}' failed: {}", name, e),
                            ),
                        }
                    }
                    last_msg = Some(summary);
                }
                SubUpdateMsg::Done => {
                    done = true;
                }
            }
        }

        if let Some(msg) = last_msg {
            if done {
                self.set_info(&format!("Update complete — {}", msg));
            } else {
                self.set_info(&format!("Updated {}", msg));
            }
        }

        if done {
            self.sub_updating = false;
            self.refresh();
        } else {
            self.sub_update_rx = Some(rx);
        }
    }

    fn start_traffic_poller(&mut self, stats_api_port: u16) {
        let xray_bin = match process::find_xray_binary(
            storage::load_config()
                .ok()
                .as_ref()
                .and_then(|c| c.core.xray_path.as_deref()),
        ) {
            Ok(p) => p,
            Err(_) => return, // no binary found, traffic display stays at "--"
        };
        self.traffic_up = 0;
        self.traffic_down = 0;
        let (tx, rx) = mpsc::channel::<TrafficMsg>();
        self.traffic_rx = Some(rx);

        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let Ok(out) = std::process::Command::new(&xray_bin)
                .args([
                    "api",
                    "statsquery",
                    &format!("--server=127.0.0.1:{}", stats_api_port),
                ])
                .output()
            else {
                break;
            };
            let text = String::from_utf8_lossy(&out.stdout);
            let (up, down) = parse_traffic_stats(&text);
            if tx.send(TrafficMsg::Stats(up, down)).is_err() {
                break; // receiver dropped (disconnected)
            }
        });
    }

    fn poll_traffic_messages(&mut self) {
        let rx = match self.traffic_rx.take() {
            Some(rx) => rx,
            None => return,
        };

        let mut latest: Option<(u64, u64)> = None;
        while let Ok(TrafficMsg::Stats(up, down)) = rx.try_recv() {
            latest = Some((up, down));
        }

        if let Some((up, down)) = latest {
            // Check if change exceeds threshold (100 bytes)
            let up_diff = (up as i64 - self.traffic_up as i64).unsigned_abs();
            let down_diff = (down as i64 - self.traffic_down as i64).unsigned_abs();

            if up_diff > 100 || down_diff > 100 {
                // Start animation from current display values
                self.traffic_animation_from_up = self.display_traffic_up;
                self.traffic_animation_from_down = self.display_traffic_down;
                self.traffic_animation_start = Some(std::time::Instant::now());
            }

            self.traffic_up = up;
            self.traffic_down = down;
        }

        // Keep receiver alive only while connected
        if self.connected_pid.is_some() {
            self.traffic_rx = Some(rx);
        }
    }

    fn update_traffic_animation(&mut self) {
        // If no animation in progress, display values match target
        let start = match self.traffic_animation_start {
            Some(s) => s,
            None => {
                self.display_traffic_up = self.traffic_up;
                self.display_traffic_down = self.traffic_down;
                return;
            }
        };

        let elapsed = start.elapsed().as_millis() as u64;
        const ANIMATION_DURATION_MS: u64 = 500;

        if elapsed >= ANIMATION_DURATION_MS {
            // Animation complete - snap to target
            self.display_traffic_up = self.traffic_up;
            self.display_traffic_down = self.traffic_down;
            self.traffic_animation_start = None;
            return;
        }

        // Ease-out cubic: fast start, slow end
        let progress = elapsed as f64 / ANIMATION_DURATION_MS as f64;
        let eased = 1.0 - (1.0 - progress).powi(3);

        // Interpolate from start values to target
        let from_up = self.traffic_animation_from_up as i64;
        let from_down = self.traffic_animation_from_down as i64;
        let target_up = self.traffic_up as i64;
        let target_down = self.traffic_down as i64;

        self.display_traffic_up = (from_up + ((target_up - from_up) as f64 * eased) as i64) as u64;
        self.display_traffic_down =
            (from_down + ((target_down - from_down) as f64 * eased) as i64) as u64;
    }

    fn execute_pending_action(&mut self) {
        let action = match self.pending_action.take() {
            Some(a) => a,
            None => return,
        };
        match action {
            PendingAction::Connect(profile, config) => self.do_connect(profile, config),
            PendingAction::Disconnect => self.do_disconnect(),
        }
    }

    fn check_connection_liveness(&mut self) {
        if self.connected_pid.is_none() {
            return;
        }
        if self.last_liveness_check.elapsed() < std::time::Duration::from_secs(3) {
            return;
        }
        self.last_liveness_check = std::time::Instant::now();

        if manager::get_running_core().is_none() {
            let core_label = self
                .connected_core_type
                .map(|c| c.to_string())
                .unwrap_or_else(|| "core".to_string());
            self.connected_server_id = None;
            self.connected_pid = None;
            self.connected_core_type = None;
            self.traffic_rx = None;
            self.traffic_up = 0;
            self.traffic_down = 0;
            self.set_error(&format!("Connection lost: {} process exited", core_label));
        }
    }

    fn paste_servers_from_clipboard(&mut self) {
        use arboard::Clipboard;

        let text = match Clipboard::new() {
            Ok(mut cb) => match cb.get_text() {
                Ok(t) => t,
                Err(e) => {
                    self.set_error(&format!("Clipboard read failed: {}", e));
                    return;
                }
            },
            Err(e) => {
                self.set_error(&format!("Clipboard not available: {}", e));
                return;
            }
        };

        // Check for raw JSON outbound (single object with "protocol" or "type")
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(text.trim()) {
            if json.is_object() {
                if let Some(raw_type) = detect_raw_json_type(&json) {
                    self.save_raw_config_to_selected(&json, raw_type);
                    return;
                }
            }
        }

        let result = crate::services::config_parser::parse_from_clipboard(&text, &self.servers);

        let mut imported = 0;
        for profile in result.imported {
            match storage::add_server(profile) {
                Ok(_) => imported += 1,
                Err(e) => {
                    self.set_error(&format!("Failed to save: {}", e));
                    return;
                }
            }
        }

        let mut msg = format!("Imported {} server(s)", imported);
        if !result.duplicates.is_empty() {
            msg.push_str(&format!(" ({} duplicate(s))", result.duplicates.len()));
        }
        if !result.errors.is_empty() {
            msg.push_str(&format!(" ({} error(s))", result.errors.len()));
        }

        self.set_info(&msg);
        self.refresh();
    }

    fn save_raw_config_to_selected(&mut self, json: &serde_json::Value, raw_type: &str) {
        let idx = match self.actual_server_index() {
            Some(i) => i,
            None => {
                self.set_error("No server selected to attach raw config to");
                return;
            }
        };

        let server_name = self.servers[idx].label();
        match raw_type {
            "xray" => {
                self.servers[idx].raw_xray = Some(json.clone());
                self.servers[idx].updated_at = chrono::Utc::now().timestamp();
            }
            "singbox" => {
                self.servers[idx].raw_singbox = Some(json.clone());
                self.servers[idx].updated_at = chrono::Utc::now().timestamp();
            }
            _ => return,
        }

        if let Err(e) = storage::save_servers(&self.servers) {
            self.set_error(&format!("Failed to save: {}", e));
            return;
        }

        self.set_info_transient(
            &format!("Raw {} config saved for '{}'", raw_type, server_name),
            std::time::Duration::from_secs(3),
        );
    }

    fn paste_subscription_from_clipboard(&mut self) {
        use arboard::Clipboard;

        let text = match Clipboard::new() {
            Ok(mut cb) => match cb.get_text() {
                Ok(t) => t,
                Err(e) => {
                    self.set_error(&format!("Clipboard read failed: {}", e));
                    return;
                }
            },
            Err(e) => {
                self.set_error(&format!("Clipboard not available: {}", e));
                return;
            }
        };

        let url = text.trim();
        if !url.starts_with("http://") && !url.starts_with("https://") {
            self.set_error("Clipboard does not contain a valid URL");
            return;
        }

        let sub = SubItem::new(url.to_string(), "Imported".to_string());
        match storage::add_subscription(sub) {
            Ok(_) => {
                self.set_info("Subscription added from clipboard");
                self.refresh();
            }
            Err(e) => {
                self.set_error(&format!("Failed to add subscription: {}", e));
            }
        }
    }
}

pub fn run() -> Result<()> {
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        original_hook(panic_info);
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new()?;

    // Start traffic poller if already connected on startup
    if app.connected_pid.is_some() {
        let config = storage::load_config().unwrap_or_default();
        let stats_api_port = config.core.stats_api_port;
        app.start_traffic_poller(stats_api_port);
    }

    loop {
        terminal.draw(|f| ui(f, &mut app))?;

        // Execute deferred blocking actions after draw so status message renders first
        app.execute_pending_action();

        // Poll async messages
        app.poll_latency_messages();
        app.poll_update_messages();
        app.poll_sub_update_messages();
        app.poll_traffic_messages();
        app.poll_ip_check();
        app.poll_http_ping();
        app.update_traffic_animation();
        app.check_connection_liveness();
        app.check_status_expiry();
        app.refresh_log_buffers();

        if event::poll(std::time::Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }

                let modifiers = key.modifiers;

                match app.mode {
                    Mode::Normal => handle_normal_input(&mut app, key.code, modifiers),
                    Mode::ServerForm => handle_server_form_input(&mut app, key.code, modifiers),
                    Mode::SubForm => handle_sub_form_input(&mut app, key.code, modifiers),
                    Mode::Settings => handle_settings_input(&mut app, key.code),
                    Mode::Search => handle_search_input(&mut app, key.code),
                    Mode::RulesetSelector => handle_ruleset_selector_input(&mut app, key.code),
                }
            }
        }

        if app.should_quit {
            break;
        }
    }

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;

    Ok(())
}

fn format_key(key: KeyCode, modifiers: KeyModifiers) -> String {
    let ctrl = modifiers.contains(KeyModifiers::CONTROL);
    let shift = modifiers.contains(KeyModifiers::SHIFT);
    let alt = modifiers.contains(KeyModifiers::ALT);

    let key_str = match key {
        KeyCode::Char(c) => {
            if c == ' ' {
                "Space".to_string()
            } else {
                c.to_string()
            }
        }
        KeyCode::Enter => "Enter".to_string(),
        KeyCode::Esc => "Esc".to_string(),
        KeyCode::Tab => "Tab".to_string(),
        KeyCode::BackTab => "Shift+Tab".to_string(),
        KeyCode::Backspace => "Backspace".to_string(),
        KeyCode::Delete => "Delete".to_string(),
        KeyCode::Up => "Up".to_string(),
        KeyCode::Down => "Down".to_string(),
        KeyCode::Left => "Left".to_string(),
        KeyCode::Right => "Right".to_string(),
        KeyCode::Home => "Home".to_string(),
        KeyCode::End => "End".to_string(),
        KeyCode::PageUp => "PageUp".to_string(),
        KeyCode::PageDown => "PageDown".to_string(),
        KeyCode::F(n) => format!("F{}", n),
        _ => format!("{:?}", key),
    };

    let mut parts = Vec::new();
    if ctrl {
        parts.push("Ctrl".to_string());
    }
    if alt {
        parts.push("Alt".to_string());
    }
    if shift && !matches!(key, KeyCode::BackTab | KeyCode::Char(_)) {
        parts.push("Shift".to_string());
    }
    parts.push(key_str);
    parts.join("+")
}

fn log_key(app: &App, key: KeyCode, modifiers: KeyModifiers, mode: &str, extra: &str) {
    if !app.app_log_enabled || !app.app_log_key_events {
        return;
    }
    let key_str = format_key(key, modifiers);
    let tab = format!("{:?}", app.active_tab);
    let msg = if extra.is_empty() {
        format!("Key '{}' | tab={} mode={}", key_str, tab, mode)
    } else {
        format!("Key '{}' | tab={} mode={} | {}", key_str, tab, mode, extra)
    };
    crate::services::app_logger::info("user_input", &msg);
}

fn handle_normal_input(app: &mut App, key: KeyCode, modifiers: KeyModifiers) {
    let extra = format!("selected={}", app.selected);
    log_key(app, key, modifiers, "Normal", &extra);

    // Handle Ctrl+V for paste
    if key == KeyCode::Char('v') && modifiers.contains(KeyModifiers::CONTROL) {
        match app.active_tab {
            Tab::Servers => app.paste_servers_from_clipboard(),
            Tab::Subscriptions => app.paste_subscription_from_clipboard(),
            _ => {}
        }
        return;
    }

    // Handle Ctrl+U for update selected subscription with proxy
    if key == KeyCode::Char('u') && modifiers.contains(KeyModifiers::CONTROL) {
        if app.active_tab == Tab::Subscriptions {
            app.update_selected_sub(true);
        }
        return;
    }

    // Handle Ctrl+R for latency test (selected server)
    if key == KeyCode::Char('r') && modifiers.contains(KeyModifiers::CONTROL) {
        match app.active_tab {
            Tab::Servers => {
                if app.app_log_enabled {
                    let server_label = app
                        .actual_server_index()
                        .and_then(|i| app.servers.get(i))
                        .map(|s| s.label())
                        .unwrap_or_else(|| "none".to_string());
                    crate::services::app_logger::info(
                        "latency_test",
                        &format!("Latency test started for '{}'", server_label),
                    );
                }
                app.test_selected_latency();
            }
            Tab::Subscriptions => app.test_tree_server_latency(),
            _ => {}
        }
        return;
    }

    // Handle Ctrl+T for test all servers latency
    if key == KeyCode::Char('t') && modifiers.contains(KeyModifiers::CONTROL) {
        match app.active_tab {
            Tab::Servers => {
                if app.app_log_enabled {
                    crate::services::app_logger::info(
                        "latency_test_all",
                        &format!(
                            "Latency test all started ({} servers)",
                            app.display_indices.len()
                        ),
                    );
                }
                app.test_all_latency();
            }
            Tab::Subscriptions => app.test_sub_servers_latency(),
            _ => {}
        }
        return;
    }

    // Handle Ctrl+P for HTTP ping through proxy
    if key == KeyCode::Char('p') && modifiers.contains(KeyModifiers::CONTROL) {
        if app.active_tab == Tab::Servers {
            app.http_ping();
        }
        return;
    }

    match key {
        KeyCode::Char('q') => app.should_quit = true,
        KeyCode::Tab => app.next_tab(),
        KeyCode::BackTab => app.prev_tab(),
        KeyCode::Down | KeyCode::Char('j') => {
            if app.active_tab == Tab::Logs {
                app.app_log_auto_scroll = false;
                app.app_log_scroll = app.app_log_scroll.saturating_add(1);
            } else {
                app.select_next();
            }
        }
        KeyCode::Up | KeyCode::Char('k') => {
            if app.active_tab == Tab::Logs {
                app.app_log_auto_scroll = false;
                app.app_log_scroll = app.app_log_scroll.saturating_sub(1);
            } else {
                app.select_prev();
            }
        }
        KeyCode::Char('r') => {
            if app.active_tab == Tab::Logs {
                // Force refresh app log
                app.last_app_log_read = std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_secs(2))
                    .unwrap_or(std::time::Instant::now());
                app.refresh_log_buffers();
            } else {
                app.refresh();
            }
        }
        KeyCode::Enter => {
            if app.active_tab == Tab::Servers {
                app.connect_selected();
            } else if app.active_tab == Tab::Subscriptions {
                app.toggle_sub_expansion();
            }
        }
        KeyCode::Char('c') => {
            if app.active_tab == Tab::Servers {
                app.connect_selected();
            } else if app.active_tab == Tab::Subscriptions {
                app.connect_selected_tree_server();
            }
        }
        KeyCode::Char('d') => {
            if app.active_tab == Tab::Servers || app.active_tab == Tab::Subscriptions {
                app.disconnect();
            }
        }
        KeyCode::Backspace => {
            if app.active_tab == Tab::Subscriptions {
                if let Some(TreeItem::Sub { id, .. }) = app.get_selected_tree_item() {
                    app.expanded_subs.remove(&id);
                }
            }
        }
        KeyCode::Char('u') => match app.active_tab {
            Tab::Update => app.check_for_update(),
            Tab::Subscriptions => app.update_selected_sub(false),
            _ => {}
        },
        KeyCode::Char('U') => {
            if app.active_tab == Tab::Subscriptions {
                app.update_all_subs(false);
            }
        }
        KeyCode::Char('i') => {
            if app.active_tab == Tab::Update {
                match app.update_selected_item {
                    0 => app.install_update(),
                    1 => app.install_geo(),
                    2 => app.install_singbox(),
                    _ => {}
                }
            } else if app.active_tab == Tab::Servers {
                app.check_ip();
            }
        }
        KeyCode::Char('t') => {
            if app.active_tab == Tab::Servers {
                app.toggle_tun_mode();
            }
        }
        KeyCode::Char('1') => {
            if app.active_tab == Tab::Servers {
                app.set_routing_mode(crate::models::app_config::RoutingMode::Rule);
            }
        }
        KeyCode::Char('2') => {
            if app.active_tab == Tab::Servers {
                app.set_routing_mode(crate::models::app_config::RoutingMode::Global);
            }
        }
        KeyCode::Char('3') => {
            if app.active_tab == Tab::Servers {
                app.set_routing_mode(crate::models::app_config::RoutingMode::Direct);
            }
        }
        KeyCode::Char('x') => app.delete_selected(),
        KeyCode::Char('a') => app.open_add_form(),
        KeyCode::Char('e') => {
            if app.active_tab == Tab::Settings {
                app.open_settings();
            } else {
                app.open_edit_form();
            }
        }
        KeyCode::Char('g') | KeyCode::Home => {
            if app.active_tab == Tab::Logs {
                app.app_log_auto_scroll = false;
                app.app_log_scroll = 0;
            } else {
                app.selected = 0;
                app.sub_selected = 0;
                app.servers_table_state.select(Some(0));
                app.subs_table_state.select(Some(0));
                app.confirm_delete = false;
            }
        }
        KeyCode::Char('G') | KeyCode::End => {
            if app.active_tab == Tab::Logs {
                app.app_log_auto_scroll = true;
                app.app_log_scroll = app.app_log_lines.len().saturating_sub(1) as u16;
            } else {
                if !app.display_indices.is_empty() && app.active_tab == Tab::Servers {
                    app.selected = app.display_indices.len() - 1;
                    app.servers_table_state.select(Some(app.selected));
                }
                if !app.subscriptions.is_empty() && app.active_tab == Tab::Subscriptions {
                    let tree = app.build_sub_tree();
                    app.sub_selected = tree.len().saturating_sub(1);
                    app.subs_table_state.select(Some(app.sub_selected));
                }
                app.confirm_delete = false;
            }
        }
        KeyCode::Char(' ') => {
            if app.active_tab == Tab::Subscriptions {
                app.toggle_selected_sub_enabled();
            }
        }
        KeyCode::Char('/') => {
            if app.active_tab == Tab::Servers {
                app.search_query.clear();
                app.compute_display_indices();
                app.mode = Mode::Search;
            }
        }
        KeyCode::Char('s') => {
            if app.active_tab == Tab::Servers {
                app.sort_mode = app.sort_mode.next();
                app.compute_display_indices();
                app.set_info_transient(
                    &format!("Sort: {}", app.sort_mode.label()),
                    std::time::Duration::from_secs(2),
                );
            }
        }
        KeyCode::Char('R') => {
            if app.active_tab == Tab::Servers {
                app.open_ruleset_selector();
            }
        }
        KeyCode::Char('C') => {
            if app.active_tab == Tab::Servers {
                app.cycle_core_override();
            }
        }
        KeyCode::Char('l') => {
            if app.network_log_enabled {
                app.network_log_visible = !app.network_log_visible;
                if app.app_log_enabled {
                    crate::services::app_logger::info(
                        "xray_log_toggle",
                        if app.network_log_visible {
                            "Xray log panel shown"
                        } else {
                            "Xray log panel hidden"
                        },
                    );
                }
            }
        }
        KeyCode::Esc => {
            app.confirm_delete = false;
            app.status_message = None;
        }
        _ => {}
    }
}

fn handle_server_form_input(app: &mut App, key: KeyCode, modifiers: KeyModifiers) {
    let field = app
        .server_form
        .as_ref()
        .map(|f| {
            format!(
                "field={} ({})",
                f.active_field,
                SERVER_FIELD_NAMES.get(f.active_field).unwrap_or(&"?")
            )
        })
        .unwrap_or_default();
    log_key(app, key, modifiers, "ServerForm", &field);

    // Ctrl+S or Ctrl+Enter = save from any position
    if modifiers.contains(KeyModifiers::CONTROL)
        && (key == KeyCode::Char('s') || key == KeyCode::Enter)
    {
        app.save_server_form();
        return;
    }

    let form = match app.server_form.as_mut() {
        Some(f) => f,
        None => return,
    };

    match key {
        KeyCode::Esc => app.cancel_form(),
        KeyCode::F(2) => app.save_server_form(),
        KeyCode::Down | KeyCode::Tab => {
            form.active_field = (form.active_field + 1) % SERVER_FIELD_COUNT;
        }
        KeyCode::Up | KeyCode::BackTab => {
            form.active_field = form
                .active_field
                .checked_sub(1)
                .unwrap_or(SERVER_FIELD_COUNT - 1);
        }
        KeyCode::Left => {
            if form.is_dropdown_field() {
                form.cycle_dropdown(false);
            }
        }
        KeyCode::Right => {
            if form.is_dropdown_field() {
                form.cycle_dropdown(true);
            }
        }
        KeyCode::Enter => {
            if form.is_dropdown_field() {
                form.cycle_dropdown(true);
            } else {
                // Save on Enter from last field
                if form.active_field == SERVER_FIELD_COUNT - 1 {
                    app.save_server_form();
                } else {
                    form.active_field = (form.active_field + 1) % SERVER_FIELD_COUNT;
                }
            }
        }
        KeyCode::Char(c) => {
            if !form.is_dropdown_field() {
                form.fields[form.active_field].push(c);
            }
        }
        KeyCode::Backspace => {
            if !form.is_dropdown_field() {
                form.fields[form.active_field].pop();
            }
        }
        _ => {}
    }
}

fn handle_sub_form_input(app: &mut App, key: KeyCode, modifiers: KeyModifiers) {
    let field = app
        .sub_form
        .as_ref()
        .map(|f| {
            format!(
                "field={} ({})",
                f.active_field,
                SUB_FIELD_NAMES.get(f.active_field).unwrap_or(&"?")
            )
        })
        .unwrap_or_default();
    log_key(app, key, modifiers, "SubForm", &field);

    // Ctrl+S or Ctrl+Enter = save from any position
    if modifiers.contains(KeyModifiers::CONTROL)
        && (key == KeyCode::Char('s') || key == KeyCode::Enter)
    {
        app.save_sub_form();
        return;
    }

    let form = match app.sub_form.as_mut() {
        Some(f) => f,
        None => return,
    };

    match key {
        KeyCode::Esc => app.cancel_form(),
        KeyCode::F(2) => app.save_sub_form(),
        KeyCode::Down | KeyCode::Tab => {
            form.active_field = (form.active_field + 1) % SUB_FIELD_COUNT;
        }
        KeyCode::Up | KeyCode::BackTab => {
            form.active_field = form
                .active_field
                .checked_sub(1)
                .unwrap_or(SUB_FIELD_COUNT - 1);
        }
        KeyCode::Enter => {
            if form.active_field == SUB_FIELD_COUNT - 1 {
                app.save_sub_form();
            } else {
                form.active_field = (form.active_field + 1) % SUB_FIELD_COUNT;
            }
        }
        KeyCode::Char(c) => {
            form.fields[form.active_field].push(c);
        }
        KeyCode::Backspace => {
            form.fields[form.active_field].pop();
        }
        _ => {}
    }
}

fn handle_settings_input(app: &mut App, key: KeyCode) {
    let field = app
        .settings_form
        .as_ref()
        .map(|f| {
            format!(
                "field={} ({})",
                f.active_field,
                SETTINGS_FIELD_NAMES.get(f.active_field).unwrap_or(&"?")
            )
        })
        .unwrap_or_default();
    log_key(app, key, KeyModifiers::NONE, "Settings", &field);

    let form = match app.settings_form.as_mut() {
        Some(f) => f,
        None => return,
    };

    match key {
        KeyCode::Esc => app.cancel_settings(),
        KeyCode::F(2) => app.save_settings(),
        KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') => {
            form.active_field = (form.active_field + 1) % SETTINGS_FIELD_COUNT;
        }
        KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k') => {
            form.active_field = form
                .active_field
                .checked_sub(1)
                .unwrap_or(SETTINGS_FIELD_COUNT - 1);
        }
        KeyCode::Left => {
            if form.is_dropdown_field() {
                form.cycle_dropdown(false);
            }
        }
        KeyCode::Right => {
            if form.is_dropdown_field() {
                form.cycle_dropdown(true);
            }
        }
        KeyCode::Enter => {
            if form.is_dropdown_field() {
                form.cycle_dropdown(true);
            } else if form.active_field == SETTINGS_FIELD_COUNT - 1 {
                app.save_settings();
            } else {
                form.active_field = (form.active_field + 1) % SETTINGS_FIELD_COUNT;
            }
        }
        KeyCode::Char('r') => {
            // Reset to defaults
            app.reset_settings();
        }
        KeyCode::Char(c) => {
            if !form.is_dropdown_field() {
                form.fields[form.active_field].push(c);
            }
        }
        KeyCode::Backspace => {
            if !form.is_dropdown_field() {
                form.fields[form.active_field].pop();
            }
        }
        _ => {}
    }
}

fn handle_search_input(app: &mut App, key: KeyCode) {
    let extra = format!("query={:?}", app.search_query);
    log_key(app, key, KeyModifiers::NONE, "Search", &extra);

    match key {
        KeyCode::Esc => {
            app.search_query.clear();
            app.compute_display_indices();
            app.mode = Mode::Normal;
        }
        KeyCode::Enter => {
            app.mode = Mode::Normal;
        }
        KeyCode::Backspace => {
            app.search_query.pop();
            app.compute_display_indices();
        }
        KeyCode::Down | KeyCode::Tab => {
            if !app.display_indices.is_empty() {
                app.selected = (app.selected + 1) % app.display_indices.len();
                app.servers_table_state.select(Some(app.selected));
            }
        }
        KeyCode::Up | KeyCode::BackTab => {
            if !app.display_indices.is_empty() {
                app.selected = app
                    .selected
                    .checked_sub(1)
                    .unwrap_or(app.display_indices.len() - 1);
                app.servers_table_state.select(Some(app.selected));
            }
        }
        KeyCode::Char(c) => {
            app.search_query.push(c);
            app.compute_display_indices();
        }
        _ => {}
    }
}

fn handle_ruleset_selector_input(app: &mut App, key: KeyCode) {
    let extra = format!("ruleset_selected={}", app.ruleset_selected);
    log_key(app, key, KeyModifiers::NONE, "RulesetSelector", &extra);

    match key {
        KeyCode::Esc => {
            app.mode = Mode::Normal;
            app.ruleset_list.clear();
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if !app.ruleset_list.is_empty() {
                app.ruleset_selected = (app.ruleset_selected + 1) % app.ruleset_list.len();
            }
        }
        KeyCode::Up | KeyCode::Char('k') => {
            if !app.ruleset_list.is_empty() {
                app.ruleset_selected = app
                    .ruleset_selected
                    .checked_sub(1)
                    .unwrap_or(app.ruleset_list.len() - 1);
            }
        }
        KeyCode::Enter => {
            if let Some((id, remarks)) = app.ruleset_list.get(app.ruleset_selected).cloned() {
                let mut config = match storage::load_config() {
                    Ok(c) => c,
                    Err(e) => {
                        app.set_error(&format!("Config error: {}", e));
                        return;
                    }
                };

                config.routing.active_ruleset = id.clone();

                if let Err(e) = storage::save_config(&config) {
                    app.set_error(&format!("Failed to save: {}", e));
                    return;
                }

                // Refresh cache to keep status bar in sync
                app.cache_rulesets();

                // If connected, trigger reconnect with new ruleset
                if app.connected_pid.is_some() {
                    if let Some(ref server_id) = app.connected_server_id.clone() {
                        if let Some(server) = app.servers.iter().find(|s| &s.id == server_id) {
                            let profile = server.clone();
                            app.pending_action = Some(PendingAction::Connect(profile, config));
                            app.set_info(&format!("Ruleset: {} — reconnecting...", remarks));
                            app.mode = Mode::Normal;
                            app.ruleset_list.clear();
                            return;
                        }
                    }
                }

                app.set_info(&format!("Ruleset: {}", remarks));
                app.mode = Mode::Normal;
                app.ruleset_list.clear();
            }
        }
        _ => {}
    }
}

// --- UI Rendering ---

fn ui(f: &mut Frame, app: &mut App) {
    let xray_log_height: u16 = 10;
    let show_xray_log = app.network_log_enabled && app.network_log_visible;

    let mut constraints = vec![
        Constraint::Length(3), // Tab bar
        Constraint::Length(3), // Context hints
        Constraint::Min(0),    // Content
        Constraint::Length(5), // Status bar
        Constraint::Length(3), // Help bar
    ];
    if show_xray_log {
        constraints.push(Constraint::Length(xray_log_height));
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(f.area());

    let content_area = chunks[2];
    let status_chunk = chunks[3];
    let help_chunk = chunks[4];
    let xray_log_chunk = if show_xray_log { Some(chunks[5]) } else { None };

    // Tab bar
    let mut tab_titles: Vec<&str> = vec!["Servers", "Subscriptions", "Settings", "Update"];
    if app.app_log_enabled {
        tab_titles.push("App Log");
    }
    let tab_index = match app.active_tab {
        Tab::Servers => 0,
        Tab::Subscriptions => 1,
        Tab::Settings => 2,
        Tab::Update => 3,
        Tab::Logs => 4,
    };
    let tab_index = tab_index.min(tab_titles.len().saturating_sub(1));
    let tabs = Tabs::new(tab_titles)
        .block(Block::default().borders(Borders::ALL).title(" v2rayR "))
        .select(tab_index)
        .highlight_style(Style::default().fg(Color::Cyan).bold());
    f.render_widget(tabs, chunks[0]);

    // Context hints bar
    render_context_hints(f, app, chunks[1]);

    // Content
    match app.active_tab {
        Tab::Servers => render_servers(f, app, content_area),
        Tab::Subscriptions => render_subscriptions(f, app, content_area),
        Tab::Settings => render_settings(f, app, content_area),
        Tab::Update => render_update(f, app, content_area),
        Tab::Logs => render_app_log(f, app, content_area),
    }

    // Xray log bottom panel (below help bar)
    if let Some(area) = xray_log_chunk {
        render_network_log(f, app, area);
    }

    // Connection status bar
    render_status_bar(f, app, status_chunk);

    // Help bar (simplified - common hints only)
    let help = match app.mode {
        Mode::ServerForm | Mode::SubForm => {
            " Esc:cancel  Ctrl+S:save  Enter:next/save  Tab/↓:next  Shift+Tab/↑:prev  ←/→:cycle"
        }
        Mode::Settings => " Esc:cancel  F2:save  j/k/↑/↓:move  ←/→:cycle  r:reset defaults",
        Mode::Search => " Esc:clear  Enter:keep filter  ↑↓:navigate  Type to search...",
        Mode::RulesetSelector => " j/k/↑/↓:navigate  Enter:select  Esc:cancel",
        Mode::Normal => {
            " q:quit  Tab:switch  j/k:move  a:add  e:edit  x:del  r:refresh  l:xray-log"
        }
    };
    let help_bar = Paragraph::new(help)
        .style(Style::default().fg(Color::DarkGray))
        .block(Block::default().borders(Borders::ALL));
    f.render_widget(help_bar, help_chunk);

    // Render form overlay
    match app.mode {
        Mode::ServerForm => {
            if let Some(ref form) = app.server_form {
                render_server_form(f, form, f.area());
            }
        }
        Mode::SubForm => {
            if let Some(ref form) = app.sub_form {
                render_sub_form(f, form, f.area());
            }
        }
        Mode::RulesetSelector => {
            render_ruleset_selector(f, app, f.area());
        }
        Mode::Normal | Mode::Settings | Mode::Search => {}
    }
}

fn render_form_overlay(
    f: &mut Frame,
    title: &str,
    field_names: &[&str],
    fields: &[String],
    active_field: usize,
    dropdown_fields: &[usize],
    area: Rect,
) {
    let field_count = field_names.len();
    let form_height = (field_count as u16 * 2) + 4; // 2 lines per field + border + title
    let form_width = 60.min(area.width.saturating_sub(4));
    let form_height = form_height.min(area.height.saturating_sub(2));

    let x = area.x + (area.width.saturating_sub(form_width)) / 2;
    let y = area.y + (area.height.saturating_sub(form_height)) / 2;
    let form_area = Rect::new(x, y, form_width, form_height);

    f.render_widget(Clear, form_area);

    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" {} ", title))
        .border_style(Style::default().fg(Color::Cyan));
    let inner = block.inner(form_area);
    f.render_widget(block, form_area);

    let visible_fields = ((inner.height) / 2) as usize;
    let scroll_offset = if active_field >= visible_fields {
        active_field - visible_fields + 1
    } else {
        0
    };

    for (i, (name, value)) in field_names
        .iter()
        .zip(fields.iter())
        .enumerate()
        .skip(scroll_offset)
    {
        let row = (i - scroll_offset) as u16 * 2;
        if row + 1 >= inner.height {
            break;
        }

        let is_active = i == active_field;
        let is_dropdown = dropdown_fields.contains(&i);

        // Label
        let label_style = if is_active {
            Style::default().fg(Color::Cyan).bold()
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let label_area = Rect::new(inner.x + 1, inner.y + row, inner.width.saturating_sub(2), 1);
        let label = Paragraph::new(format!("{}:", name)).style(label_style);
        f.render_widget(label, label_area);

        // Value
        let value_area = Rect::new(
            inner.x + 1,
            inner.y + row + 1,
            inner.width.saturating_sub(2),
            1,
        );

        let display_value = if is_dropdown {
            format!("< {} >", value)
        } else if is_active {
            format!("{}▏", value)
        } else {
            value.clone()
        };

        let value_style = if is_active {
            Style::default().fg(Color::White).bg(Color::DarkGray)
        } else {
            Style::default().fg(Color::White)
        };

        let val = Paragraph::new(display_value).style(value_style);
        f.render_widget(val, value_area);
    }
}

fn render_server_form(f: &mut Frame, form: &ServerForm, area: Rect) {
    let dropdown_fields: Vec<usize> = vec![0, 5, 6];
    render_form_overlay(
        f,
        if form.editing_id.is_some() {
            "Edit Server"
        } else {
            "Add Server"
        },
        SERVER_FIELD_NAMES,
        &form.fields,
        form.active_field,
        &dropdown_fields,
        area,
    );
}

fn render_sub_form(f: &mut Frame, form: &SubForm, area: Rect) {
    render_form_overlay(
        f,
        if form.editing_id.is_some() {
            "Edit Subscription"
        } else {
            "Add Subscription"
        },
        SUB_FIELD_NAMES,
        &form.fields,
        form.active_field,
        &[],
        area,
    );
}

fn render_ruleset_selector(f: &mut Frame, app: &App, area: Rect) {
    if app.ruleset_list.is_empty() {
        return;
    }

    let popup_height = app.ruleset_list.len().min(15) as u16 + 4;
    let popup_width = 50_u16;
    let x = area.x + (area.width.saturating_sub(popup_width)) / 2;
    let y = area.y + (area.height.saturating_sub(popup_height)) / 2;
    let popup_area = Rect::new(x, y, popup_width, popup_height);

    f.render_widget(Clear, popup_area);

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Select Ruleset ")
        .border_style(Style::default().fg(Color::Cyan));
    let inner = block.inner(popup_area);
    f.render_widget(block, popup_area);

    let visible_rows = (inner.height as usize).saturating_sub(1);
    let scroll_offset = if app.ruleset_selected >= visible_rows {
        app.ruleset_selected - visible_rows + 1
    } else {
        0
    };

    for (i, (_, remarks)) in app
        .ruleset_list
        .iter()
        .enumerate()
        .skip(scroll_offset)
        .take(visible_rows)
    {
        let row = (i - scroll_offset) as u16;
        if row >= inner.height {
            break;
        }

        let is_selected = i == app.ruleset_selected;
        let indicator = if is_selected { "*" } else { " " };
        let line = format!("{} {}", indicator, remarks);

        let style = if is_selected {
            Style::default().fg(Color::White).bg(Color::DarkGray)
        } else {
            Style::default().fg(Color::White)
        };

        let item_area = Rect::new(inner.x, inner.y + row, inner.width, 1);
        let para = Paragraph::new(line).style(style);
        f.render_widget(para, item_area);
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_073_741_824 {
        format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
    } else if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1_024 {
        format!("{:.1} KB", bytes as f64 / 1_024.0)
    } else {
        format!("{} B", bytes)
    }
}

/// Detect whether a JSON object is an xray outbound or sing-box outbound.
fn detect_raw_json_type(json: &serde_json::Value) -> Option<&'static str> {
    if json.get("protocol").and_then(|v| v.as_str()).is_some() {
        Some("xray")
    } else if json.get("type").and_then(|v| v.as_str()).is_some() {
        Some("singbox")
    } else {
        None
    }
}

fn parse_traffic_stats(text: &str) -> (u64, u64) {
    let mut up: u64 = 0;
    let mut down: u64 = 0;

    // Parse JSON format from xray api statsquery
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(text) {
        if let Some(stats) = json.get("stat").and_then(|s| s.as_array()) {
            for stat in stats {
                let name = stat.get("name").and_then(|n| n.as_str()).unwrap_or("");
                let value = stat.get("value").and_then(|v| v.as_u64()).unwrap_or(0);

                if name == "outbound>>>proxy>>>traffic>>>uplink" {
                    up = value;
                } else if name == "outbound>>>proxy>>>traffic>>>downlink" {
                    down = value;
                }
            }
        }
    }

    (up, down)
}

fn render_context_hints(f: &mut Frame, app: &App, area: Rect) {
    let hints = match app.mode {
        Mode::ServerForm | Mode::SubForm => "",
        Mode::Settings => " e:edit  r:reset",
        Mode::Search => " Type to filter  Enter:keep  Esc:clear  ↑↓:navigate",
        Mode::RulesetSelector => "",
        Mode::Normal => match app.active_tab {
            Tab::Servers => " c:connect  d:disconnect  t:TUN  1/2/3:route  R:ruleset  /:search  s:sort  ^R:ping  ^T:ping all",
            Tab::Subscriptions => " u:update  U:update all  ^U:via proxy  Space:toggle  ^V:paste",
            Tab::Settings => " e:edit settings",
            Tab::Update => " j/k:select  u:check updates  i:install/update",
            Tab::Logs => " r:refresh",
        },
    };

    let para = Paragraph::new(hints)
        .style(Style::default().fg(Color::DarkGray))
        .block(Block::default().borders(Borders::ALL).title(" Context "));
    f.render_widget(para, area);
}

fn render_status_bar(f: &mut Frame, app: &App, area: Rect) {
    let config = storage::load_config().unwrap_or_default();

    // Split horizontally: left = connection status, right = server info panel
    let h_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(65), Constraint::Percentage(35)])
        .split(area);

    // --- Left panel: connection status / info / error ---
    let tun_indicator = if config.general.tun_mode {
        " | TUN"
    } else {
        ""
    };

    let routing_indicator = match config.routing.routing_mode {
        crate::models::app_config::RoutingMode::Global => " | GLOBAL",
        crate::models::app_config::RoutingMode::Direct => " | DIRECT",
        crate::models::app_config::RoutingMode::Rule => "",
    };

    // Use cached ruleset names to avoid disk I/O on every frame render
    let ruleset_indicator = if config.routing.active_ruleset != "default-bypass-cn" {
        app.ruleset_cache
            .get(&config.routing.active_ruleset)
            .map(|remarks| format!(" | {}", remarks))
            .unwrap_or_default()
    } else {
        String::new()
    };

    let (status_text, style) = if let Some(pid) = app.connected_pid {
        let server_name = app
            .connected_server_id
            .as_ref()
            .and_then(|id| app.servers.iter().find(|s| &s.id == id))
            .map(|s| s.label())
            .unwrap_or_else(|| "unknown".to_string());

        let text = format!(
            " Connected: {} | PID: {} | SOCKS:{} | HTTP:{}{}{}{}",
            server_name,
            pid,
            config.inbound.socks_port,
            config.inbound.http_port,
            tun_indicator,
            routing_indicator,
            ruleset_indicator
        );
        (text, Style::default().fg(Color::Green))
    } else {
        let text = format!(
            " Disconnected{}{}{}",
            tun_indicator, routing_indicator, ruleset_indicator
        );
        (text, Style::default().fg(Color::Red))
    };

    let (final_text, final_style) = match &app.status_message {
        Some(StatusMessage::Info(msg)) => (format!(" {}", msg), Style::default().fg(Color::Yellow)),
        Some(StatusMessage::Error(msg)) => {
            (format!(" Error: {}", msg), Style::default().fg(Color::Red))
        }
        None => (status_text, style),
    };

    let status_bar = Paragraph::new(final_text)
        .style(final_style)
        .block(Block::default().borders(Borders::ALL).title(" Status "));
    f.render_widget(status_bar, h_chunks[0]);

    // --- Right panel: connected server info ---
    let right_lines: Vec<Line> = if let Some(ref server_id) = app.connected_server_id {
        if let Some(server) = app.servers.iter().find(|s| &s.id == server_id) {
            let type_str = format!("{:?}", server.config_type).to_uppercase();
            let core_suffix = match app.connected_core_type {
                Some(ct) if ct != CoreType::Xray => format!("|{}", ct.label()),
                _ => String::new(),
            };
            let line1 = format!(
                " [{}{}] {}({}:{})",
                type_str, core_suffix, server.remarks, server.address, server.port
            );
            let delay = app
                .latency_results
                .get(server_id)
                .cloned()
                .or_else(|| server.latency.map(|l| format!("{}ms", l)))
                .unwrap_or_else(|| "untested".to_string());
            let line2 = format!(" Delay: {}", delay);
            let traffic = if app.display_traffic_up > 0 || app.display_traffic_down > 0 {
                format!(
                    " ↑ {}  ↓ {}",
                    format_bytes(app.display_traffic_up),
                    format_bytes(app.display_traffic_down)
                )
            } else {
                " ↑ --  ↓ --".to_string()
            };
            vec![
                Line::from(Span::styled(line1, Style::default().fg(Color::Cyan))),
                Line::from(Span::styled(line2, Style::default().fg(Color::Green))),
                Line::from(Span::styled(traffic, Style::default().fg(Color::Magenta))),
            ]
        } else {
            vec![Line::from(Span::styled(
                " Not connected",
                Style::default().fg(Color::DarkGray),
            ))]
        }
    } else {
        vec![Line::from(Span::styled(
            " Not connected",
            Style::default().fg(Color::DarkGray),
        ))]
    };

    let info_panel =
        Paragraph::new(right_lines).block(Block::default().borders(Borders::ALL).title(" Server "));
    f.render_widget(info_panel, h_chunks[1]);
}

fn render_servers(f: &mut Frame, app: &mut App, area: Rect) {
    if app.servers.is_empty() {
        let msg = Paragraph::new("\n  No servers found.\n\n  Press 'a' to add a server, or use CLI:\n    v2rayr import \"vless://...\"\n    v2rayr sub add <url> --remarks \"My Sub\"")
            .block(Block::default().borders(Borders::ALL).title(" Servers (0) "))
            .wrap(Wrap { trim: false });
        f.render_widget(msg, area);
        return;
    }

    let header = Row::new(vec![
        "", "#", "Remarks", "Address", "Type", "Network", "TLS", "Core", "Latency",
    ])
    .style(Style::default().bold())
    .bottom_margin(1);

    let rows: Vec<Row> = app
        .display_indices
        .iter()
        .enumerate()
        .map(|(display_idx, &real_idx)| {
            let s = &app.servers[real_idx];
            let is_selected = display_idx == app.selected;
            let is_connected = app.connected_server_id.as_deref() == Some(&s.id);

            let indicator = if is_connected {
                "*"
            } else if is_selected {
                ">"
            } else {
                " "
            };

            let style = if is_selected && is_connected {
                Style::default().fg(Color::Green).bold()
            } else if is_selected {
                Style::default().fg(Color::Cyan).bold()
            } else if is_connected {
                Style::default().fg(Color::Green)
            } else {
                Style::default()
            };

            let latency_str = app
                .latency_results
                .get(&s.id)
                .cloned()
                .or_else(|| s.latency.map(|l| format!("{}ms", l)))
                .unwrap_or_else(|| "-".to_string());

            let core_label = match s.core_override {
                None => String::new(),
                Some(ct) => {
                    let raw_indicator = if s.raw_config(ct).is_some() {
                        "/raw"
                    } else {
                        ""
                    };
                    format!("[{}{}]", ct.label(), raw_indicator)
                }
            };

            Row::new(vec![
                indicator.to_string(),
                format!("{}", real_idx + 1),
                s.label(),
                format!("{}:{}", s.address, s.port),
                s.config_type.to_string(),
                s.network.to_string(),
                s.stream_security.to_string(),
                core_label,
                latency_str,
            ])
            .style(style)
        })
        .collect();

    let widths = [
        Constraint::Length(1),
        Constraint::Length(4),
        Constraint::Percentage(22),
        Constraint::Percentage(20),
        Constraint::Length(10),
        Constraint::Length(8),
        Constraint::Length(8),
        Constraint::Length(10),
        Constraint::Length(10),
    ];

    // Build title with filter/sort info
    let title = {
        let total = app.servers.len();
        let shown = app.display_indices.len();
        let mut t = if shown < total {
            format!(" Servers ({}/{}) ", shown, total)
        } else {
            format!(" Servers ({}) ", total)
        };
        if !app.search_query.is_empty() {
            t.push_str(&format!("[/{}] ", app.search_query));
        }
        if app.sort_mode != SortMode::Default {
            t.push_str(&format!("[{}] ", app.sort_mode.label()));
        }
        t
    };

    let table = Table::new(rows, widths)
        .header(header)
        .block(Block::default().borders(Borders::ALL).title(title))
        .row_highlight_style(Style::default());

    app.servers_table_state.select(Some(app.selected));
    f.render_stateful_widget(table, area, &mut app.servers_table_state);
}

fn render_subscriptions(f: &mut Frame, app: &mut App, area: Rect) {
    if app.subscriptions.is_empty() {
        let msg = Paragraph::new("\n  No subscriptions.\n\n  Press 'a' to add a subscription, or use CLI:\n    v2rayr sub add <url> --remarks \"My Sub\"")
            .block(Block::default().borders(Borders::ALL).title(" Subscriptions (0) "))
            .wrap(Wrap { trim: false });
        f.render_widget(msg, area);
        return;
    }

    let tree = app.build_sub_tree();

    let header = Row::new(vec!["", "E", "Name", "Address", "Type", "Latency"])
        .style(Style::default().bold())
        .bottom_margin(1);

    let rows: Vec<Row> = tree
        .iter()
        .enumerate()
        .map(|(tree_idx, item)| {
            let is_selected = tree_idx == app.sub_selected;

            match item {
                TreeItem::Sub { index, id } => {
                    let sub = &app.subscriptions[*index];
                    let is_expanded = app.expanded_subs.contains(id);
                    let has_servers = sub.profile_count > 0;

                    let sub_has_connected = app
                        .connected_server_id
                        .as_ref()
                        .and_then(|cid| app.servers.iter().find(|s| &s.id == cid))
                        .map(|s| s.subscription_id.as_deref() == Some(id))
                        .unwrap_or(false);

                    let style = if is_selected {
                        Style::default().fg(Color::Cyan).bold()
                    } else if sub_has_connected {
                        Style::default().fg(Color::Green)
                    } else {
                        Style::default()
                    };

                    let selector = if sub_has_connected {
                        "*"
                    } else if is_selected {
                        ">"
                    } else {
                        " "
                    };

                    let expand_indicator = if has_servers {
                        if is_expanded {
                            "v"
                        } else {
                            ">"
                        }
                    } else {
                        " "
                    };

                    let url_display = if sub.url.len() > 30 {
                        format!("{}...", &sub.url[..27])
                    } else {
                        sub.url.clone()
                    };

                    Row::new(vec![
                        selector.to_string(),
                        if sub.enabled { "+" } else { "-" }.to_string(),
                        format!(
                            "{} {} [{}]",
                            expand_indicator, sub.remarks, sub.profile_count
                        ),
                        url_display,
                        "".to_string(),
                        sub.last_updated
                            .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                            .map(|dt| dt.format("%m-%d %H:%M").to_string())
                            .unwrap_or_else(|| "never".to_string()),
                    ])
                    .style(style)
                }
                TreeItem::Server { server_id, .. } => {
                    let server = app.servers.iter().find(|s| &s.id == server_id);
                    if let Some(s) = server {
                        let is_connected = app.connected_server_id.as_deref() == Some(server_id);

                        let style = if is_selected && is_connected {
                            Style::default().fg(Color::Green).bold()
                        } else if is_selected {
                            Style::default().fg(Color::Cyan).bold()
                        } else if is_connected {
                            Style::default().fg(Color::Green)
                        } else {
                            Style::default().fg(Color::DarkGray)
                        };

                        let selector = if is_connected {
                            "*"
                        } else if is_selected {
                            ">"
                        } else {
                            " "
                        };

                        let latency_str = app
                            .latency_results
                            .get(server_id)
                            .cloned()
                            .or_else(|| s.latency.map(|l| format!("{}ms", l)))
                            .unwrap_or_else(|| "-".to_string());

                        Row::new(vec![
                            selector.to_string(),
                            " ".to_string(),
                            format!("  └─ {}", s.label()),
                            format!("{}:{}", s.address, s.port),
                            s.config_type.to_string(),
                            latency_str,
                        ])
                        .style(style)
                    } else {
                        Row::new(vec!["", "", "server not found", "", "", ""])
                    }
                }
            }
        })
        .collect();

    let widths = [
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Percentage(35),
        Constraint::Percentage(30),
        Constraint::Length(8),
        Constraint::Length(12),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" Subscriptions ({}) ", app.subscriptions.len())),
        )
        .row_highlight_style(Style::default());

    app.subs_table_state.select(Some(app.sub_selected));
    f.render_stateful_widget(table, area, &mut app.subs_table_state);
}

fn render_settings(f: &mut Frame, app: &App, area: Rect) {
    if app.mode != Mode::Settings {
        // Show read-only view when not editing
        let config = storage::load_config().unwrap_or_default();
        let sections = vec![
            (
                "Inbound",
                vec![
                    ("SOCKS Port", config.inbound.socks_port.to_string()),
                    ("HTTP Port", config.inbound.http_port.to_string()),
                    ("Allow LAN", config.inbound.allow_lan.to_string()),
                    ("Sniffing", config.inbound.sniffing.to_string()),
                    ("Dest Override", config.inbound.dest_override.join(", ")),
                ],
            ),
            (
                "Core",
                vec![
                    ("Log Level", config.core.log_level.clone()),
                    (
                        "Xray Path",
                        config
                            .core
                            .xray_path
                            .clone()
                            .unwrap_or_else(|| "(auto-detect)".to_string()),
                    ),
                    ("Stats API", config.core.enable_stats_api.to_string()),
                    ("Stats API Port", config.core.stats_api_port.to_string()),
                    ("Default Core", config.core.default_core.to_string()),
                ],
            ),
            (
                "DNS",
                vec![
                    ("Remote DNS", config.dns.remote_dns.clone()),
                    ("Direct DNS", config.dns.direct_dns.clone()),
                    (
                        "Bootstrap DNS",
                        config
                            .dns
                            .bootstrap_dns
                            .clone()
                            .unwrap_or_else(|| "(none)".to_string()),
                    ),
                    (
                        "FakeIP",
                        if config.dns.fake_ip {
                            "ON".to_string()
                        } else {
                            "OFF".to_string()
                        },
                    ),
                    ("Query Strategy", config.dns.query_strategy.clone()),
                ],
            ),
            (
                "Routing",
                vec![
                    ("Domain Strategy", config.routing.domain_strategy.clone()),
                    ("Active Ruleset", config.routing.active_ruleset.clone()),
                ],
            ),
            (
                "Fragment",
                vec![
                    (
                        "Enabled",
                        if config.fragment.enabled {
                            "ON (TLS splitting for DPI bypass)".to_string()
                        } else {
                            "OFF".to_string()
                        },
                    ),
                    ("Packets", config.fragment.packets.clone()),
                    ("Length", config.fragment.length.clone()),
                    ("Interval", config.fragment.interval.clone()),
                ],
            ),
            (
                "General",
                vec![
                    (
                        "System Proxy",
                        config.general.system_proxy_enabled.to_string(),
                    ),
                    (
                        "TUN Mode",
                        if config.general.tun_mode {
                            "ON (all traffic through proxy)".to_string()
                        } else {
                            "OFF (proxy on ports only)".to_string()
                        },
                    ),
                ],
            ),
            (
                "Ping",
                vec![
                    (
                        "HTTP Ping URL",
                        format!(
                            "{} → {}",
                            config.ping.http_ping_url,
                            config.ping.effective_url()
                        ),
                    ),
                    (
                        "Custom URL",
                        if config.ping.http_ping_custom_url.is_empty() {
                            "(none)".to_string()
                        } else {
                            config.ping.http_ping_custom_url.clone()
                        },
                    ),
                    (
                        "Timeout",
                        format!("{}s", config.ping.http_ping_timeout_secs),
                    ),
                ],
            ),
        ];

        let mut lines: Vec<Line> = Vec::new();
        lines.push(Line::from(""));

        for (section, fields) in &sections {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  ── {} ", section),
                    Style::default().fg(Color::Cyan).bold(),
                ),
                Span::styled(
                    "──────────────────────────────",
                    Style::default().fg(Color::DarkGray),
                ),
            ]));

            for (key, value) in fields {
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("    {:<18}", key),
                        Style::default().fg(Color::White),
                    ),
                    Span::styled(value.clone(), Style::default().fg(Color::Yellow)),
                ]));
            }

            lines.push(Line::from(""));
        }

        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                "Press 'e' to edit settings",
                Style::default().fg(Color::DarkGray),
            ),
        ]));

        let paragraph = Paragraph::new(lines)
            .block(Block::default().borders(Borders::ALL).title(" Settings "))
            .wrap(Wrap { trim: false });
        f.render_widget(paragraph, area);
        return;
    }

    // Editing mode — inline form
    let form = match app.settings_form.as_ref() {
        Some(f) => f,
        None => return,
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Settings (editing) ")
        .border_style(Style::default().fg(Color::Cyan));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let visible_lines = inner.height as usize;

    // Calculate scroll offset based on active field
    let mut active_line = 0;
    for i in 0..form.active_field {
        if SettingsForm::section_for_field(i).is_some() {
            active_line += 1;
        }
        active_line += 2;
    }
    if SettingsForm::section_for_field(form.active_field).is_some() {
        active_line += 1;
    }

    let scroll_offset = if active_line + 3 > visible_lines {
        (active_line + 3).saturating_sub(visible_lines)
    } else {
        0
    };

    let mut current_line: usize = 0;
    let mut y_pos: u16 = 0;

    for i in 0..SETTINGS_FIELD_COUNT {
        // Section header
        if let Some(section) = SettingsForm::section_for_field(i) {
            if current_line >= scroll_offset {
                if y_pos >= inner.height {
                    break;
                }
                let header_area = Rect::new(
                    inner.x + 1,
                    inner.y + y_pos,
                    inner.width.saturating_sub(2),
                    1,
                );
                let header = Paragraph::new(Line::from(vec![
                    Span::styled(
                        format!("── {} ", section),
                        Style::default().fg(Color::Cyan).bold(),
                    ),
                    Span::styled(
                        "──────────────────────",
                        Style::default().fg(Color::DarkGray),
                    ),
                ]));
                f.render_widget(header, header_area);
                y_pos += 1;
            }
            current_line += 1;
        }

        if current_line >= scroll_offset {
            if y_pos >= inner.height {
                break;
            }
            let is_active = i == form.active_field;

            let label_style = if is_active {
                Style::default().fg(Color::Cyan).bold()
            } else {
                Style::default().fg(Color::DarkGray)
            };
            let label_area = Rect::new(
                inner.x + 3,
                inner.y + y_pos,
                inner.width.saturating_sub(4),
                1,
            );
            let label = Paragraph::new(format!("{}:", SETTINGS_FIELD_NAMES[i])).style(label_style);
            f.render_widget(label, label_area);
            y_pos += 1;
        }
        current_line += 1;

        if current_line >= scroll_offset {
            if y_pos >= inner.height {
                break;
            }
            let is_active = i == form.active_field;
            let is_dropdown = matches!(i, 2 | 3 | 5 | 7 | 9 | 13 | 14 | 15 | 16 | 20 | 21 | 22);

            let display_value = if is_dropdown && is_active {
                format!("< {} >", form.fields[i])
            } else if is_active {
                format!("{}▏", form.fields[i])
            } else {
                form.fields[i].clone()
            };

            let value_style = if is_active {
                Style::default().fg(Color::White).bg(Color::DarkGray)
            } else {
                Style::default().fg(Color::White)
            };

            let value_area = Rect::new(
                inner.x + 3,
                inner.y + y_pos,
                inner.width.saturating_sub(4),
                1,
            );
            let val = Paragraph::new(display_value).style(value_style);
            f.render_widget(val, value_area);
            y_pos += 1;
        }
        current_line += 1;
    }
}

fn render_update(f: &mut Frame, app: &App, area: Rect) {
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(""));

    // --- Item 0: Xray Core ---
    let xray_selected = app.update_selected_item == 0;
    let xray_marker = if xray_selected { "▸" } else { " " };
    let xray_style = if xray_selected {
        Style::default().fg(Color::Cyan).bold()
    } else {
        Style::default().fg(Color::White).bold()
    };
    lines.push(Line::from(vec![Span::styled(
        format!("  {} Xray Core", xray_marker),
        xray_style,
    )]));
    lines.push(Line::from(vec![
        Span::raw("      "),
        Span::styled("Installed:  ", Style::default().fg(Color::DarkGray)),
        match &app.installed_version {
            Some(ver) => Span::styled(ver.clone(), Style::default().fg(Color::Green)),
            None => Span::styled("Not installed", Style::default().fg(Color::Red)),
        },
    ]));
    lines.push(Line::from(vec![
        Span::raw("      "),
        Span::styled("Latest:     ", Style::default().fg(Color::DarkGray)),
        if app.update_checking {
            Span::styled("Checking...", Style::default().fg(Color::Yellow))
        } else {
            match &app.latest_version {
                Some(ver) => Span::styled(ver.clone(), Style::default().fg(Color::Cyan)),
                None => Span::styled("─ press u to check", Style::default().fg(Color::DarkGray)),
            }
        },
    ]));
    lines.push(Line::from(vec![
        Span::raw("      "),
        Span::styled("Checked:    ", Style::default().fg(Color::DarkGray)),
        match &app.xray_last_checked {
            Some(ts) => Span::styled(
                ts.format("%Y-%m-%d %H:%M:%S").to_string(),
                Style::default().fg(Color::DarkGray),
            ),
            None => Span::styled("─ never", Style::default().fg(Color::DarkGray)),
        },
    ]));
    // Xray status line
    lines.push(Line::from(vec![
        Span::raw("      "),
        Span::styled("Status:     ", Style::default().fg(Color::DarkGray)),
        if app.update_installing {
            let label = app.download_status.as_deref().unwrap_or("Installing...");
            Span::styled(label.to_string(), Style::default().fg(Color::Yellow))
        } else if app.installed_version.is_none() {
            Span::styled(
                "Not installed — press i to install",
                Style::default().fg(Color::Red),
            )
        } else if let (Some(installed), Some(latest)) =
            (&app.installed_version, &app.latest_version)
        {
            let ver_match = installed.contains(latest.trim_start_matches('v'))
                || latest.trim_start_matches('v') == installed.trim_start_matches("Xray ");
            if ver_match {
                Span::styled("Up to date ✓", Style::default().fg(Color::Green))
            } else {
                Span::styled(
                    format!("Update available → {}", latest),
                    Style::default().fg(Color::Yellow),
                )
            }
        } else {
            Span::styled("─", Style::default().fg(Color::DarkGray))
        },
    ]));

    lines.push(Line::from(""));

    // --- Item 1: Geo Files ---
    let geo_selected = app.update_selected_item == 1;
    let geo_marker = if geo_selected { "▸" } else { " " };
    let geo_style = if geo_selected {
        Style::default().fg(Color::Cyan).bold()
    } else {
        Style::default().fg(Color::White).bold()
    };
    lines.push(Line::from(vec![Span::styled(
        format!("  {} Geo Files  (geoip.dat + geosite.dat)", geo_marker),
        geo_style,
    )]));
    lines.push(Line::from(vec![
        Span::raw("      "),
        Span::styled("Installed:  ", Style::default().fg(Color::DarkGray)),
        if app.geo_installed {
            Span::styled("✓ Yes", Style::default().fg(Color::Green))
        } else {
            Span::styled("✗ Not found", Style::default().fg(Color::Red))
        },
    ]));
    lines.push(Line::from(vec![
        Span::raw("      "),
        Span::styled("Latest:     ", Style::default().fg(Color::DarkGray)),
        if app.geo_checking {
            Span::styled("Checking...", Style::default().fg(Color::Yellow))
        } else {
            match &app.geo_latest_version {
                Some(ver) => Span::styled(ver.clone(), Style::default().fg(Color::Cyan)),
                None => Span::styled("─ press u to check", Style::default().fg(Color::DarkGray)),
            }
        },
    ]));
    lines.push(Line::from(vec![
        Span::raw("      "),
        Span::styled("Checked:    ", Style::default().fg(Color::DarkGray)),
        match &app.geo_last_checked {
            Some(ts) => Span::styled(
                ts.format("%Y-%m-%d %H:%M:%S").to_string(),
                Style::default().fg(Color::DarkGray),
            ),
            None => Span::styled("─ never", Style::default().fg(Color::DarkGray)),
        },
    ]));
    lines.push(Line::from(vec![
        Span::raw("      "),
        Span::styled("Status:     ", Style::default().fg(Color::DarkGray)),
        if app.geo_installing {
            let label = app.download_status.as_deref().unwrap_or("Downloading...");
            Span::styled(label.to_string(), Style::default().fg(Color::Yellow))
        } else if !app.geo_installed {
            Span::styled(
                "Not installed — press i to install",
                Style::default().fg(Color::Red),
            )
        } else {
            Span::styled(
                "Installed — press i to update",
                Style::default().fg(Color::Green),
            )
        },
    ]));

    lines.push(Line::from(""));

    // --- Item 2: sing-box ---
    let singbox_selected = app.update_selected_item == 2;
    let singbox_marker = if singbox_selected { "▸" } else { " " };
    let singbox_style = if singbox_selected {
        Style::default().fg(Color::Cyan).bold()
    } else {
        Style::default().fg(Color::White).bold()
    };
    lines.push(Line::from(vec![Span::styled(
        format!("  {} sing-box", singbox_marker),
        singbox_style,
    )]));
    lines.push(Line::from(vec![
        Span::raw("      "),
        Span::styled("Installed:  ", Style::default().fg(Color::DarkGray)),
        match &app.singbox_installed_version {
            Some(ver) => Span::styled(ver.clone(), Style::default().fg(Color::Green)),
            None => Span::styled("Not installed", Style::default().fg(Color::Red)),
        },
    ]));
    lines.push(Line::from(vec![
        Span::raw("      "),
        Span::styled("Latest:     ", Style::default().fg(Color::DarkGray)),
        if app.singbox_checking {
            Span::styled("Checking...", Style::default().fg(Color::Yellow))
        } else {
            match &app.singbox_latest_version {
                Some(ver) => Span::styled(ver.clone(), Style::default().fg(Color::Cyan)),
                None => Span::styled("─ press u to check", Style::default().fg(Color::DarkGray)),
            }
        },
    ]));
    lines.push(Line::from(vec![
        Span::raw("      "),
        Span::styled("Checked:    ", Style::default().fg(Color::DarkGray)),
        match &app.singbox_last_checked {
            Some(ts) => Span::styled(
                ts.format("%Y-%m-%d %H:%M:%S").to_string(),
                Style::default().fg(Color::DarkGray),
            ),
            None => Span::styled("─ never", Style::default().fg(Color::DarkGray)),
        },
    ]));
    lines.push(Line::from(vec![
        Span::raw("      "),
        Span::styled("Status:     ", Style::default().fg(Color::DarkGray)),
        if app.singbox_installing {
            let label = app.download_status.as_deref().unwrap_or("Installing...");
            Span::styled(label.to_string(), Style::default().fg(Color::Yellow))
        } else if app.singbox_installed_version.is_none() {
            Span::styled(
                "Not installed — press i to install",
                Style::default().fg(Color::Red),
            )
        } else if let (Some(installed), Some(latest)) =
            (&app.singbox_installed_version, &app.singbox_latest_version)
        {
            let ver_match = installed.contains(latest.trim_start_matches('v'));
            if ver_match {
                Span::styled("Up to date", Style::default().fg(Color::Green))
            } else {
                Span::styled(
                    format!("Update available -> {}", latest),
                    Style::default().fg(Color::Yellow),
                )
            }
        } else {
            Span::styled("─", Style::default().fg(Color::DarkGray))
        },
    ]));

    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::raw("  "),
        Span::styled("Asset path: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            crate::utils::paths::bin_dir().display().to_string(),
            Style::default().fg(Color::DarkGray),
        ),
    ]));

    let paragraph = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title(" Updates "))
        .wrap(Wrap { trim: false });
    f.render_widget(paragraph, area);
}

fn render_network_log(f: &mut Frame, app: &App, area: Rect) {
    let lines: Vec<Line> = if app.access_log_lines.is_empty() {
        vec![Line::from(Span::styled(
            "No network activity yet. Connect to a server first.",
            Style::default().fg(Color::DarkGray),
        ))]
    } else {
        app.access_log_lines
            .iter()
            .map(|l| {
                let style = if l.contains("accepted") || l.contains("tunneled") {
                    Style::default().fg(Color::Green)
                } else if l.contains("ERROR") || l.contains("rejected") || l.contains("failed") {
                    Style::default().fg(Color::Red)
                } else {
                    Style::default().fg(Color::Gray)
                };
                Line::from(Span::styled(l.as_str(), style))
            })
            .collect()
    };

    let scroll_offset = if app.access_log_auto_scroll {
        lines
            .len()
            .saturating_sub(area.height.saturating_sub(2) as usize) as u16
    } else {
        app.access_log_scroll
    };

    let paragraph = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title(" Xray Log "))
        .scroll((scroll_offset, 0));
    f.render_widget(paragraph, area);
}

fn render_app_log(f: &mut Frame, app: &App, area: Rect) {
    if !app.app_log_enabled {
        let p = Paragraph::new("App Log is disabled. Enable it in Settings > Logging.")
            .block(Block::default().borders(Borders::ALL).title(" App Log "))
            .style(Style::default().fg(Color::DarkGray));
        f.render_widget(p, area);
        return;
    }

    let lines: Vec<Line> = if app.app_log_lines.is_empty() {
        vec![Line::from(Span::styled(
            "No app log entries yet.",
            Style::default().fg(Color::DarkGray),
        ))]
    } else {
        app.app_log_lines
            .iter()
            .map(|raw| {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) {
                    let idx = v["idx"].as_u64().unwrap_or(0);
                    let ts = v["ts"].as_str().unwrap_or("");
                    let time = if ts.len() >= 19 { &ts[11..19] } else { ts };
                    let level = v["level"].as_str().unwrap_or("info");
                    let event = v["event"].as_str().unwrap_or("");
                    let msg = v["msg"].as_str().unwrap_or("");

                    let level_style = match level {
                        "warn" => Style::default().fg(Color::Yellow),
                        "error" => Style::default().fg(Color::Red),
                        _ => Style::default().fg(Color::Gray),
                    };

                    Line::from(vec![
                        Span::styled(format!("{:>4} ", idx), Style::default().fg(Color::DarkGray)),
                        Span::styled(format!("[{}] ", time), Style::default().fg(Color::DarkGray)),
                        Span::styled(format!("[{}] ", event), level_style),
                        Span::raw(msg.to_string()),
                    ])
                } else {
                    Line::from(Span::styled(raw.as_str(), Style::default().fg(Color::Gray)))
                }
            })
            .collect()
    };

    let scroll_offset = if app.app_log_auto_scroll {
        lines
            .len()
            .saturating_sub(area.height.saturating_sub(2) as usize) as u16
    } else {
        app.app_log_scroll
    };

    let paragraph = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title(" App Log "))
        .scroll((scroll_offset, 0));
    f.render_widget(paragraph, area);
}

fn settings_diff(
    old: &crate::models::app_config::AppConfig,
    new: &crate::models::app_config::AppConfig,
) -> Vec<String> {
    let mut changes = Vec::new();
    macro_rules! check {
        ($label:expr, $old:expr, $new:expr) => {
            if $old != $new {
                changes.push(format!("{}: {} → {}", $label, $old, $new));
            }
        };
    }
    check!("SOCKS port", old.inbound.socks_port, new.inbound.socks_port);
    check!("HTTP port", old.inbound.http_port, new.inbound.http_port);
    check!("Allow LAN", old.inbound.allow_lan, new.inbound.allow_lan);
    check!("Sniffing", old.inbound.sniffing, new.inbound.sniffing);
    check!("Log level", old.core.log_level, new.core.log_level);
    check!(
        "Stats API",
        old.core.enable_stats_api,
        new.core.enable_stats_api
    );
    check!(
        "Stats port",
        old.core.stats_api_port,
        new.core.stats_api_port
    );
    check!("Default core", old.core.default_core, new.core.default_core);
    check!("Remote DNS", old.dns.remote_dns, new.dns.remote_dns);
    check!("Direct DNS", old.dns.direct_dns, new.dns.direct_dns);
    check!("FakeIP", old.dns.fake_ip, new.dns.fake_ip);
    check!(
        "Query strategy",
        old.dns.query_strategy,
        new.dns.query_strategy
    );
    check!(
        "Domain strategy",
        old.routing.domain_strategy,
        new.routing.domain_strategy
    );
    check!("Fragment", old.fragment.enabled, new.fragment.enabled);
    check!(
        "System proxy",
        old.general.system_proxy_enabled,
        new.general.system_proxy_enabled
    );
    check!("TUN mode", old.general.tun_mode, new.general.tun_mode);
    check!(
        "App log",
        old.logging.app_log_enabled,
        new.logging.app_log_enabled
    );
    check!(
        "App log max lines",
        old.logging.app_log_max_lines,
        new.logging.app_log_max_lines
    );
    check!(
        "Network log",
        old.logging.network_log_enabled,
        new.logging.network_log_enabled
    );
    check!(
        "Net log max lines",
        old.logging.network_log_max_lines,
        new.logging.network_log_max_lines
    );
    check!(
        "Log key events",
        old.logging.app_log_key_events,
        new.logging.app_log_key_events
    );
    check!("Ping URL", old.ping.http_ping_url, new.ping.http_ping_url);
    check!(
        "Ping timeout",
        old.ping.http_ping_timeout_secs,
        new.ping.http_ping_timeout_secs
    );
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_traffic_stats_json() {
        let json = r#"{
            "stat": [
                {"name": "outbound>>>proxy>>>traffic>>>uplink", "value": 12345},
                {"name": "outbound>>>proxy>>>traffic>>>downlink", "value": 67890}
            ]
        }"#;

        let (up, down) = parse_traffic_stats(json);
        assert_eq!(up, 12345);
        assert_eq!(down, 67890);
    }

    #[test]
    fn test_parse_traffic_stats_missing_value() {
        let json = r#"{
            "stat": [
                {"name": "outbound>>>proxy>>>traffic>>>uplink"},
                {"name": "outbound>>>proxy>>>traffic>>>downlink", "value": 5000}
            ]
        }"#;

        let (up, down) = parse_traffic_stats(json);
        assert_eq!(up, 0);
        assert_eq!(down, 5000);
    }

    #[test]
    fn test_parse_traffic_stats_empty() {
        let json = r#"{"stat": []}"#;
        let (up, down) = parse_traffic_stats(json);
        assert_eq!(up, 0);
        assert_eq!(down, 0);
    }

    #[test]
    fn test_parse_traffic_stats_invalid_json() {
        let json = "not valid json";
        let (up, down) = parse_traffic_stats(json);
        assert_eq!(up, 0);
        assert_eq!(down, 0);
    }

    #[test]
    fn test_parse_traffic_stats_real_xray_output() {
        let json = r#"{
            "stat": [
                {"name": "inbound>>>socks>>>traffic>>>downlink", "value": 570},
                {"name": "inbound>>>http>>>traffic>>>uplink"},
                {"name": "inbound>>>api-inbound>>>traffic>>>uplink", "value": 387634},
                {"name": "outbound>>>proxy>>>traffic>>>downlink", "value": 28001},
                {"name": "outbound>>>proxy>>>traffic>>>uplink", "value": 1360},
                {"name": "outbound>>>direct>>>traffic>>>uplink"}
            ]
        }"#;

        let (up, down) = parse_traffic_stats(json);
        assert_eq!(up, 1360);
        assert_eq!(down, 28001);
    }

    #[test]
    fn test_format_bytes() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(1048576), "1.0 MB");
        assert_eq!(format_bytes(1572864), "1.5 MB");
        assert_eq!(format_bytes(1073741824), "1.0 GB");
        assert_eq!(format_bytes(1610612736), "1.5 GB");
    }

    #[test]
    fn test_traffic_animation_ease_out() {
        let progress_0 = 0.0_f64;
        let progress_25 = 0.25_f64;
        let progress_50 = 0.5_f64;
        let progress_75 = 0.75_f64;
        let progress_100 = 1.0_f64;

        let ease_0 = 1.0 - (1.0 - progress_0).powi(3);
        let ease_25 = 1.0 - (1.0 - progress_25).powi(3);
        let ease_50 = 1.0 - (1.0 - progress_50).powi(3);
        let ease_75 = 1.0 - (1.0 - progress_75).powi(3);
        let ease_100 = 1.0 - (1.0 - progress_100).powi(3);

        assert!((ease_0 - 0.0).abs() < 0.001);
        assert!((ease_100 - 1.0).abs() < 0.001);

        assert!(
            ease_25 > 0.5,
            "Ease-out starts fast: 25%% progress -> 58%% value"
        );
        assert!(ease_50 > 0.8, "Ease-out at 50%% progress -> 87.5%% value");
        assert!(ease_75 > 0.95, "Ease-out at 75%% progress -> 98%% value");
    }
}
