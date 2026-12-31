//! The Settings tab: common settings first, everything else in closed groups. A change is
//! stored at once.

use crate::models::app_config::{AppConfig, DOMAIN_STRATEGIES, LOG_LEVELS, QUERY_STRATEGIES};
use crate::services::autostart::{self, Autostart};
use crate::services::fallback;
use crate::tui::app::{App, Question};
use crate::tui::columns::ALL;
use crate::tui::form::{Choices, Form, BOOL, NO_CHOICE};
use crate::tui::header::route_name;
use crate::utils::fields;
use anyhow::{bail, Result};

/// Setting whose value lives in the operating system, not in the config file.
pub const AUTOSTART: &str = "autostart";
const ROUTE: &str = "routing.active_ruleset";
const COLUMNS_PATH: &str = "general.columns";
const FALLBACK: &str = "general.fallback";

const AUTOSTART_STATES: Choices = &["off", "login", "boot"];
const CORES: Choices = &["xray", "singbox"];
const PING_URLS: Choices = &[
    "google",
    "cloudflare",
    "apple",
    "gstatic",
    "ubuntu",
    "microsoft",
    "custom",
];

pub struct Setting {
    pub label: &'static str,
    pub path: &'static str,
    pub choices: Choices,
    /// One sentence for people who do not know the word in the label
    pub help: &'static str,
}

const fn setting(
    label: &'static str,
    path: &'static str,
    choices: Choices,
    help: &'static str,
) -> Setting {
    Setting {
        label,
        path,
        choices,
        help,
    }
}

pub const COMMON: &[Setting] = &[
    setting("Start with the computer", AUTOSTART, AUTOSTART_STATES,
        "Connects to the last server when you log in, or already at boot. Boot asks for administrator rights."),
    setting("Use for browsers (system proxy)", "general.system_proxy_enabled", BOOL,
        "Browsers and most apps use the connection. Some programs ignore it."),
    setting("Use for all programs (TUN)", "general.tun_mode", BOOL,
        "Every program uses the connection. Asks for administrator rights on every connect."),
    setting("Persist tunnel", "general.persist_tunnel", BOOL,
        "Switching servers leaves TUN and the system proxy on, so nothing goes past the connection meanwhile."),
    setting("Kill switch", "general.kill_switch", BOOL,
        "Blocks programs that use the connection when it drops, and reconnects by itself. Disconnecting ends that."),
    setting("Fallback servers (2nd, 3rd)", FALLBACK, BOOL,
        "Your 2nd and 3rd server take over when the 1st stops answering. F in the server list chooses them."),
    setting("Switch to any working server", "general.auto_switch", BOOL,
        "Takes the fastest of all servers when the connected one and your fallback servers stop answering. May connect you to another country."),
    setting("Route", ROUTE, NO_CHOICE,
        "Which sites go through the server and which go direct. Enter shows all, and makes your own."),
    setting("Port for apps (SOCKS)", "inbound.socks_port", NO_CHOICE,
        "Programs you set up by hand use the address 127.0.0.1 and this port."),
    setting("Port for apps (HTTP)", "inbound.http_port", NO_CHOICE,
        "The same for programs that only know HTTP proxies."),
    setting("Share on local network", "inbound.allow_lan", BOOL,
        "Other devices in your network can use the connection. Set a LAN password too."),
    setting("Update v2rayr by itself", "general.auto_update", BOOL,
        "Looks for a new version once a day while connected."),
    setting("Columns in the server list", COLUMNS_PATH, NO_CHOICE,
        "Address, type, delay, speed, traffic and more. v opens this in the list."),
];

pub const ADVANCED: &[(&str, &[Setting])] = &[
    ("Ports and network", &[
        setting("LAN password", "inbound.lan_password", NO_CHOICE,
            "With a password, other devices use the LAN port. Without one, everyone gets in."),
        setting("LAN username", "inbound.lan_username", NO_CHOICE, "Name that belongs to the LAN password."),
        setting("LAN login port", "inbound.lan_port", NO_CHOICE, "Port for other devices, SOCKS and HTTP."),
        setting("Sniffing", "inbound.sniffing", BOOL,
            "Finds the site name inside the traffic, so that rules for sites work with every program."),
        setting("Sniff protocols", "inbound.dest_override", NO_CHOICE, "Traffic in which names are looked for."),
        setting("Domain strategy", "routing.domain_strategy", DOMAIN_STRATEGIES,
            "Whether rules for IP addresses are also tried for sites given by name."),
        setting("Split TLS hello", "fragment.enabled", BOOL,
            "Cuts the first packet into pieces. Helps where servers are blocked by name."),
        setting("Fragment packets", "fragment.packets", NO_CHOICE, "Which packets are cut: tlshello or a range like 1-3."),
        setting("Fragment length", "fragment.length", NO_CHOICE, "Size of the pieces in bytes, a range."),
        setting("Fragment interval (ms)", "fragment.interval", NO_CHOICE, "Pause between the pieces, a range."),
    ]),
    ("Cores", &[
        setting("Default core", "core.default_core", CORES,
            "Program that makes the connection. Servers that need the other one use it anyway."),
        setting("Core log level", "core.log_level", LOG_LEVELS, "How much Xray and sing-box write to their log."),
        setting("Xray path", "core.xray_path", NO_CHOICE, "Your own Xray program. Empty: the one from the Updates tab."),
        setting("sing-box path", "core.singbox_path", NO_CHOICE, "Your own sing-box program. Empty: the one from the Updates tab."),
        setting("Stats port", "core.stats_api_port", NO_CHOICE, "Local port the traffic counters are read from."),
    ]),
    ("DNS", &[
        setting("Remote DNS", "dns.remote_dns", NO_CHOICE, "Finds the addresses of sites that go through the server."),
        setting("Direct DNS", "dns.direct_dns", NO_CHOICE, "Finds the addresses of sites that go direct. Follows the route."),
        setting("Bootstrap DNS", "dns.bootstrap_dns", NO_CHOICE, "Finds the address of your server and of the DNS servers."),
        setting("Query strategy", "dns.query_strategy", QUERY_STRATEGIES, "IPv4, IPv6 or both."),
        setting("FakeIP (TUN only)", "dns.fake_ip", BOOL, "Answers with made-up addresses at once, which saves time in TUN mode."),
    ]),
    ("Tests and monitoring", &[
        setting("Test page", "ping.http_ping_url", PING_URLS, "Site that is opened through a server to test it."),
        setting("Own test page", "ping.http_ping_custom_url", NO_CHOICE, "Used when the test page is 'custom'."),
        setting("Test timeout (s)", "ping.http_ping_timeout_secs", NO_CHOICE, "A server that takes longer has failed."),
        setting("Notifications", "general.notifications", BOOL, "Tells you when the connection drops and when it is back."),
        setting("Update geo files by itself", "general.auto_update_geo", BOOL,
            "Once a week. They say which sites and addresses belong to a country."),
    ]),
    ("Logs", &[
        setting("Log of sites", "logging.network_log_enabled", BOOL, "The list you see with l. It stays on this computer."),
        setting("Lines of sites", "logging.network_log_max_lines", NO_CHOICE, "How many lines the log shows."),
        setting("Log of v2rayr", "logging.app_log", BOOL, "What v2rayr did and what went wrong. L, then Tab."),
        setting("Lines of v2rayr", "logging.app_log_max_lines", NO_CHOICE, "How many lines the log shows."),
        setting("Log key presses", "logging.app_log_key_events", BOOL, "To find mistakes in v2rayr itself. Never text you type."),
    ]),
];

pub enum Row {
    Group(&'static str),
    Setting(&'static Setting),
}

pub fn all() -> impl Iterator<Item = &'static Setting> {
    let advanced = ADVANCED.iter().flat_map(|(_, settings)| settings.iter());
    COMMON.iter().chain(advanced)
}

impl App {
    pub fn setting_rows(&self) -> Vec<Row> {
        let query = self.settings_search.to_lowercase();
        if !query.is_empty() {
            let matches = |s: &&Setting| {
                let text = format!("{} {} {}", s.label, s.path, s.help).to_lowercase();
                query.split_whitespace().all(|word| text.contains(word))
            };
            return all().filter(matches).map(Row::Setting).collect();
        }
        let mut rows: Vec<Row> = COMMON.iter().map(Row::Setting).collect();
        for (group, settings) in ADVANCED {
            rows.push(Row::Group(group));
            if self.open_groups.contains(group) {
                rows.extend(settings.iter().map(Row::Setting));
            }
        }
        rows
    }

    pub fn selected_setting(&self) -> Option<&'static Setting> {
        match self.setting_rows().get(self.settings_cursor.selected)? {
            Row::Setting(setting) => Some(setting),
            Row::Group(_) => None,
        }
    }

    pub fn setting_value(&self, setting: &Setting) -> String {
        match setting.path {
            AUTOSTART => match self.autostart {
                Autostart::Off => "off".to_string(),
                Autostart::Login => "at login".to_string(),
                Autostart::Boot => "at boot".to_string(),
            },
            ROUTE => route_name(&self.config, &self.rulesets),
            COLUMNS_PATH => {
                let chosen = &self.config.general.columns;
                let chosen = ALL.iter().filter(|c| chosen.iter().any(|k| k == c.key()));
                let titles: Vec<&str> = chosen.map(|c| c.title()).collect();
                match titles.is_empty() {
                    true => "only the name".to_string(),
                    false => titles.join(", "),
                }
            }
            FALLBACK if self.config.general.fallback => {
                let servers = fallback::chosen(&self.config.general, &self.servers);
                let names: Vec<String> = servers.iter().map(|s| s.label()).collect();
                match names.is_empty() {
                    true => "on, none chosen".to_string(),
                    false => format!("on: {}", names.join(", ")),
                }
            }
            "inbound.lan_password" if self.config.inbound.lan_password.is_some() => "••••••".into(),
            path => {
                let json = serde_json::to_value(&self.config).unwrap_or_default();
                match fields::get(&json, path).as_str() {
                    "true" => "on".to_string(),
                    "false" => "off".to_string(),
                    "" => "-".to_string(),
                    value => value.to_string(),
                }
            }
        }
    }

    pub fn change_setting(&mut self) {
        let setting = match self.setting_rows().get(self.settings_cursor.selected) {
            Some(Row::Setting(setting)) => *setting,
            Some(Row::Group(group)) => {
                if !self.open_groups.remove(group) {
                    self.open_groups.insert(group);
                }
                return;
            }
            None => return,
        };
        match setting.path {
            ROUTE => return self.open_rulesets(),
            COLUMNS_PATH => return self.open_columns(),
            FALLBACK => return self.toggle_fallback(),
            // These two also act on the running connection
            "general.system_proxy_enabled" => return self.toggle_system_proxy(),
            "general.tun_mode" => return self.toggle_tun(),
            AUTOSTART => self.autostart = autostart::state(),
            _ => {}
        }
        let mut form = Form::setting(&self.config, self.autostart, setting);
        let is_switch = setting.choices == BOOL;
        if is_switch {
            form.cycle(1);
        }
        self.form = Some(form);
        self.status = None;
        match is_switch {
            true => self.save_form(),
            false => self.enter_form(),
        }
    }

    pub fn reset_setting(&mut self) {
        let Some(setting) = self.selected_setting() else {
            return;
        };
        if setting.path == ROUTE {
            return self.open_rulesets();
        }
        self.autostart = autostart::state();
        let mut form = Form::setting(&self.config, self.autostart, setting);
        let default = Form::setting(&AppConfig::default(), Autostart::Off, setting);
        form.fields[0].value = default.fields[0].value.clone();
        self.form = Some(form);
        self.save_form();
    }

    pub fn save_setting(&mut self, form: &Form) -> Result<()> {
        if let Some(wanted) = form.autostart() {
            return self.save_autostart(wanted);
        }
        let changed = self.modify_config_or_fail(|config| form.apply(config))?;
        crate::services::app_logger::set_enabled(self.config.logging.app_log);
        if changed && self.is_outdated() {
            self.ask(
                Question::Reconnect,
                "Saved. It is used after a reconnect. Reconnect now? y yes, any other key later",
            );
        } else {
            self.notify("Saved");
        }
        Ok(())
    }

    fn save_autostart(&mut self, wanted: Autostart) -> Result<()> {
        if wanted != autostart::state() {
            if wanted != Autostart::Off && !self.has_last_server() {
                bail!("Connect to a server once first, it is the one used by autostart");
            }
            autostart::set(wanted)?;
        }
        self.autostart = wanted;
        self.notify(
            match wanted != Autostart::Off && self.config.general.tun_mode {
                true => "Saved. Autostart cannot start TUN mode, it needs your password",
                false => "Saved",
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_is_a_real_field() {
        let mut config = AppConfig::default();
        for setting in all().filter(|s| s.path != AUTOSTART) {
            let values = setting.choices.iter().copied();
            let sample = if setting.path == COLUMNS_PATH {
                "delay"
            } else {
                "5"
            };
            for value in values.chain(setting.choices.is_empty().then_some(sample)) {
                fields::set(&mut config, setting.path, value)
                    .unwrap_or_else(|e| panic!("{}: {e:#}", setting.path));
            }
        }
    }

    #[test]
    fn autostart_is_not_written_to_the_config() {
        let setting = &COMMON[0];
        let mut form = Form::setting(&AppConfig::default(), Autostart::Off, setting);
        form.cycle(1);
        assert_eq!(form.autostart(), Some(Autostart::Login));
        form.cycle(1);
        assert_eq!(form.autostart(), Some(Autostart::Boot));
        form.apply(&mut AppConfig::default()).unwrap();
        let other = Form::setting(&AppConfig::default(), Autostart::Boot, &COMMON[3]);
        assert_eq!(other.autostart(), None);
    }
}
