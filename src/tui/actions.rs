//! Everything a tab can do, as a list that can be searched and run.

use crate::tui::app::{App, Mode, Tab};
use crate::tui::input;
use crate::utils::text::{short_id, truncate};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub struct Action {
    pub section: String,
    pub key: KeyEvent,
    pub text: &'static str,
    /// Uses ids, because names come from providers and could hold shell code
    pub shell: String,
}

impl Action {
    pub fn key_name(&self) -> String {
        match self.key.code {
            KeyCode::Char(' ') => "Space".to_string(),
            KeyCode::Char(c) if self.key.modifiers.contains(KeyModifiers::CONTROL) => {
                format!("Ctrl+{}", c.to_uppercase())
            }
            KeyCode::Char(c) => c.to_string(),
            KeyCode::Enter => "Enter".to_string(),
            code => code.to_string(),
        }
    }
}

pub fn all(app: &App) -> Vec<Action> {
    let mut list = Vec::new();
    let mut section;
    let mut add = |section: &str, key: KeyCode, text: &'static str, shell: &str| {
        list.push(Action {
            section: section.to_string(),
            key: KeyEvent::new(key, KeyModifiers::NONE),
            text,
            shell: shell.to_string(),
        });
    };
    let key = KeyCode::Char;
    // Upper case letters here mean Ctrl, see the end
    let ctrl = |c: char| KeyCode::Char(c.to_ascii_lowercase());
    let mut with_ctrl: Vec<&'static str> = Vec::new();

    let server = app.selected_server();
    let sub = app.selected_sub().filter(|_| app.tab == Tab::Subscriptions);
    let id = server.map_or("", |s| short_id(&s.id));
    if let Some(server) = server {
        section = truncate(&server.label(), 50);
        let connect = match app.tab {
            Tab::Servers => KeyCode::Enter,
            _ => key('c'),
        };
        add(
            &section,
            connect,
            "Connect",
            &format!("v2rayr connect {id}"),
        );
        add(
            &section,
            key('p'),
            "Test: open a page through it",
            &format!("v2rayr speed ping {id} --real"),
        );
        add(
            &section,
            key('b'),
            "Test the download speed (up to 25 MB)",
            &format!("v2rayr speed test {id}"),
        );
        add(
            &section,
            ctrl('R'),
            "Test only whether its port answers",
            &format!("v2rayr speed ping {id}"),
        );
        with_ctrl.push("Test only whether its port answers");
        add(
            &section,
            key('e'),
            "Edit",
            &format!("v2rayr server set {id} <field> <value>"),
        );
        add(
            &section,
            key('y'),
            "Copy link",
            &format!("v2rayr export {id}"),
        );
        add(
            &section,
            key('Q'),
            "Show a QR code for a phone",
            &format!("v2rayr export {id} --qr"),
        );
        let is_first = app.config.general.active_server_id.as_ref() == Some(&server.id);
        let (text, shell) = match app.place_of(&server.id) {
            _ if is_first => (
                "Fallback: choose backups, your 2nd and 3rd server",
                String::new(),
            ),
            None => (
                "Fallback: make it a backup, your 2nd or 3rd server",
                format!("add {id}"),
            ),
            Some(_) => (
                "Fallback: change its place as a backup, or take it out",
                format!("rm {id}"),
            ),
        };
        add(
            &section,
            key('F'),
            text,
            format!("v2rayr fallback {shell}").trim(),
        );
        add(
            &section,
            key('n'),
            "Put in a group, or take out",
            &format!("v2rayr server group <name> --members {id}"),
        );
        add(
            &section,
            key('C'),
            "Change the core it runs on",
            &format!("v2rayr server set {id} core_override xray"),
        );
        add(
            &section,
            key('x'),
            "Delete (asks first)",
            &format!("v2rayr server rm {id}"),
        );
    } else if let Some(sub) = sub {
        section = truncate(&sub.remarks, 50);
        let id = short_id(&sub.id);
        add(
            &section,
            KeyCode::Enter,
            "Show or hide its servers",
            &format!("v2rayr server list --sub {id}"),
        );
        add(
            &section,
            key('u'),
            "Update",
            &format!("v2rayr sub update {id}"),
        );
        add(
            &section,
            ctrl('U'),
            "Update only through the connection",
            &format!("v2rayr sub update {id} --proxy"),
        );
        with_ctrl.push("Update only through the connection");
        add(
            &section,
            key(' '),
            "Turn on or off",
            &format!("v2rayr sub set {id} enabled false"),
        );
        add(
            &section,
            key('e'),
            "Edit",
            &format!("v2rayr sub set {id} <field> <value>"),
        );
        add(&section, key('K'), "Move up", "");
        add(&section, key('J'), "Move down", "");
        add(
            &section,
            key('x'),
            "Delete with its servers (asks first)",
            &format!("v2rayr sub rm {id}"),
        );
    }
    match app.tab {
        Tab::Servers => {
            section = "All servers".to_string();
            let (text, shell) = match app.group() {
                Some(g) if g.is_sub => (
                    "Connect to the fastest of this group",
                    format!("v2rayr connect --fastest --sub {}", short_id(&g.id)),
                ),
                Some(g) => (
                    "Connect to this group, always the fastest of it",
                    format!("v2rayr connect {}", short_id(&g.id)),
                ),
                None => ("Connect to the fastest", "v2rayr connect --fastest".into()),
            };
            add(&section, key('f'), text, &shell);
            add(
                &section,
                key('P'),
                "Test all shown",
                "v2rayr speed ping --all --real",
            );
            add(
                &section,
                ctrl('T'),
                "Test only whether the ports answer",
                "v2rayr speed ping --all",
            );
            with_ctrl.push("Test only whether the ports answer");
            add(
                &section,
                key('a'),
                "Add a server by hand",
                "v2rayr server add --help",
            );
            add(
                &section,
                ctrl('V'),
                "Paste links, an address or a WireGuard file",
                "v2rayr import --clipboard",
            );
            with_ctrl.push("Paste links, an address or a WireGuard file");
            add(&section, key('/'), "Search", "");
            add(&section, key(' '), "Mark, to act on several", "");
            add(&section, key('A'), "Mark all shown", "");
            add(
                &section,
                key('X'),
                "Delete those that failed (asks first)",
                "v2rayr server prune",
            );
            add(
                &section,
                key('D'),
                "Delete duplicates",
                "v2rayr server dedupe",
            );
            add(
                &section,
                key('s'),
                "Change the order",
                "v2rayr server sort latency",
            );
            add(&section, key('O'), "Keep this order", "");
        }
        Tab::Subscriptions => {
            section = "All subscriptions".to_string();
            add(&section, key('U'), "Update all", "v2rayr sub update");
            add(
                &section,
                key('a'),
                "Add a subscription",
                "v2rayr sub add <address>",
            );
            add(
                &section,
                ctrl('V'),
                "Paste an address",
                "v2rayr sub add <address>",
            );
            with_ctrl.push("Paste an address");
            add(
                &section,
                key('P'),
                "Test the servers of this one",
                "v2rayr speed ping --all --real",
            );
            add(
                &section,
                key('f'),
                "Connect to the fastest of this one",
                "v2rayr connect --fastest --sub <id>",
            );
        }
        Tab::Settings => {
            section = "Settings".to_string();
            let path = app.selected_setting().map_or("<key>", |s| s.path);
            add(
                &section,
                KeyCode::Enter,
                "Change",
                &format!("v2rayr config set {path} <value>"),
            );
            add(&section, key('r'), "Default value", "");
            add(&section, key('/'), "Search", "");
        }
        Tab::Help => {
            section = "Help".to_string();
            add(
                &section,
                KeyCode::Enter,
                "Open or close a part",
                "v2rayr --help",
            );
            add(&section, key('/'), "Search", "");
            add(&section, key('y'), "Copy the selected command", "");
        }
        Tab::Update => {
            section = "Updates".to_string();
            let install = match app.component_cursor.selected {
                0 => "v2rayr update",
                _ => "v2rayr core install",
            };
            add(
                &section,
                key('u'),
                "Look for new versions",
                "v2rayr core version",
            );
            add(
                &section,
                key('i'),
                "Install the tested version, or put it in line",
                install,
            );
            add(
                &section,
                key('I'),
                "Install the newest version",
                "v2rayr core install --help",
            );
        }
    }
    if matches!(app.tab, Tab::Servers | Tab::Subscriptions) {
        add(&section, key('g'), "Next group", "v2rayr server list");
        add(
            &section,
            key('v'),
            "Choose the columns",
            "v2rayr config set general.columns address,type,delay",
        );
    }
    section.replace_range(.., "Everywhere");
    add(&section, key('d'), "Disconnect", "v2rayr disconnect");
    add(
        &section,
        key('l'),
        "Show or hide the log under the list",
        "v2rayr logs --follow",
    );
    add(
        &section,
        key('L'),
        "Log on the full screen, also of v2rayr itself",
        "v2rayr logs --app",
    );
    add(
        &section,
        key('t'),
        "TUN on or off: every program uses the connection",
        "v2rayr config set general.tun_mode true",
    );
    add(
        &section,
        key('S'),
        "System proxy on or off: browsers use the connection",
        "v2rayr proxy on",
    );
    add(
        &section,
        key('R'),
        "Route: which sites go direct, choose or edit",
        "v2rayr routing set <ruleset>",
    );
    add(
        &section,
        key('+'),
        "New route with your own rules",
        "v2rayr routing create <name>",
    );
    add(
        &section,
        key('1'),
        "Route by rules",
        "v2rayr config set routing.mode rule",
    );
    add(
        &section,
        key('2'),
        "Everything through the server",
        "v2rayr config set routing.mode global",
    );
    add(
        &section,
        key('3'),
        "Nothing through the server",
        "v2rayr config set routing.mode direct",
    );
    add(
        &section,
        key('i'),
        "Which address do sites see?",
        "v2rayr ip",
    );
    add(
        &section,
        ctrl('P'),
        "Test this connection",
        "v2rayr status --check",
    );
    with_ctrl.push("Test this connection");
    add(
        &section,
        KeyCode::F(1),
        "Help: explanations and all commands",
        "v2rayr --help",
    );
    add(&section, KeyCode::Tab, "Next tab", "");
    add(&section, key('q'), "Close, you stay connected", "");
    if app.tab == Tab::Update {
        list.retain(|a| a.text != "Which address do sites see?");
    }
    for action in list.iter_mut().filter(|a| with_ctrl.contains(&a.text)) {
        action.key.modifiers = KeyModifiers::CONTROL;
    }
    list
}

pub fn matching(app: &App) -> Vec<Action> {
    let query = app.action_search.to_lowercase();
    let mut actions = all(app);
    actions.retain(|a| {
        let text = format!("{} {}", a.text, a.section).to_lowercase();
        query.split_whitespace().all(|word| text.contains(word))
    });
    actions
}

/// Letters only search, so typing can never delete anything.
pub fn handle_key(app: &mut App, key: KeyEvent) {
    let count = matching(app).len();
    match key.code {
        KeyCode::Esc => app.mode = Mode::Normal,
        KeyCode::Down | KeyCode::Tab => app.action_cursor.step(1, count),
        KeyCode::Up | KeyCode::BackTab => app.action_cursor.step(-1, count),
        KeyCode::Enter => {
            let action = matching(app).into_iter().nth(app.action_cursor.selected);
            if let Some(action) = action {
                app.mode = Mode::Normal;
                input::handle_normal(app, action.key);
            }
        }
        KeyCode::Backspace => {
            app.action_search.pop();
            app.action_cursor = Default::default();
        }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.action_search.push(c);
            app.action_cursor = Default::default();
        }
        _ => {}
    }
}
