use crate::core::plan;
use crate::models::profile::{ConfigType, CoreType, ProfileItem, SortMode};
use crate::services::monitor::Health;
use crate::tui::app::{App, Mode, Phase, Status, Tab, COMPONENTS};
use crate::tui::form::{Field, Form};
use crate::tui::settings::Row;
use crate::tui::{actions, help, log, routing, start};
use crate::utils::paths;
use crate::utils::text::{format_bytes, local_time, printable, truncate};
use ratatui::prelude::*;
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};

const LOG_LINES: u16 = 8;
const LABEL_WIDTH: usize = 22;
const SLOW_MS: u32 = 600;
const DAY: i64 = 24 * 60 * 60;

fn width_of(text: &str) -> usize {
    Span::from(text).width()
}

fn start_of(text: &str, width: usize) -> &str {
    let ends = text.char_indices().map(|(i, c)| i + c.len_utf8());
    let fits = ends.take_while(|end| width_of(&text[..*end]) <= width);
    &text[..fits.last().unwrap_or(0)]
}

pub fn fit_end(text: &str, width: usize) -> String {
    let starts = text.char_indices().map(|(i, _)| i).chain([text.len()]);
    let mut fitting = starts.skip_while(|start| width_of(&text[*start..]) > width);
    text[fitting.next().unwrap_or(text.len())..].to_string()
}

/// Cuts the middle out, because names often differ only at the end.
pub fn fit(text: &str, width: usize) -> String {
    if width_of(text) <= width {
        return text.to_string();
    }
    let rest = width.saturating_sub(1);
    let end = fit_end(text, rest / 2);
    let start = start_of(text, rest - width_of(&end));
    format!("{}…{}", start.trim_end(), end)
}

pub fn pad(text: &str, width: usize) -> String {
    let text = fit(text, width);
    let missing = width.saturating_sub(width_of(&text));
    text + &" ".repeat(missing)
}

fn wrapped_height(line: &Line, width: usize) -> usize {
    let (mut height, mut used) = (1, 0);
    for word in line.to_string().split_inclusive(' ') {
        let length = width_of(word.trim_end());
        if used > 0 && used + length > width {
            height += 1;
            used = 0;
        }
        height += length.saturating_sub(1) / width.max(1);
        used += width_of(word);
    }
    height
}

pub fn bar(text: &str, width: usize) -> Line<'static> {
    Line::from(pad(text, width)).bold().reversed()
}

pub fn rule(title: &str, right: &str, width: usize) -> Line<'static> {
    let used = width_of(title) + width_of(right) + 8;
    Line::from(vec![
        Span::from("── ").dark_gray(),
        Span::from(title.to_string()).bold(),
        Span::from(format!(
            " {} {} ──",
            "─".repeat(width.saturating_sub(used)),
            right
        ))
        .dark_gray(),
    ])
}

/// Left and right part of a line. The right one goes first when there is no room.
fn sides<'a>(left: Line<'a>, right: Line<'a>, width: usize) -> Line<'a> {
    let Some(gap) = width.checked_sub(left.width() + right.width()) else {
        return left;
    };
    let mut line = left;
    line.push_span(" ".repeat(gap));
    line.spans.extend(right.spans);
    line
}

fn ago(timestamp: i64) -> String {
    let seconds = (chrono::Utc::now().timestamp() - timestamp).max(0);
    match seconds {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{} min ago", seconds / 60),
        3600..=86399 => format!("{} h ago", seconds / 3600),
        _ => format!("{} days ago", seconds / DAY),
    }
}

pub fn checked(health: &Health) -> String {
    format!("checked {}", ago(health.checked_at))
}

/// As many keys as fit. `?` and the last one always stay.
fn keys(items: &[(&str, &str)], width: usize) -> Line<'static> {
    let mut items = items.to_vec();
    let length = |items: &[(&str, &str)]| -> usize {
        let one = |(key, text): &(&str, &str)| width_of(key) + width_of(text) + 3;
        items.iter().map(one).sum()
    };
    while length(&items) > width + 1 && items.len() > 2 {
        let extra = items[..items.len() - 1].iter().rposition(|i| i.0 != "?");
        items.remove(extra.unwrap_or(0));
    }
    let spans = items.iter().flat_map(|(key, text)| {
        [
            Span::from(format!(" {}", key)).cyan(),
            Span::from(format!(" {} ", text)),
        ]
    });
    Line::from(spans.collect::<Vec<_>>())
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    if area.width < 20 || area.height < 10 {
        return f.render_widget("Too small", area);
    }
    let width = area.width as usize;
    let footer = footer(app, width);
    let footer_height = footer
        .iter()
        .map(|l| wrapped_height(l, width - 1))
        .sum::<usize>();
    let footer_height = (footer_height as u16).min(area.height / 2);
    let footer = Paragraph::new(footer).wrap(Wrap { trim: false });
    let indented = |area: Rect| Rect::new(1, area.y, area.width - 1, area.height);
    let keys_line = keys_for(app, width);

    if app.mode == Mode::Start {
        let [content, line, foot, hints] = Layout::vertical([
            Constraint::Min(3),
            Constraint::Length(1),
            Constraint::Length(footer_height),
            Constraint::Length(1),
        ])
        .areas(area);
        start::draw(f, app, content);
        f.render_widget(separator(width), line);
        f.render_widget(footer, indented(foot));
        f.render_widget(keys_line, hints);
        return;
    }

    let [head, tabs, line, content, line2, foot, hints] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(footer_height),
        Constraint::Length(1),
    ])
    .areas(area);
    f.render_widget(Paragraph::new(header(app, width)), head);
    f.render_widget(separator(width), line);
    f.render_widget(separator(width), line2);
    f.render_widget(footer, indented(foot));
    f.render_widget(keys_line, hints);

    app.log_fits = content.height >= LOG_LINES + 6;
    match app.mode {
        Mode::Log => {
            f.render_widget(log::title(app), tabs);
            return log::draw_full(f, app, content);
        }
        Mode::Actions => {
            f.render_widget(actions_title(app), tabs);
            return draw_actions(f, app, content);
        }
        _ => f.render_widget(tabs_line(app, width), tabs),
    }
    let panel = if app.show_log && app.log_fits {
        LOG_LINES
    } else {
        0
    };
    let [content, panel] =
        Layout::vertical([Constraint::Min(3), Constraint::Length(panel)]).areas(content);
    match app.tab {
        Tab::Servers => draw_servers(f, app, content),
        Tab::Subscriptions => draw_subscriptions(f, app, content),
        Tab::Settings => draw_settings(f, app, content),
        Tab::Update => draw_updates(f, app, content),
        Tab::Help => help::draw(f, app, content),
    }
    if panel.height > 0 {
        log::draw_panel(f, app, panel);
    }

    match &app.mode {
        Mode::Form => {
            if let Some(form) = &app.form {
                let area = popup(f, 76, form_height(form) + 2);
                let title = format!(" {} ", form.title);
                draw_form(f, form, area, &title);
            }
        }
        Mode::Rulesets => draw_rulesets(f, app),
        Mode::Rules => routing::draw_rules(f, app),
        Mode::Qr(title, qr) => draw_qr(f, title, qr),
        _ => {}
    }
}

fn separator(width: usize) -> Line<'static> {
    Line::from("─".repeat(width)).dark_gray()
}

fn header(app: &App, width: usize) -> Vec<Line<'static>> {
    let phase = app.phase();
    let checked = app.health.as_ref().map(checked).unwrap_or_default();
    let (state, right) = match phase {
        Phase::Connecting => (Span::from("… CONNECTING").yellow(), String::new()),
        Phase::Disconnecting => (Span::from("… DISCONNECTING").yellow(), String::new()),
        Phase::Checking => (
            Span::from("… CHECKING").yellow(),
            "does it work?".to_string(),
        ),
        Phase::Works(ms) => (
            Span::from("● CONNECTED").green(),
            format!("{} ms, {}", ms, checked),
        ),
        Phase::Untested => (Span::from("● CONNECTED").yellow(), "not tested".to_string()),
        Phase::NoTraffic => (Span::from("✗ NO TRAFFIC").red(), checked),
        Phase::Offline => (Span::from("✗ NO INTERNET").red(), checked),
        Phase::Restarting => (Span::from("… RESTARTING").yellow(), String::new()),
        Phase::Disconnected => (Span::from("○ NOT CONNECTED").red(), String::new()),
    };
    let name = match &app.busy {
        Some(name) => name.clone(),
        None => app.connected_name().unwrap_or_default(),
    };
    let right = format!("{} ", right);
    let state = state.bold();
    let mut room = width.saturating_sub(state.width() + width_of(&right) + 4);
    let mut right = Line::from(right);
    if room < width_of(&name).min(12) {
        room += right.width();
        right = Line::default();
    }
    right = match phase {
        Phase::Works(_) => right.green(),
        Phase::NoTraffic | Phase::Offline => right.red(),
        _ => right.dark_gray(),
    };
    let left = Line::from(vec![
        Span::from(" "),
        state,
        Span::from(format!("  {}", fit(&name, room))).bold(),
    ]);
    let style = right.style;
    let spans = right.spans.into_iter().map(|s| s.style(style));
    let first = sides(left, Line::from(spans.collect::<Vec<_>>()), width);
    vec![first, second_line(app, phase, width)]
}

fn second_line(app: &App, phase: Phase, width: usize) -> Line<'static> {
    let trouble = |text: &str| Line::from(format!(" {}", fit(text, width - 1))).yellow();
    match phase {
        Phase::NoTraffic => return trouble("Sites that need the server do not open."),
        Phase::Offline => return trouble("This computer has no network. It goes on by itself."),
        Phase::Restarting => return trouble("The core stopped and is started again."),
        Phase::Disconnected => {
            return match &app.problem {
                Some(problem) => {
                    let text = format!("{} ({})", printable(&problem.message), ago(problem.at));
                    trouble(&text)
                }
                None => Line::from(" Normal internet, not protected.").dark_gray(),
            };
        }
        _ => {}
    }
    let session = app.connection.as_ref().and_then(|c| c.session.as_ref());
    let config = session.map_or(&app.config, |s| &s.config);
    let is_tun = match &app.connection {
        Some(connection) => connection.is_tun(),
        None => config.general.tun_mode,
    };
    let users = match is_tun {
        true => "For all programs".to_string(),
        false if app.uses_system_proxy() => "For browsers, not all programs".to_string(),
        false => format!("Only for apps set to port {}", config.inbound.socks_port),
    };
    let lan = config.inbound.lan_login_port().is_some() || config.inbound.is_open_to_lan();
    let lan = if lan { ", and your network" } else { "" };
    let left = format!(" {}   {}{}", app.route_text(config), users, lan);
    let (up, down) = app.traffic.speed;
    let right = match (app.is_outdated(), (up, down)) {
        (true, _) => Line::from(Span::from("reconnect to apply ").yellow()),
        (false, (0, 0)) => Line::default(),
        (false, _) => Line::from(vec![
            Span::from("↓").dark_gray(),
            Span::from(format!("{}/s ", format_bytes(down))),
            Span::from("↑").dark_gray(),
            Span::from(format!("{}/s ", format_bytes(up))),
        ]),
    };
    let room = match app.is_outdated() {
        true => width.saturating_sub(right.width() + 1),
        false => width,
    };
    sides(Line::from(fit(&left, room)), right, width)
}

fn tabs_line(app: &App, width: usize) -> Line<'static> {
    let subscriptions = if width < 70 { "Subs" } else { "Subscriptions" };
    let tabs = [
        (Tab::Servers, "Servers"),
        (Tab::Subscriptions, subscriptions),
        (Tab::Settings, "Settings"),
        (Tab::Update, "Updates"),
        (Tab::Help, "Help"),
    ];
    let mut spans = vec![Span::from(" ")];
    spans.extend(tabs.into_iter().map(|(tab, name)| match tab == app.tab {
        true => Span::from(format!("[{}] ", name)).bold(),
        false => Span::from(format!(" {}  ", name)).dark_gray(),
    }));
    let left = Line::from(spans);

    let room = width.saturating_sub(left.width() + 1);
    let (text, stands_out) = tabs_note(app);
    let text = match stands_out {
        true => fit(&text, room),
        false => text,
    };
    let text = Span::from(format!("{} ", text));
    let right = match stands_out {
        true => text.cyan(),
        false => text.dark_gray(),
    };
    sides(left, Line::from(right), width)
}

fn tabs_note(app: &App) -> (String, bool) {
    if let Some((done, total)) = app.test_progress() {
        return (format!("testing {} of {}", done, total), true);
    }
    let search = match app.tab {
        Tab::Settings => &app.settings_search,
        Tab::Help => &app.help.search,
        _ => &app.search,
    };
    let is_searching = app.mode == Mode::Search;
    let on_list = matches!(app.tab, Tab::Servers | Tab::Settings | Tab::Help);
    if on_list && (is_searching || !search.is_empty()) {
        let cursor = if is_searching { "▏" } else { "" };
        return (format!("/ {}{}", printable(search), cursor), true);
    }
    if app.tab == Tab::Servers && !app.marked.is_empty() {
        return (format!("{} marked", app.marked.len()), true);
    }
    match app.tab {
        Tab::Settings | Tab::Help => ("/ search".to_string(), false),
        Tab::Update => (String::new(), false),
        Tab::Servers | Tab::Subscriptions => {
            let work = app.servers.iter().filter(|s| s.latency.is_some()).count();
            let has_failed = |s: &&ProfileItem| {
                s.latency.is_none() && (s.test_failed || app.test_notes.contains_key(&s.id))
            };
            let failed = app.servers.iter().filter(has_failed).count();
            let untested = app.servers.len() - work - failed;
            let text = match (work, untested) {
                (0, 0) if failed == 0 => String::new(),
                (0, n) if failed == 0 => format!("{} not tested", n),
                (work, 0) => format!("{} work, {} failed", work, failed),
                (work, untested) => format!("{} work, {} not tested", work, untested),
            };
            (text, false)
        }
    }
}

fn footer(app: &App, width: usize) -> Vec<Line<'static>> {
    let mut lines = match app.mode {
        Mode::Start => Vec::new(),
        Mode::Log => vec![Line::from(log::detail(app)).dark_gray()],
        Mode::Actions => {
            let mut matching = actions::matching(app).into_iter();
            let action = matching.nth(app.action_cursor.selected);
            let shell = action.map(|a| a.shell).unwrap_or_default();
            vec![match shell.is_empty() {
                true => Line::default(),
                false => Line::from(vec![
                    Span::from("Same from a shell:  ").dark_gray(),
                    Span::from(shell),
                ]),
            }]
        }
        _ => vec![detail(app, width)],
    };
    let line = |text: &str| Line::from(printable(text));
    lines.push(match (&app.question, &app.status) {
        (Some((_, text)), _) => line(text).yellow().bold(),
        (None, Some(Status::Error(text))) => line(text).red(),
        (None, Some(Status::Info(_))) if app.start.is_running && app.mode == Mode::Start => {
            Line::default()
        }
        (None, Some(Status::Info(text))) => line(text).yellow(),
        (None, None) => match (app.phase(), &app.mode) {
            (Phase::NoTraffic, Mode::Normal) => {
                line("f finds a working server. d goes back to normal internet, not protected.")
                    .yellow()
            }
            (Phase::Disconnected | Phase::Restarting, _) => Line::default(),
            (_, Mode::Normal) => line("Closing with q keeps you connected.").dark_gray(),
            (_, Mode::Log) if app.log.view != log::View::App => {
                line("Sites you open are listed here. The files stay on this computer.").dark_gray()
            }
            _ => Line::default(),
        },
    });
    lines
}

fn detail(app: &App, width: usize) -> Line<'static> {
    let two = |name: &str, text: String| {
        let name = fit(&printable(name), width / 2);
        let room = width.saturating_sub(width_of(&name) + 5);
        Line::from(vec![
            Span::from(format!("{}   ", name)).bold(),
            Span::from(fit(&printable(&text), room)).dark_gray(),
        ])
    };
    if let Some(server) = app.selected_server() {
        return two(&server.label(), server_facts(app, server).join("   "));
    }
    match app.tab {
        Tab::Subscriptions => match app.selected_sub() {
            Some(sub) => {
                let mut facts = vec![format!(
                    "updated {}",
                    local_time(sub.last_updated, "%Y-%m-%d %H:%M")
                )];
                facts.extend(sub.auto_update_interval.map(|m| format!("every {} min", m)));
                facts.extend(sub.usage.as_ref().map(ToString::to_string));
                facts.push(sub.url.clone());
                two(&sub.remarks, facts.join("   "))
            }
            None => Line::default(),
        },
        Tab::Settings => Line::from(match app.setting_rows().get(app.settings_cursor.selected) {
            Some(Row::Setting(setting)) => setting.help.to_string(),
            Some(Row::Group(_)) => "Enter opens or closes this group.".to_string(),
            None => String::new(),
        }),
        Tab::Help => Line::from(app.help.detail()),
        Tab::Update => Line::from(format!("Installed in {}", paths::bin_dir().display())),
        Tab::Servers => Line::default(),
    }
}

fn server_facts(app: &App, server: &ProfileItem) -> Vec<String> {
    let mut facts = Vec::new();
    let note = app
        .test_notes
        .get(&server.id)
        .filter(|n| !matches!(n.as_str(), "..." | "failed"));
    facts.extend(note.map(|n| format!("test: {}", n)));
    if server.config_type == ConfigType::Group {
        let count = plan::group_members(server, &app.servers).len();
        facts.push(format!("uses the fastest of {} servers", count));
        return facts;
    }
    facts.push(format!("{}:{}", server.address, server.port));
    let mut kind = vec![server.config_type.to_string(), server.network.to_string()];
    let security = server.stream_security.to_string();
    kind.extend((security != "none").then_some(security));
    facts.push(kind.join(", "));
    facts.extend(server.speed.map(|speed| format!("{:.1} MB/s", speed)));
    let raw = |core| server.raw_config(core).is_some();
    let custom = match server.core_override {
        Some(core) => raw(core),
        None => raw(CoreType::Xray) || raw(CoreType::Singbox),
    };
    facts.extend(server.core_override.map(|core| core.label().to_string()));
    facts.extend(custom.then(|| "custom config".to_string()));
    facts
}

fn keys_for(app: &App, width: usize) -> Line<'static> {
    if app.question.is_some() {
        return keys(&[("y", "yes"), ("any other key", "cancel")], width);
    }
    let items: &[(&str, &str)] = match (&app.mode, app.tab) {
        (Mode::Form, _) => {
            let several = app.form.as_ref().is_some_and(|f| f.fields.len() > 1);
            match several {
                true => &[
                    ("F2", "save"),
                    ("↑ ↓", "move"),
                    ("← →", "change"),
                    ("Esc", "cancel"),
                ],
                false => &[("Enter", "save"), ("Esc", "cancel")],
            }
        }
        (Mode::Search, _) => &[
            ("type", "to search"),
            ("↑ ↓", "move"),
            ("Enter", "keep"),
            ("Esc", "clear"),
        ],
        (Mode::Rulesets, _) => &[
            ("Enter", "use"),
            ("e", "rules"),
            ("a", "new"),
            ("Ctrl+V", "import"),
            ("c", "copy"),
            ("n", "rename"),
            ("x", "delete"),
            ("Esc", "close"),
        ],
        (Mode::Rules, _) => &[
            ("e", "edit"),
            ("a", "add"),
            ("Space", "on/off"),
            ("J K", "move"),
            ("x", "delete"),
            ("Esc", "back"),
        ],
        (Mode::Actions, _) => &[("↑ ↓", "choose"), ("Enter", "run it"), ("Esc", "close")],
        (Mode::Log, _) => &[
            ("Tab", "show others"),
            ("/", "search"),
            ("↑", "pause"),
            ("End", "live"),
            ("y", "copy"),
            ("Esc", "back"),
        ],
        (Mode::Start, _) => &[
            ("Enter", "start"),
            ("Esc", "skip and open the list"),
            ("Ctrl+C", "close"),
        ],
        (Mode::Qr(..), _) => &[("any key", "close")],
        (Mode::Normal, Tab::Servers) => &[
            ("Enter", "connect"),
            ("f", "fastest"),
            ("d", "disconnect"),
            ("/", "search"),
            ("l", "log"),
            ("?", "all actions"),
            ("q", "close"),
        ],
        (Mode::Normal, Tab::Subscriptions) => &[
            ("Enter", "open"),
            ("u", "update"),
            ("U", "update all"),
            ("a", "add"),
            ("l", "log"),
            ("?", "all actions"),
            ("q", "close"),
        ],
        (Mode::Normal, Tab::Settings) => &[
            ("Enter", "change"),
            ("/", "search"),
            ("r", "default value"),
            ("?", "all actions"),
            ("q", "close"),
        ],
        (Mode::Normal, Tab::Help) => &[
            ("Enter", "open"),
            ("/", "search"),
            ("y", "copy command"),
            ("?", "all actions"),
            ("q", "close"),
        ],
        (Mode::Normal, Tab::Update) => &[
            ("u", "look for updates"),
            ("i", "install"),
            ("?", "all actions"),
            ("q", "close"),
        ],
    };
    keys(items, width)
}

/// Text and colour of a test result. The words say the same as the colour.
fn delay(app: &App, server: &ProfileItem) -> (String, Color) {
    if app.test_notes.get(&server.id).is_some_and(|n| n == "...") {
        return ("testing".to_string(), Color::Yellow);
    }
    if server.test_failed || app.test_notes.contains_key(&server.id) {
        return ("failed".to_string(), Color::Red);
    }
    let Some(ms) = server.latency else {
        if let Some(ms) = app.port_pings.get(&server.id) {
            return (format!("port {} ms", ms), Color::DarkGray);
        }
        return match server.config_type {
            ConfigType::Group => ("group".to_string(), Color::DarkGray),
            _ => ("not tested".to_string(), Color::DarkGray),
        };
    };
    let days = server
        .tested_at
        .map_or(0, |t| (chrono::Utc::now().timestamp() - t) / DAY);
    let age = match days {
        ..=0 => String::new(),
        1 => ", 1 day old".to_string(),
        n => format!(", {} days old", n),
    };
    match ms {
        SLOW_MS.. => (format!("{} ms, slow{}", ms, age), Color::Yellow),
        _ if days > 0 => (format!("{} ms{}", ms, age), Color::DarkGray),
        200.. => (format!("{} ms", ms), Color::Yellow),
        _ => (format!("{} ms", ms), Color::Green),
    }
}

struct ListRow {
    mark: Span<'static>,
    name: String,
    right: String,
    color: Color,
}

impl ListRow {
    fn line(self, width: usize, is_selected: bool) -> Line<'static> {
        let right = format!(" {} ", self.right);
        let room = width.saturating_sub(3 + width_of(&right));
        let name = pad(&printable(&self.name), room);
        if is_selected {
            return bar(&format!(">{} {}{}", self.mark.content, name, right), width);
        }
        let name = Span::from(name);
        Line::from(vec![
            Span::from(" "),
            self.mark,
            Span::from(" "),
            match self.color {
                Color::Red => name.dark_gray(),
                _ => name,
            },
            Span::from(right).fg(self.color),
        ])
    }
}

fn server_row(app: &App, server: &ProfileItem, indent: &str) -> ListRow {
    let (text, color) = delay(app, server);
    let right = match (app.sort, server.speed) {
        (SortMode::Speed, Some(speed)) => format!("{:.1} MB/s", speed),
        _ => text,
    };
    let mark = match app.is_connected_to(server) {
        true if matches!(app.phase(), Phase::NoTraffic | Phase::Offline) => Span::from("✗").red(),
        true => Span::from("●").green(),
        false if app.marked.contains(&server.id) => Span::from("+").cyan(),
        false => Span::from(" "),
    };
    ListRow {
        mark,
        name: format!("{}{}", indent, server.label()),
        right,
        color,
    }
}

fn draw_empty(f: &mut Frame, area: Rect, title: &str, items: &[(&str, &str)]) {
    let mut lines = vec![
        Line::default(),
        Line::from(format!("   {}", title)),
        Line::default(),
    ];
    lines.extend(items.iter().map(|(key, text)| {
        Line::from(vec![
            Span::from(format!("   {:<9}", key)).cyan(),
            Span::from(text.to_string()),
        ])
    }));
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

fn draw_servers(f: &mut Frame, app: &mut App, area: Rect) {
    if app.servers.is_empty() {
        let items = [
            ("Ctrl+V", "paste links or an address from your provider"),
            ("a", "add a server by hand"),
        ];
        return draw_empty(f, area, "No servers yet.", &items);
    }
    if app.visible.is_empty() {
        return draw_empty(
            f,
            area,
            "No server matches.",
            &[("Esc", "clear the search")],
        );
    }
    let [title, list] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);
    let width = area.width as usize;
    let (name, right) = match app.sort {
        SortMode::Default => ("Name, in your own order", "Delay"),
        SortMode::Name => ("Name, sorted", "Delay"),
        SortMode::Latency => ("Name", "Delay, fastest first"),
        SortMode::Speed => ("Name", "Speed, fastest first"),
        SortMode::Protocol => ("Name, sorted by protocol", "Delay"),
    };
    let left = Line::from(Span::from(format!("   {}", name)).dark_gray());
    let right = Line::from(Span::from(format!("{} ", right)).dark_gray());
    f.render_widget(sides(left, right, width), title);

    let range = app
        .server_cursor
        .window(list.height as usize, app.visible.len());
    let lines: Vec<Line> = range
        .map(|position| {
            let server = &app.servers[app.visible[position]];
            let is_selected = position == app.server_cursor.selected;
            server_row(app, server, "").line(width, is_selected)
        })
        .collect();
    f.render_widget(Paragraph::new(lines), list);
}

fn draw_subscriptions(f: &mut Frame, app: &mut App, area: Rect) {
    if app.subscriptions.is_empty() {
        let items = [
            ("Ctrl+V", "paste the address from your provider"),
            ("a", "add one by hand"),
        ];
        return draw_empty(f, area, "No subscriptions yet.", &items);
    }
    let width = area.width as usize;
    let range = app
        .sub_cursor
        .window(area.height as usize, app.sub_tree.len());
    let lines: Vec<Line> = range
        .map(|position| {
            let row = app.sub_tree[position];
            let is_selected = position == app.sub_cursor.selected;
            if let Some(index) = row.server {
                return server_row(app, &app.servers[index], "  ").line(width, is_selected);
            }
            let sub = &app.subscriptions[row.sub];
            let arrow = if app.is_expanded(&sub.id) {
                "▾"
            } else {
                "▸"
            };
            ListRow {
                mark: Span::from(arrow).cyan(),
                name: format!("{} ({})", sub.remarks, sub.profile_count),
                right: match (sub.enabled, sub.last_updated) {
                    (false, _) => "off".to_string(),
                    (true, Some(at)) => format!("updated {}", ago(at)),
                    (true, None) => "never updated".to_string(),
                },
                color: Color::DarkGray,
            }
            .line(width, is_selected)
        })
        .collect();
    f.render_widget(Paragraph::new(lines), area);
}

fn draw_settings(f: &mut Frame, app: &mut App, area: Rect) {
    let width = area.width as usize;
    let is_searching = !app.settings_search.is_empty();
    let label_width = (width / 2).clamp(20, 36);
    let mut lines = Vec::new();
    let mut selected_line = 0;
    if !is_searching {
        lines.push(Line::from(" Common").bold());
    }
    let mut in_group = false;
    for (i, row) in app.setting_rows().iter().enumerate() {
        let is_selected = i == app.settings_cursor.selected;
        let text = match row {
            Row::Group(name) => {
                if !in_group {
                    lines.push(Line::default());
                    lines.push(Line::from(" Advanced").bold());
                }
                in_group = true;
                let arrow = if app.open_groups.contains(name) {
                    "▾"
                } else {
                    "▸"
                };
                format!("{} {}", arrow, name)
            }
            Row::Setting(setting) => {
                let indent = if in_group { "    " } else { "" };
                let label = format!("{}{}", indent, setting.label);
                let value = printable(&app.setting_value(setting));
                let room = width.saturating_sub(label_width + 4);
                if !is_selected {
                    let value = Span::from(fit(&value, room));
                    lines.push(Line::from(vec![
                        Span::from(format!("   {}", pad(&label, label_width))),
                        match value.content.as_ref() {
                            "off" | "-" => value.dark_gray(),
                            _ => value,
                        },
                    ]));
                    continue;
                }
                let path = match width >= 110 {
                    true => format!("   {}", setting.path),
                    false => String::new(),
                };
                format!("{}{}{}", pad(&label, label_width), value, path)
            }
        };
        if is_selected {
            selected_line = lines.len();
            lines.push(bar(&format!(" > {}", text), width));
        } else {
            lines.push(Line::from(format!("   {}", text)));
        }
    }
    if app.setting_rows().is_empty() {
        lines.push(Line::from("   No setting matches.").dark_gray());
    }
    let scroll = (selected_line + 2)
        .saturating_sub(area.height as usize)
        .min(lines.len().saturating_sub(area.height as usize));
    f.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), area);
}

fn actions_title(app: &App) -> Line<'static> {
    Line::from(vec![
        Span::from(" What do you want to do?   ").bold(),
        Span::from("type to search: ").dark_gray(),
        Span::from(format!("{}▏", printable(&app.action_search))).cyan(),
    ])
}

fn draw_actions(f: &mut Frame, app: &App, area: Rect) {
    let width = area.width as usize;
    let mut lines = Vec::new();
    let mut selected_line = 0;
    let mut section = String::new();
    for (i, action) in actions::matching(app).into_iter().enumerate() {
        if action.section != section {
            lines.push(Line::from(format!(" {}", printable(&action.section))).bold());
            section = action.section.clone();
        }
        let key = action.key_name();
        if i == app.action_cursor.selected {
            selected_line = lines.len();
            lines.push(bar(&format!(" > {:<8}{}", key, action.text), width));
        } else {
            lines.push(Line::from(vec![
                Span::from(format!("   {:<8}", key)).cyan(),
                Span::from(action.text),
            ]));
        }
    }
    if lines.is_empty() {
        lines.push(Line::from("   Nothing matches.").dark_gray());
    }
    let scroll = (selected_line + 2)
        .saturating_sub(area.height as usize)
        .min(lines.len().saturating_sub(area.height as usize));
    f.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), area);
}

pub fn popup(f: &mut Frame, width: u16, height: u16) -> Rect {
    let area = f.area();
    let (width, height) = (width.min(area.width), height.min(area.height));
    let area = Rect::new(
        (area.width - width) / 2,
        (area.height - height) / 2,
        width,
        height,
    );
    f.render_widget(Clear, area);
    area
}

fn form_height(form: &Form) -> u16 {
    let sections = form.fields.iter().filter(|f| !f.section.is_empty()).count();
    (form.fields.len() + sections) as u16
}

fn draw_form(f: &mut Frame, form: &Form, area: Rect, title: &str) {
    let block = Block::bordered()
        .title(title.to_string())
        .border_style(Style::new().cyan());
    let inner = block.inner(area);
    f.render_widget(block, area);

    let value_width = (inner.width as usize).saturating_sub(LABEL_WIDTH + 3);
    let mut lines = Vec::new();
    let mut active_line = 0;
    for (i, field) in form.fields.iter().enumerate() {
        if !field.section.is_empty() {
            lines.push(Line::from(format!(" {}", field.section)).bold());
        }
        if i == form.active {
            active_line = lines.len();
        }
        lines.push(form_line(form, field, i == form.active, value_width));
    }
    let scroll = (active_line + 1).saturating_sub(inner.height as usize);
    f.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), inner);
}

fn form_line<'a>(form: &Form, field: &'a Field, active: bool, width: usize) -> Line<'a> {
    let value = if active && !field.choices.is_empty() {
        let shown = if field.value.is_empty() {
            "automatic"
        } else {
            &field.value
        };
        format!("< {} >", shown)
    } else if active {
        // Keep the cursor in view when the text is longer than the field
        let skip = (form.cursor + 1).saturating_sub(width);
        let before: String = field.value.chars().take(form.cursor).skip(skip).collect();
        let after: String = field.value.chars().skip(form.cursor).collect();
        format!("{}▏{}", before, after)
    } else {
        field.value.clone()
    };
    let label = format!(" {:<LABEL_WIDTH$}", field.label);
    if active {
        Line::from(vec![
            Span::from(label).cyan().bold(),
            Span::from(value).reversed(),
        ])
    } else {
        Line::from(vec![Span::from(label), Span::from(value).yellow()])
    }
}

fn draw_updates(f: &mut Frame, app: &App, area: Rect) {
    let mut lines = Vec::new();
    for (i, component) in COMPONENTS.into_iter().enumerate() {
        let state = &app.components[component as usize];
        let selected = i == app.component_cursor.selected;
        let name = format!(" {} {}", if selected { ">" } else { " " }, component.name());
        lines.push(if selected {
            Line::from(name).cyan().bold()
        } else {
            Line::from(name).bold()
        });

        let installed = match &state.installed {
            Some(version) => Span::from(version.clone()).green(),
            None => Span::from("not installed, i installs it").red(),
        };
        lines.push(Line::from(vec![Span::from("     Installed  "), installed]));

        let up_to_date = match (&state.installed, &state.available) {
            (Some(installed), Some(available)) => {
                installed.contains(available.trim_start_matches('v'))
            }
            _ => false,
        };
        let status = match (&state.progress, &state.available) {
            (Some(progress), _) => Span::from(progress.clone()).yellow(),
            (None, Some(_)) if up_to_date => Span::from("up to date").green(),
            (None, Some(version)) => Span::from(format!("{} available", version)).yellow(),
            (None, None) => Span::from("u looks for new versions").dark_gray(),
        };
        lines.push(Line::from(vec![Span::from("     Status     "), status]));
        lines.push(Line::default());
    }
    f.render_widget(Paragraph::new(lines), area);
}

fn draw_rulesets(f: &mut Frame, app: &App) {
    let area = popup(f, 50, app.rulesets.len() as u16 + 2);
    let lines: Vec<Line> = app
        .rulesets
        .iter()
        .enumerate()
        .map(|(i, ruleset)| {
            let active = ruleset.id == app.config.routing.active_ruleset;
            let line = Line::from(format!(
                " {} {}",
                if active { "●" } else { " " },
                ruleset.remarks
            ));
            if i == app.ruleset_cursor.selected {
                line.cyan().reversed()
            } else {
                line
            }
        })
        .collect();
    let scroll = (app.ruleset_cursor.selected + 3).saturating_sub(area.height as usize);
    let block = Block::bordered()
        .title(" Route: which sites go direct ")
        .cyan();
    let list = Paragraph::new(lines).block(block);
    f.render_widget(list.scroll((scroll as u16, 0)), area);
}

fn draw_qr(f: &mut Frame, title: &str, qr: &str) {
    let width = qr.lines().next().map_or(0, |l| l.chars().count()) as u16;
    let height = qr.lines().count() as u16;
    let screen = f.area();
    if width > screen.width || height > screen.height {
        let area = popup(f, 60, 4);
        let text = format!("The code needs {} columns and {} lines.", width, height);
        let block = Block::bordered().title(" Terminal too small ");
        f.render_widget(Paragraph::new(text).block(block), area);
        return;
    }
    let area = popup(f, width, height);
    // Fixed colours: scanners need dark modules on a light background in any theme
    let style = Style::new().fg(Color::Black).bg(Color::White);
    f.render_widget(Paragraph::new(qr.to_string()).style(style), area);
    if area.y > 0 {
        let above = Rect::new(area.x, area.y - 1, area.width, 1);
        f.render_widget(Clear, above);
        f.render_widget(Paragraph::new(truncate(title, width as usize)), above);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_lose_their_middle() {
        assert_eq!(fit("Germany 01", 10), "Germany 01");
        assert_eq!(fit("Germany Frankfurt 25", 9), "Germ…t 25");
        assert_eq!(pad("ab", 4), "ab  ");
        for width in 0..12 {
            assert!(width_of(&fit("🇩🇪 سرور آلمان 日本語", width)) <= width.max(1));
        }
    }

    #[test]
    fn help_and_close_are_always_shown() {
        let items = [
            ("Enter", "connect"),
            ("f", "fastest"),
            ("?", "all"),
            ("q", "close"),
        ];
        let line = keys(&items, 20).to_string();
        assert!(line.contains("? all") && line.contains("q close"), "{line}");
        assert!(keys(&items, 80).to_string().contains("f fastest"));
    }
}
