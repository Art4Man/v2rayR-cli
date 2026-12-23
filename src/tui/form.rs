use crate::models::app_config::{AppConfig, DOMAIN_STRATEGIES, LOG_LEVELS, QUERY_STRATEGIES};
use crate::models::profile::{ConfigType, ProfileItem};
use crate::models::routing::{RoutingRule, RoutingRuleset, OUTBOUNDS};
use crate::models::subscription::SubItem;
use crate::services::autostart::Autostart;
use crate::utils::fields;
use anyhow::{Context, Result};
use clap::ValueEnum;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{de::DeserializeOwned, Serialize};

type Choices = &'static [&'static str];

const NO_CHOICE: Choices = &[];
const BOOL: Choices = &["false", "true"];
const AUTOSTART_STATES: Choices = &["off", "login", "boot"];
const CORES: Choices = &["xray", "singbox"];
const CORE_OVERRIDE: Choices = &["", "xray", "singbox"];
const SECURITY: Choices = &["none", "tls", "reality"];
const CONGESTION: Choices = &["", "bbr", "cubic", "new_reno"];
const UDP_RELAY: Choices = &["", "native", "quic"];
const PROTOCOLS: Choices = &[
    "vmess",
    "vless",
    "shadowsocks",
    "trojan",
    "hysteria2",
    "tuic",
    "anytls",
    "wireguard",
    "socks",
    "http",
];
const NETWORKS: Choices = &[
    "tcp",
    "ws",
    "grpc",
    "h2",
    "httpupgrade",
    "xhttp",
    "kcp",
    "quic",
];
const PING_URLS: Choices = &[
    "google",
    "cloudflare",
    "apple",
    "gstatic",
    "ubuntu",
    "microsoft",
    "custom",
];

/// Section title, label, field path for `utils::fields`, allowed values.
/// The section applies to all following rows until the next one.
type Row = (&'static str, &'static str, &'static str, Choices);

const TRANSPORT: &[Row] = &[
    ("Transport", "Network", "network", NETWORKS),
    ("", "Path / service name", "path", NO_CHOICE),
    ("", "Host", "host", NO_CHOICE),
    ("", "Header type", "header_type", NO_CHOICE),
];
const TLS: &[Row] = &[
    ("TLS", "Security", "stream_security", SECURITY),
    ("", "SNI", "sni", NO_CHOICE),
    ("", "ALPN", "alpn", NO_CHOICE),
    ("", "Fingerprint", "fingerprint", NO_CHOICE),
    ("", "Skip cert check", "allow_insecure", BOOL),
    ("", "Pinned cert SHA-256", "pinned_cert_sha256", NO_CHOICE),
    ("", "Reality public key", "public_key", NO_CHOICE),
    ("", "Reality short ID", "short_id", NO_CHOICE),
];
const SIMPLE_TLS: &[Row] = &[
    ("TLS", "SNI", "sni", NO_CHOICE),
    ("", "ALPN", "alpn", NO_CHOICE),
    ("", "Skip cert check", "allow_insecure", BOOL),
    ("", "Pinned cert SHA-256", "pinned_cert_sha256", NO_CHOICE),
];
const ADVANCED: &[Row] = &[
    ("Advanced", "Multiplexing", "mux_enabled", BOOL),
    ("", "Core", "core_override", CORE_OVERRIDE),
    ("", "Connect through", "via", NO_CHOICE),
];

/// Row whose value lives in the operating system, not in the config file.
const AUTOSTART: &str = "autostart";

const SETTINGS: &[Row] = &[
    ("Inbound", "SOCKS port", "inbound.socks_port", NO_CHOICE),
    ("", "HTTP port", "inbound.http_port", NO_CHOICE),
    ("", "Allow LAN", "inbound.allow_lan", BOOL),
    ("", "LAN password", "inbound.lan_password", NO_CHOICE),
    ("", "LAN username", "inbound.lan_username", NO_CHOICE),
    ("", "LAN login port", "inbound.lan_port", NO_CHOICE),
    ("", "Sniffing", "inbound.sniffing", BOOL),
    ("", "Sniff protocols", "inbound.dest_override", NO_CHOICE),
    ("Core", "Default core", "core.default_core", CORES),
    ("", "Log level", "core.log_level", LOG_LEVELS),
    ("", "Xray path", "core.xray_path", NO_CHOICE),
    ("", "sing-box path", "core.singbox_path", NO_CHOICE),
    ("", "Stats API", "core.enable_stats_api", BOOL),
    ("", "Stats port", "core.stats_api_port", NO_CHOICE),
    ("DNS", "Remote DNS", "dns.remote_dns", NO_CHOICE),
    ("", "Direct DNS", "dns.direct_dns", NO_CHOICE),
    ("", "Bootstrap DNS", "dns.bootstrap_dns", NO_CHOICE),
    ("", "Query strategy", "dns.query_strategy", QUERY_STRATEGIES),
    ("", "FakeIP (TUN only)", "dns.fake_ip", BOOL),
    (
        "Routing",
        "Domain strategy",
        "routing.domain_strategy",
        DOMAIN_STRATEGIES,
    ),
    ("Fragment", "Split TLS hello", "fragment.enabled", BOOL),
    ("", "Packets", "fragment.packets", NO_CHOICE),
    ("", "Length", "fragment.length", NO_CHOICE),
    ("", "Interval (ms)", "fragment.interval", NO_CHOICE),
    (
        "General",
        "System proxy",
        "general.system_proxy_enabled",
        BOOL,
    ),
    ("", "TUN mode", "general.tun_mode", BOOL),
    ("", "Replace dead server", "general.auto_switch", BOOL),
    ("", "Notifications", "general.notifications", BOOL),
    ("", "Auto-update v2rayr", "general.auto_update", BOOL),
    ("", "Auto-update geo files", "general.auto_update_geo", BOOL),
    ("", "Autostart", AUTOSTART, AUTOSTART_STATES),
    ("Logging", "App log", "logging.app_log_enabled", BOOL),
    ("", "App log lines", "logging.app_log_max_lines", NO_CHOICE),
    ("", "Log key presses", "logging.app_log_key_events", BOOL),
    ("", "Core log", "logging.network_log_enabled", BOOL),
    (
        "",
        "Core log lines",
        "logging.network_log_max_lines",
        NO_CHOICE,
    ),
    ("Ping", "Test URL", "ping.http_ping_url", PING_URLS),
    ("", "Custom URL", "ping.http_ping_custom_url", NO_CHOICE),
    ("", "Timeout (s)", "ping.http_ping_timeout_secs", NO_CHOICE),
];

const SUBSCRIPTION: &[Row] = &[
    ("", "Name", "remarks", NO_CHOICE),
    ("", "URL", "url", NO_CHOICE),
    ("", "Filter (regex)", "filter", NO_CHOICE),
    ("", "Update every (min)", "auto_update_interval", NO_CHOICE),
    ("", "User agent", "user_agent", NO_CHOICE),
    ("", "Enabled", "enabled", BOOL),
];

const RULESET: &[Row] = &[("", "Name", "remarks", NO_CHOICE)];

const RULE: &[Row] = &[
    ("", "Name", "remarks", NO_CHOICE),
    ("", "Send to", "outbound_tag", OUTBOUNDS),
    ("", "Enabled", "enabled", BOOL),
    ("Conditions, all must match", "Domains", "domain", NO_CHOICE),
    ("", "IP addresses", "ip", NO_CHOICE),
    ("", "Ports", "port", NO_CHOICE),
    ("", "Protocols", "protocol", NO_CHOICE),
    ("", "Network (tcp, udp)", "network", NO_CHOICE),
];

fn server_rows(config_type: &ConfigType) -> Vec<Row> {
    if *config_type == ConfigType::Group {
        return vec![
            ("", "Name", "remarks", NO_CHOICE),
            ("", "Core", "core_override", CORE_OVERRIDE),
        ];
    }
    let mut rows: Vec<Row> = vec![
        ("", "Protocol", "config_type", PROTOCOLS),
        ("", "Name", "remarks", NO_CHOICE),
        ("", "Address", "address", NO_CHOICE),
        ("", "Port", "port", NO_CHOICE),
    ];
    let password: Row = ("", "Password", "password", NO_CHOICE);
    let user: Row = ("", "Username", "username", NO_CHOICE);
    match config_type {
        ConfigType::VMess => {
            rows.push(("", "UUID", "password", NO_CHOICE));
            rows.push(("", "Cipher", "username", NO_CHOICE));
            rows.extend(TRANSPORT.iter().chain(TLS));
        }
        ConfigType::VLESS => {
            rows.push(("", "UUID", "password", NO_CHOICE));
            rows.push(("", "Flow", "flow", NO_CHOICE));
            rows.push(("", "Encryption", "encryption", NO_CHOICE));
            rows.extend(TRANSPORT.iter().chain(TLS));
        }
        ConfigType::Trojan => {
            rows.push(password);
            rows.extend(TRANSPORT.iter().chain(TLS));
        }
        ConfigType::Shadowsocks => {
            rows.push(("", "Cipher", "username", NO_CHOICE));
            rows.push(password);
            rows.push(("", "Plugin", "ss_plugin", NO_CHOICE));
        }
        ConfigType::Socks => rows.extend([user, password]),
        ConfigType::Http => {
            rows.extend([user, password]);
            rows.extend(TLS);
        }
        ConfigType::Hysteria2 => {
            rows.push(password);
            rows.push(("", "Port hopping", "hop_ports", NO_CHOICE));
            rows.push(("", "Obfuscation", "obfs", NO_CHOICE));
            rows.push(("", "Obfs password", "obfs_password", NO_CHOICE));
            rows.push(("", "Upload Mbps", "up_mbps", NO_CHOICE));
            rows.push(("", "Download Mbps", "down_mbps", NO_CHOICE));
            rows.extend(SIMPLE_TLS);
        }
        ConfigType::Tuic => {
            rows.push(("", "UUID", "uuid", NO_CHOICE));
            rows.push(password);
            rows.push(("", "Congestion control", "congestion_control", CONGESTION));
            rows.push(("", "UDP relay", "udp_relay_mode", UDP_RELAY));
            rows.extend(SIMPLE_TLS);
        }
        ConfigType::AnyTls => {
            rows.push(password);
            rows.extend(SIMPLE_TLS);
        }
        ConfigType::WireGuard => {
            rows.push(("", "Private key", "password", NO_CHOICE));
            rows.push(("", "Peer public key", "public_key", NO_CHOICE));
            rows.push(("", "Pre-shared key", "wg_preshared_key", NO_CHOICE));
            rows.push(("", "Local address", "wg_address", NO_CHOICE));
            rows.push(("", "Reserved", "wg_reserved", NO_CHOICE));
            rows.push(("", "MTU", "wg_mtu", NO_CHOICE));
        }
        ConfigType::Group => {}
    }
    rows.extend(ADVANCED);
    rows
}

pub struct Field {
    pub section: &'static str,
    pub label: &'static str,
    pub path: &'static str,
    pub choices: Choices,
    pub value: String,
    original: String,
}

/// What a form edits. The items are complete, so fields without a row are preserved.
pub enum Target {
    Server(Box<ProfileItem>),
    Subscription(Box<SubItem>),
    Settings,
    Ruleset {
        ruleset: RoutingRuleset,
        copy_from: Option<String>,
    },
    /// A rule and its position in the ruleset
    Rule {
        rule: RoutingRule,
        index: usize,
    },
}

pub struct Form {
    pub title: &'static str,
    pub target: Target,
    pub is_new: bool,
    pub fields: Vec<Field>,
    pub active: usize,
    /// Position in characters inside the active text field
    pub cursor: usize,
}

pub enum Outcome {
    Editing,
    Save,
    Cancel,
}

fn build_fields<T: Serialize>(item: &T, rows: &[Row]) -> Vec<Field> {
    let json = serde_json::to_value(item).unwrap_or_default();
    rows.iter()
        .map(|&(section, label, path, choices)| {
            let value = fields::get(&json, path);
            Field {
                section,
                label,
                path,
                choices,
                original: value.clone(),
                value,
            }
        })
        .collect()
}

impl Form {
    pub fn server(profile: ProfileItem, is_new: bool) -> Self {
        let fields = build_fields(&profile, &server_rows(&profile.config_type));
        let title = if is_new { "Add Server" } else { "Edit Server" };
        Self::new(title, Target::Server(Box::new(profile)), is_new, fields)
    }

    pub fn subscription(sub: SubItem, is_new: bool) -> Self {
        let fields = build_fields(&sub, SUBSCRIPTION);
        let title = if is_new {
            "Add Subscription"
        } else {
            "Edit Subscription"
        };
        Self::new(title, Target::Subscription(Box::new(sub)), is_new, fields)
    }

    pub fn ruleset(ruleset: RoutingRuleset, copy_from: Option<String>, is_new: bool) -> Self {
        let fields = build_fields(&ruleset, RULESET);
        let title = match (is_new, &copy_from) {
            (true, None) => "New Ruleset",
            (true, Some(_)) => "Copy Ruleset",
            (false, _) => "Rename Ruleset",
        };
        Self::new(
            title,
            Target::Ruleset { ruleset, copy_from },
            is_new,
            fields,
        )
    }

    pub fn rule(rule: RoutingRule, index: usize, is_new: bool) -> Self {
        let fields = build_fields(&rule, RULE);
        let title = if is_new { "Add Rule" } else { "Edit Rule" };
        Self::new(title, Target::Rule { rule, index }, is_new, fields)
    }

    pub fn settings(config: &AppConfig, autostart: Autostart) -> Self {
        let mut fields = build_fields(config, SETTINGS);
        for field in fields.iter_mut().filter(|f| f.path == AUTOSTART) {
            field.value = autostart.to_string();
            field.original = field.value.clone();
        }
        Self::new("Settings", Target::Settings, false, fields)
    }

    /// The autostart choice in the settings form.
    pub fn autostart(&self) -> Autostart {
        self.fields
            .iter()
            .find(|f| f.path == AUTOSTART)
            .and_then(|f| Autostart::from_str(&f.value, false).ok())
            .unwrap_or(Autostart::Off)
    }

    /// Puts the default values into the settings form.
    pub fn fill_defaults(&mut self) {
        let defaults = Self::settings(&AppConfig::default(), Autostart::Off);
        for (field, default) in self.fields.iter_mut().zip(defaults.fields) {
            field.value = default.value;
        }
        self.focus(self.active);
    }

    fn new(title: &'static str, target: Target, is_new: bool, fields: Vec<Field>) -> Self {
        let mut form = Self {
            title,
            target,
            is_new,
            fields,
            active: 0,
            cursor: 0,
        };
        form.focus(0);
        form
    }

    pub fn focus(&mut self, index: usize) {
        self.active = index.min(self.fields.len().saturating_sub(1));
        self.cursor = self.fields[self.active].value.chars().count();
    }

    /// Writes the changed values into `item`.
    pub fn apply<T: Serialize + DeserializeOwned>(&self, item: &mut T) -> Result<()> {
        let changed = |f: &&Field| f.value != f.original && f.path != AUTOSTART;
        for field in self.fields.iter().filter(changed) {
            fields::set(item, field.path, field.value.trim())
                .with_context(|| field.label.to_string())?;
        }
        Ok(())
    }

    pub fn insert(&mut self, text: &str) {
        let field = &mut self.fields[self.active];
        if !field.choices.is_empty() {
            return;
        }
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        let at = byte_index(&field.value, self.cursor);
        field.value.insert_str(at, &text);
        self.cursor += text.chars().count();
    }

    fn remove_at(&mut self, position: usize) {
        let field = &mut self.fields[self.active];
        if field.choices.is_empty() && position < field.value.chars().count() {
            field.value.remove(byte_index(&field.value, position));
            self.cursor = position;
        }
    }

    fn cycle(&mut self, step: isize) {
        let field = &mut self.fields[self.active];
        let count = field.choices.len() as isize;
        let current = field.choices.iter().position(|c| *c == field.value);
        let next = match current {
            Some(i) => (i as isize + step).rem_euclid(count),
            None => 0,
        };
        field.value = field.choices[next as usize].to_string();
        if field.path == "config_type" {
            self.rebuild_for_protocol();
        }
    }

    /// Each protocol has its own rows; values entered so far are kept.
    fn rebuild_for_protocol(&mut self) {
        let Target::Server(profile) = &self.target else {
            return;
        };
        let mut edited = (**profile).clone();
        for field in &self.fields {
            // Incomplete values (such as a half-typed port) are not worth an error here
            let _ = fields::set(&mut edited, field.path, field.value.trim());
        }
        self.fields = build_fields(&edited, &server_rows(&edited.config_type));
        self.target = Target::Server(Box::new(edited));
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        let count = self.fields.len();
        let is_choice = !self.fields[self.active].choices.is_empty();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => return Outcome::Cancel,
            KeyCode::F(2) => return Outcome::Save,
            KeyCode::Char('s') | KeyCode::Enter if ctrl => return Outcome::Save,
            KeyCode::Char('u') if ctrl => {
                if !is_choice {
                    self.fields[self.active].value.clear();
                    self.cursor = 0;
                }
            }
            KeyCode::Down | KeyCode::Tab => self.focus((self.active + 1) % count),
            KeyCode::Up | KeyCode::BackTab => self.focus((self.active + count - 1) % count),
            KeyCode::Left if is_choice => self.cycle(-1),
            KeyCode::Right | KeyCode::Enter | KeyCode::Char(' ') if is_choice => self.cycle(1),
            KeyCode::Enter if self.active + 1 == count => return Outcome::Save,
            KeyCode::Enter => self.focus(self.active + 1),
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => {
                let length = self.fields[self.active].value.chars().count();
                self.cursor = (self.cursor + 1).min(length);
            }
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.focus(self.active),
            KeyCode::Backspace if self.cursor > 0 => self.remove_at(self.cursor - 1),
            KeyCode::Delete => self.remove_at(self.cursor),
            KeyCode::Char(c) if !ctrl => self.insert(&c.to_string()),
            _ => {}
        }
        Outcome::Editing
    }
}

fn byte_index(text: &str, position: usize) -> usize {
    text.char_indices()
        .nth(position)
        .map_or(text.len(), |(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(form: &mut Form, code: KeyCode) {
        form.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn select(form: &mut Form, path: &str) {
        let index = form.fields.iter().position(|f| f.path == path).unwrap();
        form.focus(index);
    }

    #[test]
    fn editing_keeps_fields_the_form_does_not_show() {
        let mut profile = ProfileItem::new(ConfigType::VLESS, "h".into(), 443);
        profile.remarks = "سرور".into();
        profile.xhttp_extra = Some("{}".into());
        profile.latency = Some(5);
        let id = profile.id.clone();

        let mut form = Form::server(profile, false);
        select(&mut form, "remarks");
        press(&mut form, KeyCode::Left);
        press(&mut form, KeyCode::Backspace);
        form.insert("jkr");
        select(&mut form, "stream_security");
        press(&mut form, KeyCode::Right);

        let Target::Server(profile) = &form.target else {
            panic!()
        };
        let mut saved = (**profile).clone();
        form.apply(&mut saved).unwrap();
        assert_eq!(saved.remarks, "سرjkrر");
        assert_eq!(saved.stream_security.to_string(), "tls");
        assert_eq!(saved.id, id);
        assert_eq!(saved.xhttp_extra.as_deref(), Some("{}"));
        assert_eq!(saved.latency, Some(5));
    }

    #[test]
    fn every_row_is_a_real_field() {
        for name in PROTOCOLS {
            let mut p = ProfileItem::new(ConfigType::VMess, "h".into(), 1);
            fields::set(&mut p, "config_type", name).unwrap();
            for (_, _, path, choices) in server_rows(&p.config_type) {
                let sample = choices.last().copied().unwrap_or("5");
                fields::set(&mut p.clone(), path, sample).unwrap();
            }
        }
        let mut sub = SubItem::new("https://h".into(), "n".into());
        for (_, _, path, choices) in SUBSCRIPTION {
            let sample = choices.last().copied().unwrap_or("5");
            fields::set(&mut sub, path, sample).unwrap();
        }
        let mut config = AppConfig::default();
        for (_, _, path, choices) in SETTINGS.iter().filter(|r| r.2 != AUTOSTART) {
            for value in choices
                .iter()
                .copied()
                .chain(choices.is_empty().then_some("5"))
            {
                fields::set(&mut config, path, value).unwrap();
            }
        }
    }

    #[test]
    fn autostart_is_not_written_to_the_config() {
        let mut form = Form::settings(&AppConfig::default(), Autostart::Off);
        select(&mut form, AUTOSTART);
        press(&mut form, KeyCode::Char(' '));
        assert_eq!(form.autostart(), Autostart::Login);
        press(&mut form, KeyCode::Char(' '));
        assert_eq!(form.autostart(), Autostart::Boot);
        form.apply(&mut AppConfig::default()).unwrap();
        form.fill_defaults();
        assert_eq!(form.autostart(), Autostart::Off);
    }

    #[test]
    fn changing_the_protocol_swaps_rows_and_keeps_values() {
        let mut form = Form::server(ProfileItem::new(ConfigType::VMess, "h".into(), 443), true);
        select(&mut form, "address");
        form.insert("ost");
        select(&mut form, "config_type");
        while form.fields[0].value != "wireguard" {
            press(&mut form, KeyCode::Right);
        }
        assert!(form.fields.iter().any(|f| f.path == "wg_address"));
        let address = form.fields.iter().find(|f| f.path == "address").unwrap();
        assert_eq!(address.value, "host");
    }
}
