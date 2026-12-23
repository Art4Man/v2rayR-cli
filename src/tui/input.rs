use crate::models::app_config::RoutingMode;
use crate::services::app_logger;
use crate::tui::app::{App, Mode, Tab};
use crate::tui::form::Outcome;
use crate::tui::routing::{handle_rules, handle_rulesets};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

const PAGE: isize = 15;

/// Keys and what they do, grouped by where they work.
pub const HELP: &[(&str, &[(&str, &str)])] = &[
    (
        "Everywhere",
        &[
            ("Tab / Shift+Tab", "switch tab"),
            ("j k, arrows, PgUp PgDn, g G", "move"),
            ("r", "reload from disk"),
            ("l", "show or hide the core log"),
            ("q, Ctrl+C", "quit (the connection stays up)"),
        ],
    ),
    (
        "Servers",
        &[
            ("Enter, c / d", "connect / disconnect"),
            ("f", "test shown or marked, use the fastest"),
            ("a / e / x", "add / edit / delete"),
            ("Space / A / Esc", "mark / mark all shown / clear marks"),
            ("n", "group the marked servers, uses the fastest"),
            ("Ctrl+V / y / Q", "paste / copy link / show QR code"),
            ("/ / s / O", "search / sort / keep this order"),
            ("D / X", "remove duplicates / servers that failed"),
            ("Ctrl+R / Ctrl+T", "TCP ping: selected / all shown"),
            ("p / P", "real delay: selected / all shown"),
            ("m", "download speed: selected or marked, uses data"),
            ("Ctrl+P / i", "HTTP ping / external IP of this connection"),
            ("t / S", "TUN mode / system proxy"),
            ("1 2 3 / R", "rule, global, direct / rulesets"),
            ("C", "core used for this server"),
        ],
    ),
    (
        "Subscriptions",
        &[
            ("Enter / Backspace", "expand / collapse"),
            ("u / Ctrl+U / U", "update / through the proxy / update all"),
            ("Space", "enable or disable"),
            ("Ctrl+V", "add the URL in the clipboard"),
        ],
    ),
    (
        "Updates",
        &[
            ("u", "check"),
            ("i / I", "install the tested version / the newest"),
        ],
    ),
    (
        "Rulesets (R)",
        &[
            ("Enter / e", "use the ruleset / open its rules"),
            ("a / c / n / x", "new / copy / rename / delete"),
            ("Ctrl+V", "import JSON, also from v2rayN"),
            ("in the rules: a / e / x", "add / edit / delete"),
            ("in the rules: Space / J K", "on or off / move down, up"),
        ],
    ),
];

/// Text of a paste that arrived as key presses, which is what Windows terminals send.
/// Nobody types a link or JSON within one frame, and its letters must not run as commands.
pub fn typed_paste(events: &[Event]) -> Option<String> {
    let mut text = String::new();
    for event in events {
        let Event::Key(key) = event else { continue };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        match key.code {
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => text.push(c),
            KeyCode::Enter => text.push('\n'),
            // The Ctrl+V itself
            KeyCode::Char(_) => {}
            _ => return None,
        }
    }
    (text.len() >= 8 && text.contains(':')).then_some(text)
}

pub fn handle_events(app: &mut App, events: Vec<Event>) {
    if let Some(text) = typed_paste(&events) {
        handle_paste(app, &text);
        return;
    }
    for event in events {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => handle_key(app, key),
            Event::Paste(text) => handle_paste(app, &text),
            _ => {}
        }
        if app.should_quit {
            return;
        }
    }
}

fn handle_paste(app: &mut App, text: &str) {
    match (&app.mode, &mut app.form) {
        (Mode::Form, Some(form)) => form.insert(text),
        (Mode::Search, _) => {
            app.search.extend(text.chars().filter(|c| !c.is_control()));
            app.update_visible();
        }
        (Mode::Normal | Mode::Rulesets, _) => app.import(text),
        _ => {}
    }
}

pub fn handle_key(app: &mut App, key: KeyEvent) {
    if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
        app.should_quit = true;
        return;
    }
    // Typed text may be a password, so only command keys are logged
    if app.config.logging.app_log_key_events && app.mode == Mode::Normal {
        let message = format!("{:?} {:?} in {:?}", key.modifiers, key.code, app.tab);
        app_logger::info("key", &message);
    }
    match app.mode {
        Mode::Normal => handle_normal(app, key),
        Mode::Form => handle_form(app, key),
        Mode::Search => handle_search(app, key),
        Mode::Rulesets => handle_rulesets(app, key),
        Mode::Rules => handle_rules(app, key),
        Mode::Help | Mode::Qr(..) => app.mode = Mode::Normal,
    }
}

fn handle_form(app: &mut App, key: KeyEvent) {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if app.tab == Tab::Settings && ctrl && key.code == KeyCode::Char('r') {
        app.fill_default_settings();
        return;
    }
    let Some(form) = &mut app.form else {
        app.mode = Mode::Normal;
        return;
    };
    match form.handle_key(key) {
        Outcome::Editing => {}
        Outcome::Save => app.save_form(),
        Outcome::Cancel => app.close_form(),
    }
}

fn handle_search(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => {
            app.search.clear();
            app.mode = Mode::Normal;
        }
        KeyCode::Enter => app.mode = Mode::Normal,
        KeyCode::Down | KeyCode::Tab => app.move_cursor(1),
        KeyCode::Up | KeyCode::BackTab => app.move_cursor(-1),
        KeyCode::Backspace => {
            app.search.pop();
        }
        KeyCode::Char(c) => app.search.push(c),
        _ => {}
    }
    app.update_visible();
}

fn handle_normal(app: &mut App, key: KeyEvent) {
    // Any other key could change what the question was about, such as marking all servers
    if !matches!(key.code, KeyCode::Char('x') | KeyCode::Delete) && app.cancel_delete() {
        return;
    }
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        let on_list = matches!(app.tab, Tab::Servers | Tab::Subscriptions);
        match key.code {
            KeyCode::Char('v') => app.paste_clipboard(),
            KeyCode::Char('r') if on_list => app.test_servers(false, false),
            KeyCode::Char('t') if on_list => app.test_servers(true, false),
            KeyCode::Char('p') => app.http_ping(),
            KeyCode::Char('u') if app.tab == Tab::Subscriptions => app.update_selected_sub(true),
            _ => {}
        }
        return;
    }

    match key.code {
        KeyCode::Char('q') => app.should_quit = true,
        KeyCode::Char('?') | KeyCode::F(1) => app.mode = Mode::Help,
        KeyCode::Tab => app.switch_tab(true),
        KeyCode::BackTab => app.switch_tab(false),
        KeyCode::Down | KeyCode::Char('j') => app.move_cursor(1),
        KeyCode::Up | KeyCode::Char('k') => app.move_cursor(-1),
        KeyCode::PageDown => app.page_cursor(PAGE),
        KeyCode::PageUp => app.page_cursor(-PAGE),
        KeyCode::Home | KeyCode::Char('g') => app.page_cursor(isize::MIN / 2),
        KeyCode::End | KeyCode::Char('G') => app.page_cursor(isize::MAX / 2),
        KeyCode::Char('r') => app.refresh(),
        KeyCode::Char('l') if app.config.logging.network_log_enabled => {
            app.show_core_log = !app.show_core_log;
        }
        KeyCode::Esc => app.dismiss(),
        code => match app.tab {
            Tab::Servers => handle_servers(app, code),
            Tab::Subscriptions => handle_subscriptions(app, code),
            Tab::Settings => {
                if matches!(code, KeyCode::Enter | KeyCode::Char('e')) {
                    app.open_edit_form();
                }
            }
            Tab::Update => match code {
                KeyCode::Char('u') => app.check_updates(),
                KeyCode::Char('i') | KeyCode::Enter => app.install_selected(false),
                KeyCode::Char('I') => app.install_selected(true),
                _ => {}
            },
            Tab::Logs => {}
        },
    }
}

/// Keys for a selected server, wherever it is listed.
fn handle_server(app: &mut App, code: KeyCode) {
    match code {
        KeyCode::Char('c') => app.connect_selected(),
        KeyCode::Char('d') => app.disconnect(),
        KeyCode::Char('f') => app.connect_fastest(),
        KeyCode::Char('a') => app.open_add_form(),
        KeyCode::Char('e') => app.open_edit_form(),
        KeyCode::Char('x') | KeyCode::Delete => app.delete_selected(),
        KeyCode::Char('y') => app.copy_links(),
        KeyCode::Char('Q') => app.show_qr(),
        KeyCode::Char('p') => app.test_servers(false, true),
        KeyCode::Char('P') => app.test_servers(true, true),
        KeyCode::Char('m') => app.measure_speed(),
        KeyCode::Char('C') => app.cycle_core(),
        _ => {}
    }
}

fn handle_servers(app: &mut App, code: KeyCode) {
    match code {
        KeyCode::Enter => app.connect_selected(),
        KeyCode::Char(' ') => app.toggle_mark(),
        KeyCode::Char('A') => app.mark_all_visible(),
        KeyCode::Char('n') => app.create_group(),
        KeyCode::Char('D') => app.remove_duplicates(),
        KeyCode::Char('X') => app.mark_dead(),
        KeyCode::Char('i') => app.check_ip(),
        KeyCode::Char('t') => app.toggle_tun(),
        KeyCode::Char('S') => app.toggle_system_proxy(),
        KeyCode::Char('1') => app.set_routing_mode(RoutingMode::Rule),
        KeyCode::Char('2') => app.set_routing_mode(RoutingMode::Global),
        KeyCode::Char('3') => app.set_routing_mode(RoutingMode::Direct),
        KeyCode::Char('R') => app.open_rulesets(),
        KeyCode::Char('/') => app.mode = Mode::Search,
        KeyCode::Char('s') => app.cycle_sort(),
        KeyCode::Char('O') => app.keep_order(),
        _ => handle_server(app, code),
    }
}

fn handle_subscriptions(app: &mut App, code: KeyCode) {
    match code {
        KeyCode::Enter => app.toggle_expanded(),
        KeyCode::Backspace => app.collapse(),
        KeyCode::Char(' ') => app.toggle_sub_enabled(),
        KeyCode::Char('u') => app.update_selected_sub(false),
        KeyCode::Char('U') => app.update_all_subs(),
        _ => handle_server(app, code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_typed_at_once_is_a_paste() {
        let keys = |text: &str| -> Vec<Event> {
            let key = |c| Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
            text.chars().map(key).collect()
        };
        let link = "vless://id@example.org:443#x";
        assert_eq!(typed_paste(&keys(link)).as_deref(), Some(link));
        assert_eq!(typed_paste(&keys("jjjjjjjjjjjj")), None);
        assert_eq!(typed_paste(&keys("/a:b")), None);
    }
}
