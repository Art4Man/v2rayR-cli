//! The Help tab: explanations, keys, and every command and setting. The last two come from
//! their definitions, so they cannot get out of date.

use crate::cli::app::Cli;
use crate::tui::app::{App, Cursor};
use crate::tui::settings;
use crate::tui::ui::{fit, pad, row, title_if};
use crate::utils::paths;
use clap::CommandFactory;
use ratatui::prelude::*;
use ratatui::widgets::Paragraph;

const FIRST_STEPS: &str = "First steps";

/// What it is, the short answer, and the explanation shown for the selected line
type Lines = &'static [(&'static str, &'static str, &'static str)];

const TEXTS: &[(&str, Lines)] = &[
    (FIRST_STEPS, &[
        ("Add servers", "Ctrl+V", "Copy the links or the address you got from your provider or a friend, then press Ctrl+V on the Servers tab. An address (https://...) becomes a subscription, which can be updated later. For a WireGuard file, copy its text, or drop the file on this window."),
        ("Connect", "f, or Enter", "f tests the servers and uses the fastest one. Enter connects to the selected one. The first time, the program that makes the connection (the core) is downloaded."),
        ("Use it in your browser", "S", "S turns on the system proxy: browsers and most apps then use the connection. Without it, only programs that you point to the SOCKS or HTTP port use it."),
        ("Use it in every program", "t", "t turns on TUN: all programs use the connection, also those that ignore the system proxy. It asks for administrator rights."),
        ("Have a 2nd server ready", "F", "Select a server and press F, then Enter: it is your 2nd server now, the next one the 3rd. When the connected one stops answering, v2rayr goes on with them by itself, in this order. The line above the list shows it."),
        ("Choose which sites go direct", "R", "R lists the routes. Pick your country, and its sites open without the server. e opens the rules of a route, to change them."),
        ("Make your own route", "+, or R and New route", "Give it a name and choose where everything without a rule goes. Then a adds a rule: sites, addresses, ports, programs, and whether they use the server, go direct or are blocked. Through this server sends them through another server than the connected one. Esc goes back to the routes, Enter uses the new one."),
        ("Get rules from others", "Ctrl+V, u", "Ctrl+V in the list of routes makes a route from rules in the clipboard, and in the rules of a route it adds them there. With an address in the settings of a route (n), u loads its rules again."),
        ("Bring rules from v2rayN", "R, then Ctrl+V", "In v2rayN, export the rules of a routing setting to the clipboard. Press R here, then Ctrl+V. What does not work here is turned off and named."),
        ("Close the window", "q", "The connection stays up after q. d disconnects. You can open v2rayr again at any time, or look with: v2rayr status"),
        ("Find anything else", "?", "? lists everything you can do on the current tab. Type to search it, Enter runs it."),
    ]),
    ("When something does not work", &[
        ("No traffic", "press f", "The server does not answer. f looks for one that works and keeps this one until then. If none does, update the subscription: Subscriptions tab, U."),
        ("No internet", "check your network", "This computer has no network at all, so it is not the server. The connection goes on by itself when the network is back."),
        ("Connected, but sites are blocked", "S or t", "The program probably does not use the connection. S turns it on for browsers and most apps, t for all programs. The top shows both."),
        ("One site does not open", "L, then Tab", "The log shows which way every site went and why it failed. If it went direct but should not, change the rules with R."),
        ("A server stops now and then", "F, or Settings", "F in the list chooses your 2nd and 3rd server, which then take over by themselves. If any server will do, turn on 'Switch to any working server' in the Settings tab."),
        ("The core cannot be downloaded", "offline archive", "Each release has an archive with 'offline' in its name, which holds everything. Ask a friend for it if GitHub is blocked."),
        ("Asking someone for help", "L, then y", "L opens the log, y copies the selected line. Tab goes to the messages of v2rayr itself. Remove names of sites you do not want to share."),
    ]),
    ("Words", &[
        ("Server", "makes the connection for you", "A computer somewhere else that opens sites for you. You get servers as links (vless://, vmess://, trojan://, ss://...)."),
        ("Subscription", "an address with servers", "Your provider changes the servers behind it. Updating gets the new ones, and v2rayr can do it by itself."),
        ("Group", "servers that belong together", "Your own choice of servers, for example for work. A server can be in several groups. f in a group uses its fastest server and changes when another one gets faster. Every subscription is a group too."),
        ("Fallback servers", "your 2nd and 3rd server", "The 1st is the server you connect to. When it stops answering, the next one in your order that works takes over, and stays while it works. Enter on the 1st goes back to it."),
        ("Chain", "servers one behind the other", "Connect through: the first server, which your network sees. Exit server: the last one, which sites see. Set it for one server, or with e for a whole subscription or group."),
        ("Custom port, System port", "who uses the connection", "Custom: only programs in which you set this port. System: browsers and most apps do it by themselves, S changes it."),
        ("Core", "Xray or sing-box", "The program that talks to the server. v2rayr picks the right one for each server and downloads it."),
        ("System proxy", "browsers and most apps", "A setting of the computer that tells programs to use the connection. Some programs ignore it."),
        ("TUN", "all programs", "A virtual network card that catches the traffic of every program. Needs administrator rights."),
        ("Route", "which site goes which way", "A list of rules. The first that matches decides: through the server, direct, or blocked. Each route also says what happens to the rest. The commands call it a ruleset."),
        ("Rule, Global, Direct", "1, 2, 3", "Rule follows the route you chose, Global sends everything through the server, Direct nothing."),
        ("Delay", "less is better", "Time until a page starts to open through the server. Below 200 ms is good, above 600 ms is slow."),
        ("SOCKS and HTTP port", "for programs you set up", "Enter 127.0.0.1 and this port in the proxy settings of a program. The ports are in the Settings tab."),
    ]),
    ("Keys", &[
        ("Tab, Shift+Tab", "next or previous tab", ""),
        ("j k, arrows, PgUp PgDn, Home End", "move", ""),
        ("Enter, d", "connect, disconnect", ""),
        ("f", "connect to the fastest", "Tests the marked servers, or all that are shown. In a group of your own, the core tests them and always uses the fastest."),
        ("a, e, x", "add, edit, delete", "Deleting asks first, only y deletes."),
        ("Ctrl+V, y, Q", "paste, copy link, QR code", ""),
        ("Space, A, Esc", "mark, mark all shown, clear", "f, p, b, n, x and y then work on all marked servers."),
        ("g, ← →", "next or previous group", "The row above the list. It appears with the first group or subscription."),
        ("n", "groups of a server", "Works on all marked servers too. Space puts them in or takes them out, a makes a new group, e changes its name and its chain, x deletes the group but not its servers."),
        ("F", "fallback servers: 2nd, 3rd", "Opens their order under the list. Enter puts the selected server at a place, and 2 or 3 does it at once. J and K move one, x takes it out, o turns all of this off."),
        ("v", "columns of the list", "Speed, traffic of today and in total, core and subscription can be shown too."),
        ("/, s, O", "search, change order, keep it", ""),
        ("p, P", "test one, test all shown", "Opens a page through the server. This is the test that counts."),
        ("Ctrl+R, Ctrl+T", "test the port of one, of all", "Only asks whether the port answers, which can work although the server does not."),
        ("b", "download speed", "Uses up to 25 MB for each server. b again stops."),
        ("D, X", "delete duplicates, failed ones", "X asks first."),
        ("t, S", "TUN, system proxy", ""),
        ("1, 2, 3", "how to route", "1 by rules, 2 everything through the server, 3 nothing."),
        ("R, +", "routes, new route", "R chooses a route or opens its rules. + makes your own."),
        ("i, Ctrl+P", "your address, test connection", "i shows the address and country that sites see."),
        ("C", "core of the server", ""),
        ("l, L", "log below, log on full screen", "In the full log: Tab switches, / searches, y copies, End goes back to the newest line."),
        ("u, Ctrl+U, U", "update subscription", "u this one, Ctrl+U through the connection, U all."),
        ("u, i, I", "Updates tab: look, install, install newest", "For v2rayr itself, the cores and the geo files. Several installs wait in line and run one after the other."),
        ("J, K", "move a subscription down, up", "Changes its place in the Subscriptions tab and in the row of groups."),
        ("?, F1", "all actions, this page", ""),
        ("q, Ctrl+C", "close, you stay connected", ""),
    ]),
];

const EXIT_CODES: Lines = &[
    ("--output json", "for scripts and AI agents", "Works with every command. Prints one JSON document, also for errors: code, message, hint. Progress goes to stderr."),
    ("0", "works", ""),
    ("1", "any other error", ""),
    ("2", "wrong usage", ""),
    ("3", "not connected", ""),
    ("4", "no traffic gets through", ""),
    ("5", "not found, or fits several", ""),
    ("6", "no internet", ""),
];

struct Entry {
    left: String,
    right: String,
    help: String,
    options: Vec<(String, String)>,
    /// What `y` copies
    command: String,
}

struct Topic {
    name: &'static str,
    is_open: bool,
    entries: Vec<Entry>,
}

pub struct Help {
    topics: Vec<Topic>,
    open_command: String,
    pub search: String,
    pub cursor: Cursor,
}

enum Row<'a> {
    Topic(usize),
    Entry(&'a Entry),
    Option(&'a (String, String)),
}

impl Entry {
    fn new(left: &str, right: &str, help: &str) -> Self {
        Self {
            left: left.to_string(),
            right: right.to_string(),
            help: help.to_string(),
            options: Vec::new(),
            command: String::new(),
        }
    }

    fn matches(&self, words: &[String]) -> bool {
        let options = self
            .options
            .iter()
            .map(|(name, about)| format!("{name} {about}"));
        let options: String = options.collect();
        let text = format!("{} {} {} {}", self.left, self.right, self.help, options);
        let text = text.to_lowercase();
        words.iter().all(|word| text.contains(word))
    }
}

fn commands() -> Vec<Entry> {
    fn add(command: &mut clap::Command, path: &str, list: &mut Vec<Entry>) {
        for sub in command.get_subcommands_mut() {
            if sub.is_hide_set() || sub.get_name() == "help" {
                continue;
            }
            let path = format!("{} {}", path, sub.get_name());
            if sub.has_subcommands() {
                add(sub, &path, list);
                continue;
            }
            let about = sub.get_about().map(ToString::to_string).unwrap_or_default();
            let usage = sub.render_usage().to_string().replace("Usage: ", "");
            let mut entry = Entry::new(
                path.trim(),
                &about,
                &format!("{}. {}", about.trim_end_matches('.'), usage),
            );
            let own = |a: &&clap::Arg| {
                !a.is_hide_set() && !matches!(a.get_id().as_str(), "help" | "version" | "output")
            };
            let describe = |a: &clap::Arg| {
                let about = a.get_help().map(ToString::to_string);
                (a.to_string(), about.unwrap_or_default())
            };
            entry.options = sub.get_arguments().filter(own).map(describe).collect();
            entry.command = format!("v2rayr{}", path);
            list.push(entry);
        }
    }
    let mut list = Vec::new();
    let mut cli = Cli::command();
    cli.build();
    add(&mut cli, "", &mut list);
    list
}

fn setting_names() -> Vec<Entry> {
    let settings = settings::all().filter(|s| s.path != settings::AUTOSTART);
    let entry = |s: &settings::Setting| {
        let values = match s.choices {
            [] => String::new(),
            choices => format!(" Values: {}", choices.join(", ")),
        };
        let mut entry = Entry::new(s.path, s.label, &format!("{}{}", s.help, values));
        entry.command = format!("v2rayr config set {} ", s.path);
        entry
    };
    settings.map(entry).collect()
}

impl Default for Help {
    fn default() -> Self {
        let from = |lines: Lines| -> Vec<Entry> {
            let entry = |(left, right, help): &(&str, &str, &str)| Entry::new(left, right, help);
            lines.iter().map(entry).collect()
        };
        let folder = |name, path: std::path::PathBuf, help| {
            Entry::new(name, &path.display().to_string(), help)
        };
        let files = vec![
            folder("Servers and settings", paths::config_dir(), "Set V2RAYR_CONFIG_DIR to use another folder. v2rayr config backup <file> saves all of it."),
            folder("Cores and geo files", paths::bin_dir(), "Xray, sing-box, geoip.dat and geosite.dat."),
            folder("Logs", paths::log_dir(), "They hold the sites you open and never leave this computer."),
        ];
        let mut topics: Vec<(&str, Vec<Entry>)> = TEXTS
            .iter()
            .map(|(name, lines)| (*name, from(lines)))
            .collect();
        topics.push(("All commands for the shell", commands()));
        topics.push(("Setting names for v2rayr config set", setting_names()));
        topics.push(("Scripts, AI agents and exit codes", from(EXIT_CODES)));
        topics.push(("Files", files));
        let topic = |(name, entries)| Topic {
            name,
            is_open: name == FIRST_STEPS,
            entries,
        };
        Self {
            topics: topics.into_iter().map(topic).collect(),
            open_command: String::new(),
            search: String::new(),
            cursor: Cursor::default(),
        }
    }
}

impl Help {
    fn rows(&self) -> Vec<Row<'_>> {
        let query = self.search.to_lowercase();
        let words: Vec<String> = query.split_whitespace().map(str::to_string).collect();
        let mut rows = Vec::new();
        for (i, topic) in self.topics.iter().enumerate() {
            let is_open = topic.is_open || !words.is_empty();
            let name = topic.name.to_lowercase();
            let is_named = words.iter().all(|word| name.contains(word));
            let found = topic.entries.iter();
            let found = found.filter(|e| is_named || e.matches(&words));
            let found: Vec<&Entry> = found.collect();
            if found.is_empty() {
                continue;
            }
            rows.push(Row::Topic(i));
            for entry in found.into_iter().filter(|_| is_open) {
                rows.push(Row::Entry(entry));
                if !entry.command.is_empty() && entry.command == self.open_command {
                    rows.extend(entry.options.iter().map(Row::Option));
                }
            }
        }
        rows
    }

    pub fn row_count(&self) -> usize {
        self.rows().len()
    }

    /// Explanation of the selected line.
    pub fn detail(&self) -> String {
        match self.rows().get(self.cursor.selected) {
            Some(Row::Topic(_)) => "Enter opens or closes this part.".to_string(),
            Some(Row::Entry(entry)) if entry.help.is_empty() => entry.right.clone(),
            Some(Row::Entry(entry)) => entry.help.clone(),
            Some(Row::Option((_, about))) => about.clone(),
            None => String::new(),
        }
    }

    pub fn toggle(&mut self) {
        match self.rows().get(self.cursor.selected) {
            Some(Row::Topic(i)) if self.search.is_empty() => {
                let i = *i;
                self.topics[i].is_open = !self.topics[i].is_open;
            }
            Some(Row::Entry(entry)) if !entry.options.is_empty() => {
                self.open_command = match entry.command == self.open_command {
                    true => String::new(),
                    false => entry.command.clone(),
                };
            }
            _ => {}
        }
    }

    fn command(&self) -> Option<String> {
        match self.rows().get(self.cursor.selected)? {
            Row::Entry(entry) if !entry.command.is_empty() => Some(entry.command.clone()),
            _ => None,
        }
    }
}

impl App {
    pub fn copy_help_command(&mut self) {
        match self.help.command() {
            Some(command) => self.copy(command.clone(), &format!("'{}'", command.trim())),
            None => self.notify("Select a command or a setting name to copy it"),
        }
    }
}

pub fn draw(f: &mut Frame, app: &mut App, area: Rect) {
    let width = area.width as usize;
    let left_width = (width * 2 / 5).min(44);
    let right_width = width.saturating_sub(left_width + 6);
    let mut cursor = app.help.cursor;
    let help = &app.help;
    let rows = help.rows();
    cursor.clamp(rows.len());
    let range = cursor.window(area.height as usize, rows.len());
    let mut lines: Vec<Line> = range
        .map(|i| {
            let is_selected = i == cursor.selected;
            let (indent, left, right) = match &rows[i] {
                Row::Topic(topic) => {
                    let topic = &help.topics[*topic];
                    let is_open = topic.is_open || !help.search.is_empty();
                    let arrow = Span::from(if is_open { "▾ " } else { "▸ " }).dim();
                    let name = Span::from(topic.name).bold();
                    return row(is_selected, vec![arrow, name], width);
                }
                Row::Entry(entry) => ("  ", &entry.left, &entry.right),
                Row::Option((name, about)) => ("      ", name, about),
            };
            let left = pad(&format!("{}{}", indent, left), left_width);
            let right = Span::from(format!("  {}", fit(right, right_width))).dim();
            row(is_selected, vec![title_if(is_selected, left), right], width)
        })
        .collect();
    if lines.is_empty() {
        lines.push(Line::from("     Nothing matches.").dim());
    }
    app.help.cursor = cursor;
    f.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_is_listed_with_its_options() {
        let commands = commands();
        let connect = commands.iter().find(|c| c.left == "connect").unwrap();
        assert!(connect.options.iter().any(|(name, _)| name == "--fastest"));
        assert!(connect.help.contains("v2rayr connect"), "{}", connect.help);
        assert!(commands.iter().any(|c| c.left == "routing import"));
        assert!(!commands.iter().any(|c| c.left == "monitor"));
        for command in &commands {
            assert!(!command.right.is_empty(), "{}", command.left);
        }
    }

    #[test]
    fn search_looks_into_closed_topics() {
        let mut help = Help {
            search: "exit code".into(),
            ..Help::default()
        };
        let topic = help.topics.iter().find(|t| t.name.contains("exit codes"));
        let topic = topic.unwrap();
        assert!(!topic.is_open);
        for entry in &topic.entries {
            let is_shown = |row: &Row| matches!(row, Row::Entry(e) if std::ptr::eq(*e, entry));
            assert!(help.rows().iter().any(is_shown), "{}", entry.left);
        }
        help.search = "no such thing".into();
        assert_eq!(help.row_count(), 0);
        assert_eq!(help.detail(), "");
    }
}
