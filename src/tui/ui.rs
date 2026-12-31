use crate::core::plan::chain;
use crate::models::profile::{CoreType, ProfileItem, SortMode};
use crate::models::routing::RoutingRuleset;
use crate::services::self_update;
use crate::tui::app::{
    count_of, App, Component, Mode, Phase, Status, Tab, COMPONENTS, RUNNING_VERSION,
};
use crate::tui::columns::Table;
use crate::tui::form::{Field, Form};
use crate::tui::settings::Row;
use crate::tui::{actions, columns, fallback, groups, header, help, log, routing, start};
use crate::utils::paths;
use crate::utils::text::{printable, truncate};
use ratatui::prelude::*;
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};

const LOG_LINES: u16 = 8;
const LABEL_WIDTH: usize = 22;
pub const SLOW_MS: u32 = 600;
/// Background and text of the selected row. Fixed, so that they fit each other in any theme.
const RAISED: Color = Color::Indexed(236);
const ON_RAISED: Color = Color::Indexed(255);
/// The full top bar needs this much, smaller windows get two plain lines
const FULL_WIDTH: usize = 88;
const FULL_HEIGHT: u16 = 28;
const DAY: i64 = 24 * 60 * 60;

pub fn width_of(text: &str) -> usize {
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

pub fn selected_style() -> Style {
    Style::new().bg(RAISED).fg(ON_RAISED)
}

/// A row of a list. The selected one is raised and has a mark at its start.
pub fn row(is_selected: bool, spans: Vec<Span<'static>>, width: usize) -> Line<'static> {
    if !is_selected {
        let mut line = Line::from("   ");
        line.spans.extend(spans);
        return line;
    }
    let mut line = Line::from(" ");
    line.push_span(Span::from("› ").cyan().bold());
    line.spans.extend(spans.into_iter().map(|mut span| {
        span.style = span.style.remove_modifier(Modifier::DIM);
        span
    }));
    let missing = width.saturating_sub(line.width());
    line.push_span(" ".repeat(missing));
    line.style(selected_style())
}

pub fn title_if(is_selected: bool, text: String) -> Span<'static> {
    match is_selected {
        true => Span::from(text).bold(),
        false => Span::from(text),
    }
}

/// Names in one line and a blue mark under the current one.
pub fn tab_lines(
    start: Vec<Span<'static>>,
    names: &[(&str, bool)],
    right: Line<'static>,
    width: usize,
) -> Vec<Line<'static>> {
    let mut names_line = Line::from(start);
    let mut mark = Line::default();
    for (name, is_current) in names {
        if *is_current {
            mark = Line::from(vec![
                Span::from(" ".repeat(names_line.width())),
                Span::from("▔".repeat(width_of(name))).cyan(),
            ]);
        }
        let name = Span::from(name.to_string());
        names_line.push_span(match is_current {
            true => name.bold(),
            false => name.dim(),
        });
        names_line.push_span("   ");
    }
    vec![sides(names_line, right, width), mark]
}

/// Left and right part of a line. The right one goes first when there is no room.
pub fn sides<'a>(left: Line<'a>, right: Line<'a>, width: usize) -> Line<'a> {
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

/// As many keys as fit. `?` and the last one always stay.
pub fn keys(items: &[(&str, &str)], width: usize) -> Line<'static> {
    let mut items = items.to_vec();
    let length = |items: &[(&str, &str)]| -> usize {
        let one = |(key, text): &(&str, &str)| width_of(key) + width_of(text) + 3;
        items.iter().map(one).sum()
    };
    while length(&items) > width && items.len() > 2 {
        let extra = items[..items.len() - 1].iter().rposition(|i| i.0 != "?");
        items.remove(extra.unwrap_or(0));
    }
    let spans = items.iter().flat_map(|(key, text)| {
        [
            Span::from(format!("  {}", key)).bold(),
            Span::from(format!(" {}", text)).dim(),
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
    let is_compact = width < FULL_WIDTH || area.height < FULL_HEIGHT;
    app.is_compact = is_compact;
    let is_start = app.mode == Mode::Start;

    let head = match is_start {
        true => Vec::new(),
        false => header::draw(app, width, is_compact),
    };
    // Keeps the bar from touching the tabs
    let head_height = head.len() + usize::from(!is_compact && !is_start);
    let tabs = match app.mode {
        Mode::Start => Vec::new(),
        Mode::Log => log::tabs(app, width),
        Mode::Actions => vec![actions_title(app), Line::default()],
        _ => tabs(app, width),
    };
    let is_list = is_list(app);
    let table = is_list.then(|| {
        let indices: Vec<usize> = match app.tab {
            Tab::Subscriptions => app.sub_tree.iter().filter_map(|r| r.server).collect(),
            _ => app.visible.clone(),
        };
        Table::new(app, width, indices.iter().map(|i| &app.servers[*i]))
    });

    let foot = footer(app, table.as_ref(), width);
    let foot_height = |line: &Line| wrapped_height(line, width - 3);
    let foot_height = foot.iter().map(foot_height).sum::<usize>() as u16;
    let [head_area, tabs_area, mut content, foot_area, keys_area] = Layout::vertical([
        Constraint::Length(head_height as u16),
        Constraint::Length(tabs.len() as u16),
        Constraint::Min(3),
        Constraint::Length(foot_height.min(area.height / 2)),
        Constraint::Length(1),
    ])
    .areas(area);
    f.render_widget(Paragraph::new(head), head_area);
    f.render_widget(Paragraph::new(tabs), tabs_area);
    let foot = Paragraph::new(foot).wrap(Wrap { trim: false });
    let indented = Rect::new(2, foot_area.y, area.width - 3, foot_area.height);
    f.render_widget(foot, indented);
    f.render_widget(keys_for(app, width), keys_area);

    app.log_fits = content.height >= LOG_LINES + 6;
    match app.mode {
        Mode::Start => return start::draw(f, app, content),
        Mode::Log => return log::draw_full(f, app, content),
        Mode::Actions => return draw_actions(f, app, content),
        _ => {}
    }
    let panel_height = match app.mode {
        Mode::Groups => groups::panel_height(app),
        Mode::Columns => columns::PANEL_HEIGHT,
        Mode::Fallback => fallback::panel_height(app),
        _ if app.show_log && app.log_fits => LOG_LINES,
        _ => 0,
    };
    let areas = [Constraint::Min(0), Constraint::Length(panel_height)];
    let [above, panel] = Layout::vertical(areas).areas(content);
    content = above;
    match app.mode {
        Mode::Groups => groups::draw_panel(f, app, panel),
        Mode::Columns => columns::draw_panel(f, app, table.as_ref(), panel),
        Mode::Fallback => fallback::draw_panel(f, app, panel),
        _ if panel_height > 0 => log::draw_panel(f, app, panel),
        _ => {}
    }
    match (app.tab, table) {
        (Tab::Servers, Some(table)) => draw_servers(f, app, &table, content),
        (Tab::Subscriptions, Some(table)) => draw_subscriptions(f, app, &table, content),
        (Tab::Servers | Tab::Subscriptions, None) => draw_empty_list(f, app, content),
        (Tab::Settings, _) => draw_settings(f, app, content),
        (Tab::Update, _) => draw_updates(f, app, content),
        (Tab::Help, _) => help::draw(f, app, content),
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

fn is_list(app: &App) -> bool {
    match app.tab {
        Tab::Servers => !app.visible.is_empty(),
        Tab::Subscriptions => !app.sub_tree.is_empty(),
        _ => false,
    }
}

fn tabs(app: &App, width: usize) -> Vec<Line<'static>> {
    let subscriptions = if width < 70 { "Subs" } else { "Subscriptions" };
    let names = [
        (Tab::Servers, "Servers"),
        (Tab::Subscriptions, subscriptions),
        (Tab::Settings, "Settings"),
        (Tab::Update, "Updates"),
        (Tab::Help, "Help"),
    ];
    let used: usize = names.iter().map(|(_, name)| width_of(name) + 3).sum();
    let names = names.map(|(tab, name)| (name, tab == app.tab));
    let room = width.saturating_sub(used + 4);
    let (text, stands_out) = tabs_note(app);
    let right = match stands_out {
        true => Span::from(fit(&text, room)).cyan(),
        false => Span::from(text).dim(),
    };
    let right = Line::from(vec![right, Span::from("  ")]);
    let mut lines = tab_lines(vec![Span::from("  ")], &names, right, width);
    let on_list = matches!(app.tab, Tab::Servers | Tab::Subscriptions);
    let mut above_list = Vec::new();
    if on_list && !app.groups.is_empty() {
        above_list.push(groups::line(app, width));
    }
    if on_list && app.config.general.fallback && !app.servers.is_empty() {
        above_list.push(fallback::line(app, width));
    }
    if !above_list.is_empty() {
        above_list.push(Line::default());
    }
    lines.extend(above_list);
    lines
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
    let text = match app.tab {
        Tab::Settings | Tab::Help => "/ search".to_string(),
        Tab::Update => String::new(),
        Tab::Subscriptions => {
            let servers = |s: &&ProfileItem| s.subscription_id.is_some();
            let servers = app.servers.iter().filter(servers).count();
            match app.subscriptions.len() {
                0 => String::new(),
                n => format!(
                    "{}, {}",
                    count_of(n, "subscription"),
                    count_of(servers, "server")
                ),
            }
        }
        Tab::Servers => {
            let shown = || app.visible.iter().map(|&i| &app.servers[i]);
            let work = shown().filter(|s| s.latency.is_some()).count();
            let has_failed = |s: &&ProfileItem| {
                s.latency.is_none()
                    && match app.test_notes.get(&s.id) {
                        Some(note) => note != "...",
                        None => s.test_failed,
                    }
            };
            let failed = shown().filter(has_failed).count();
            let untested = app.visible.len() - work - failed;
            let parts = [(work, "work"), (failed, "failed"), (untested, "not tested")];
            let parts = parts.iter().filter(|(count, _)| *count > 0);
            let parts: Vec<String> = parts.map(|(n, text)| format!("{} {}", n, text)).collect();
            parts.join(", ")
        }
    };
    (text, false)
}

/// Two lines above the keys: about the selection, and what happened. In small windows the
/// second one takes the place of the first.
fn footer(app: &App, table: Option<&Table>, width: usize) -> Vec<Line<'static>> {
    let line = |text: &str| Line::from(printable(text));
    let phase = app.phase();
    let hidden_from_start = app.start.is_running && app.mode == Mode::Start;
    let message = match (&app.question, &app.status) {
        (Some((_, text)), _) => Some(line(text).yellow().bold()),
        (None, Some(Status::Error(text))) => Some(line(text).red()),
        (None, Some(Status::Info(_))) if hidden_from_start => None,
        (None, Some(Status::Info(text))) => Some(line(text).yellow()),
        (None, None) if app.mode != Mode::Normal => None,
        (None, None) if app.waiting_text().is_some() => {
            app.waiting_text().map(|text| line(&text).yellow())
        }
        (None, None) => match (phase, &app.problem) {
            (Phase::Restarting | Phase::Disconnected, _) if app.blocked.is_some() => {
                let text = format!("{}. d turns it off.", app.blocked.unwrap_or_default());
                Some(line(&text).yellow())
            }
            (Phase::Disconnected, Some(problem)) => {
                let text = format!("{} ({})", problem.message, ago(problem.at));
                Some(line(&text).yellow())
            }
            (Phase::Offline, _) => {
                Some(line("This computer has no network. The connection waits for it.").yellow())
            }
            (_, Some(problem)) if problem.code == "tun_stopped" => {
                let text = match app.blocked {
                    Some(_) => "TUN stopped, and the internet is blocked. Enter on the server in use starts it again.",
                    None => "TUN stopped. Enter on the server in use starts it again.",
                };
                Some(line(text).yellow())
            }
            (Phase::NoTraffic, _) if app.next_text().is_some() => {
                app.next_text().map(|text| line(&text).yellow())
            }
            (Phase::NoTraffic, _) if !app.config.general.auto_switch => {
                let text = "F chooses a 2nd and a 3rd server that take over when this happens.";
                Some(line(text).dim())
            }
            _ if app.is_outdated() => {
                Some(line("Changed settings are used after a reconnect.").yellow())
            }
            _ if app.stood_in_for().is_some() => app.stand_in_text().map(|text| line(&text).dim()),
            _ if app.is_open_to_network() => {
                Some(line("Other devices in your network can use this connection.").dim())
            }
            _ => None,
        },
    };
    let mut about = match app.mode {
        Mode::Start => Vec::new(),
        Mode::Log => vec![Line::from(log::detail(app)).dim()],
        Mode::Actions => vec![actions_detail(app)],
        _ => detail(app, table, width - 4),
    };
    if app.mode == Mode::Start {
        return vec![message.unwrap_or_default(), Line::default()];
    }
    if !app.is_compact {
        about.push(message.unwrap_or_default());
        return about;
    }
    if let Some(message) = message {
        about = vec![message];
    }
    about.insert(0, Line::default());
    about
}

fn actions_detail(app: &App) -> Line<'static> {
    let mut matching = actions::matching(app).into_iter();
    let action = matching.nth(app.action_cursor.selected);
    match action.map(|a| a.shell).unwrap_or_default() {
        shell if shell.is_empty() => Line::default(),
        shell => Line::from(vec![
            Span::from("Same from a shell   ").dim(),
            Span::from(shell),
        ]),
    }
}

fn detail(app: &App, table: Option<&Table>, width: usize) -> Vec<Line<'static>> {
    let two = |name: &str, text: String| {
        if text.is_empty() {
            return Line::default();
        }
        let name = fit(&printable(name), width / 2);
        let room = width.saturating_sub(width_of(&name) + 3);
        Line::from(vec![
            Span::from(format!("{}   ", name)).bold(),
            Span::from(fit(&printable(&text), room)).dim(),
        ])
    };
    if let Some((server, table)) = app.selected_server().zip(table) {
        let mut facts = server_facts(app, server);
        facts.extend(table.hidden_facts(app, server));
        return match table.hidden_count() {
            // Too much for one line
            5.. if app.is_compact => {
                let rest = facts.split_off(facts.len().div_ceil(2));
                let line = |facts: Vec<String>| {
                    Line::from(fit(&printable(&facts.join("   ")), width)).dim()
                };
                vec![line(facts), line(rest)]
            }
            _ => vec![two(&server.label(), facts.join("   "))],
        };
    }
    vec![match app.tab {
        Tab::Subscriptions => match app.selected_sub() {
            Some(sub) => {
                let mut facts: Vec<String> = Vec::new();
                facts.extend(sub.usage.as_ref().map(ToString::to_string));
                facts.extend(
                    sub.auto_update_interval
                        .map(|m| format!("updates every {} min", m)),
                );
                facts.extend(chain_facts(app, (sub.via.as_ref(), sub.exit.as_ref())));
                facts.extend(sub.note.clone());
                facts.push(sub.url.clone());
                two(&sub.remarks, facts.join("   "))
            }
            None => Line::default(),
        },
        Tab::Settings => Line::from(match app.setting_rows().get(app.settings_cursor.selected) {
            Some(Row::Setting(setting)) => setting.help.to_string(),
            Some(Row::Group(_)) => "Enter opens or closes this group.".to_string(),
            None => String::new(),
        })
        .dim(),
        Tab::Help => Line::from(app.help.detail()),
        Tab::Update => Line::from(format!(
            "Cores and geo files are in {}",
            paths::bin_dir().display()
        ))
        .dim(),
        Tab::Servers => Line::default(),
    }]
}

/// Protocol, transport and encryption.
pub fn server_kind(server: &ProfileItem) -> String {
    let mut kind = vec![server.config_type.to_string(), server.network.to_string()];
    let security = server.stream_security.to_string();
    kind.extend((security != "none").then_some(security));
    kind.join(", ")
}

/// What no column says.
fn server_facts(app: &App, server: &ProfileItem) -> Vec<String> {
    let mut facts = Vec::new();
    let note = app
        .test_notes
        .get(&server.id)
        .filter(|n| !matches!(n.as_str(), "..." | "failed"));
    facts.extend(note.map(|n| format!("test: {}", n)));
    let tested = server.tested_at.filter(|_| server.latency.is_some());
    let days = tested.map_or(0, |at| (chrono::Utc::now().timestamp() - at) / DAY);
    facts.extend((days > 0).then(|| format!("tested {}", ago(tested.unwrap_or_default()))));
    let raw = |core| server.raw_config(core).is_some();
    let custom = match server.core_override {
        Some(core) => raw(core),
        None => raw(CoreType::Xray) || raw(CoreType::Singbox),
    };
    facts.extend(custom.then(|| "custom config".to_string()));
    facts.extend(chain_facts(app, chain(server, None, &app.subscriptions)));
    facts
}

fn chain_facts(app: &App, (via, exit): (Option<&String>, Option<&String>)) -> Vec<String> {
    let name = |id: &String| {
        app.server(id)
            .map_or("a deleted server".into(), |s| s.label())
    };
    let via = via.map(|id| format!("through {}", name(id)));
    let exit = exit.map(|id| format!("exit {}", name(id)));
    via.into_iter().chain(exit).collect()
}

fn keys_for(app: &App, width: usize) -> Line<'static> {
    if app.question.is_some() {
        return keys(&[("y", "yes"), ("any other key", "cancel")], width);
    }
    let group = app.group().filter(|_| !app.is_compact);
    let fastest = match group {
        Some(group) => format!("fastest of {}", fit(&group.name, 14)),
        None => "fastest".to_string(),
    };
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
            ("a", "new route"),
            ("n", "name, settings"),
            ("c", "copy"),
            ("x", "delete"),
            ("Ctrl+V", "import"),
            ("J K", "move"),
            ("u", "update"),
            ("Esc", "close"),
        ],
        (Mode::Rules, _) => &[
            ("e", "edit"),
            ("a", "add"),
            ("Space", "on/off"),
            ("J K", "move"),
            ("Ctrl+V", "add from the clipboard"),
            ("x", "delete"),
            ("Esc", "back"),
        ],
        (Mode::Actions, _) => &[("↑ ↓", "choose"), ("Enter", "run it"), ("Esc", "close")],
        (Mode::Log, _) => &[
            ("Tab", "next view"),
            ("/", "search"),
            ("↑", "pause"),
            ("End", "live"),
            ("y", "copy the original line"),
            ("Esc", "back"),
        ],
        (Mode::Start, _) => &[
            ("Enter", "start"),
            ("Esc", "skip and open the list"),
            ("Ctrl+C", "close"),
        ],
        (Mode::Groups, _) => &[
            ("↑ ↓", "choose"),
            ("Space", "in or out"),
            ("a", "new group"),
            ("e", "edit"),
            ("x", "delete the group"),
            ("Esc", "done"),
        ],
        (Mode::Columns, _) => &[
            ("↑ ↓ ← →", "choose"),
            ("Space", "on or off"),
            ("r", "the usual ones"),
            ("Esc", "done"),
        ],
        (Mode::Fallback, _) => return fallback::panel_keys(app, width),
        (Mode::Qr(..), _) => &[("any key", "close")],
        (Mode::Normal, Tab::Servers) if app.phase() == Phase::NoTraffic => match app.is_compact {
            true => &[
                ("f", "find a server"),
                ("d", "normal internet"),
                ("?", "more"),
                ("q", "close"),
            ],
            false => &[
                ("f", "find a working server"),
                ("d", "normal internet, not protected"),
                ("l", "log"),
                ("?", "more"),
                ("q", "close"),
            ],
        },
        (Mode::Normal, Tab::Servers) if app.phase() == Phase::Disconnected => &[
            ("Enter", "connect"),
            ("f", &fastest),
            ("/", "search"),
            ("g", "next group"),
            ("a", "add"),
            ("F", "2nd server"),
            ("?", "more"),
            ("q", "close"),
        ],
        (Mode::Normal, Tab::Servers) => &[
            ("Enter", "connect"),
            ("f", &fastest),
            ("d", "disconnect"),
            ("/", "search"),
            ("g", "next group"),
            ("F", "2nd server"),
            ("v", "columns"),
            ("?", "more"),
            ("q", "close"),
        ],
        (Mode::Normal, Tab::Subscriptions) => &[
            ("Enter", "open or close"),
            ("u", "update"),
            ("U", "update all"),
            ("a", "add"),
            ("g", "next group"),
            ("?", "more"),
            ("q", "close"),
        ],
        (Mode::Normal, Tab::Settings) => &[
            ("Enter", "change"),
            ("/", "search"),
            ("r", "default value"),
            ("?", "more"),
            ("q", "close"),
        ],
        (Mode::Normal, Tab::Help) => &[
            ("Enter", "open"),
            ("/", "search"),
            ("y", "copy command"),
            ("?", "more"),
            ("q", "close"),
        ],
        (Mode::Normal, Tab::Update) => &[
            ("u", "look for updates"),
            ("i", "install"),
            ("?", "more"),
            ("q", "close"),
        ],
    };
    let mut items = items.to_vec();
    if app.groups.is_empty() {
        items.retain(|(key, _)| *key != "g");
    }
    // Once they are on, the line above the list names this key
    if app.config.general.fallback {
        items.retain(|(key, _)| *key != "F");
    }
    keys(&items, width)
}

/// A test result. The words say the same as the colour.
pub fn delay(app: &App, server: &ProfileItem) -> Span<'static> {
    if app.test_notes.get(&server.id).is_some_and(|n| n == "...") {
        return Span::from("testing").yellow();
    }
    if server.test_failed || app.test_notes.contains_key(&server.id) {
        return Span::from("failed").red();
    }
    let Some(ms) = server.latency else {
        return match app.port_pings.get(&server.id) {
            Some(ms) => Span::from(format!("port {} ms", ms)).dim(),
            None => Span::from("not tested").dim(),
        };
    };
    let now = chrono::Utc::now().timestamp();
    let is_old = server.tested_at.is_some_and(|at| now - at > DAY);
    match ms {
        SLOW_MS.. => Span::from(format!("slow {} ms", ms)).yellow(),
        _ if is_old => Span::from(format!("{} ms", ms)).dim(),
        _ => Span::from(format!("{} ms", ms)),
    }
}

/// Stands at the server in use.
pub fn connected_mark(app: &App) -> Span<'static> {
    match app.phase() {
        Phase::NoTraffic | Phase::Offline => Span::from("✗").red(),
        _ => Span::from("●").green(),
    }
}

/// Fills the start of a row that `row` would make, but with marks between.
fn server_line(
    app: &App,
    table: &Table,
    server: &ProfileItem,
    indent: &str,
    is_selected: bool,
    width: usize,
) -> Line<'static> {
    let is_connected = app.is_connected_to(server);
    let mark = match is_connected {
        true => connected_mark(app),
        false if app.marked.contains(&server.id) => Span::from("+").cyan(),
        false => Span::from(" "),
    };
    let name = Span::from(format!("{}{}", indent, server.label()));
    let has_result = server.latency.is_some() || app.port_pings.contains_key(&server.id);
    let name = match has_result {
        _ if is_connected || is_selected => name.bold(),
        true => name,
        false => name.dim(),
    };
    let mut start = vec![mark, Span::from(" ")];
    if app.config.general.fallback {
        let place = app.place_of(&server.id);
        let place = place.map_or("  ".to_string(), |place| format!("{} ", place));
        start.push(Span::from(place).cyan());
    }
    row(
        is_selected,
        table.server(app, server, start, name).spans,
        width,
    )
}

fn draw_empty(f: &mut Frame, area: Rect, title: &str, items: &[(&str, &str)]) {
    let mut lines = vec![Line::from(format!("  {}", title)), Line::default()];
    lines.extend(items.iter().map(|(key, text)| {
        Line::from(vec![
            Span::from(format!("  {:<9}", key)).bold(),
            Span::from(text.to_string()).dim(),
        ])
    }));
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

fn draw_empty_list(f: &mut Frame, app: &App, area: Rect) {
    if let Some(group) = app.group().filter(|_| app.tab == Tab::Subscriptions) {
        let title = format!("Nothing in {} comes from a subscription.", group.name);
        return draw_empty(f, area, &title, &[("g", "next group")]);
    }
    if app.tab == Tab::Subscriptions {
        let items = [
            ("Ctrl+V", "paste the address from your provider"),
            ("a", "add one by hand"),
        ];
        return draw_empty(f, area, "No subscriptions yet.", &items);
    }
    if !app.search.is_empty() {
        return draw_empty(
            f,
            area,
            "No server matches.",
            &[("Esc", "clear the search")],
        );
    }
    if let Some(group) = app.group() {
        let title = format!("No servers in {}.", group.name);
        let how = match group.is_sub {
            true => ("Tab", "then u updates the subscription"),
            false => ("n", "on a server of All puts it in here"),
        };
        return draw_empty(f, area, &title, &[("g", "next group"), how]);
    }
    let items = [
        ("Ctrl+V", "paste links or an address from your provider"),
        ("a", "add a server by hand"),
    ];
    draw_empty(f, area, "No servers yet.", &items);
}

fn draw_servers(f: &mut Frame, app: &mut App, table: &Table, area: Rect) {
    let [title, list] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);
    let width = area.width as usize;
    f.render_widget(table.title(app.sort), title);
    let range = app
        .server_cursor
        .window(list.height as usize, app.visible.len());
    let lines: Vec<Line> = range
        .map(|position| {
            let server = &app.servers[app.visible[position]];
            let is_selected = !app.is_panel_open() && position == app.server_cursor.selected;
            server_line(app, table, server, "", is_selected, width)
        })
        .collect();
    f.render_widget(Paragraph::new(lines), list);
}

fn draw_subscriptions(f: &mut Frame, app: &mut App, table: &Table, area: Rect) {
    let [title, list] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);
    let width = area.width as usize;
    f.render_widget(table.title(SortMode::Default), title);
    let range = app
        .sub_cursor
        .window(list.height as usize, app.sub_tree.len());
    let lines: Vec<Line> = range
        .map(|position| {
            let tree_row = app.sub_tree[position];
            let is_selected = !app.is_panel_open() && position == app.sub_cursor.selected;
            if let Some(index) = tree_row.server {
                let server = &app.servers[index];
                return server_line(app, table, server, "  ", is_selected, width);
            }
            let sub = &app.subscriptions[tree_row.sub];
            let arrow = if app.is_expanded(&sub.id) {
                "▾ "
            } else {
                "▸ "
            };
            let right = match (sub.enabled, sub.last_updated) {
                (false, _) => "off".to_string(),
                (true, Some(at)) => format!("updated {}", ago(at)),
                (true, None) => "never updated".to_string(),
            };
            let count = count_of(tree_row.count, "server");
            let room = width.saturating_sub(width_of(&right) + width_of(&count) + 11);
            let left = Line::from(vec![
                Span::from(arrow).cyan(),
                Span::from(pad(&printable(&sub.remarks), room.min(table.name))).bold(),
                Span::from(format!("  {}", count)).dim(),
            ]);
            let right = Line::from(Span::from(format!("{}  ", right)).dim());
            row(is_selected, sides(left, right, width - 3).spans, width)
        })
        .collect();
    f.render_widget(Paragraph::new(lines), list);
}

fn draw_settings(f: &mut Frame, app: &mut App, area: Rect) {
    let width = area.width as usize;
    let is_searching = !app.settings_search.is_empty();
    let label_width = (width / 2).clamp(20, 33);
    let mut lines = Vec::new();
    let mut selected_line = 0;
    if !is_searching {
        lines.push(Line::from("  Common").dim());
    }
    let mut in_group = false;
    for (i, setting_row) in app.setting_rows().iter().enumerate() {
        let is_selected = i == app.settings_cursor.selected;
        let spans = match setting_row {
            Row::Group(name) => {
                if !in_group {
                    lines.push(Line::default());
                    lines.push(Line::from("  Advanced").dim());
                }
                in_group = true;
                let is_open = app.open_groups.contains(name);
                vec![
                    Span::from(if is_open { "▾ " } else { "▸ " }).dim(),
                    title_if(is_selected, name.to_string()),
                ]
            }
            Row::Setting(setting) => {
                let indent = if in_group { "    " } else { "  " };
                let label = pad(&format!("{}{}", indent, setting.label), label_width);
                let value = printable(&app.setting_value(setting));
                let value = Span::from(fit(&value, width.saturating_sub(label_width + 7)));
                let mut spans = vec![
                    title_if(is_selected, label),
                    Span::from("  "),
                    match value.content.as_ref() {
                        "off" | "-" => value.dim(),
                        _ => value,
                    },
                ];
                if is_selected && width >= 110 {
                    spans.push(Span::from(format!("   {}", setting.path)));
                }
                spans
            }
        };
        if is_selected {
            selected_line = lines.len();
        }
        lines.push(row(is_selected, spans, width));
    }
    if app.setting_rows().is_empty() {
        lines.push(Line::from("     No setting matches.").dim());
    }
    let scroll = scroll_to(selected_line, lines.len(), area);
    f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), area);
}

fn scroll_to(selected: usize, count: usize, area: Rect) -> u16 {
    let height = area.height as usize;
    let last = count.saturating_sub(height);
    (selected + 2).saturating_sub(height).min(last) as u16
}

fn actions_title(app: &App) -> Line<'static> {
    let search = printable(&app.action_search);
    let hint = if search.is_empty() {
        "type to search"
    } else {
        ""
    };
    Line::from(vec![
        Span::from("  What do you want to do?   ").bold(),
        Span::from(format!("{}▏", search)).cyan(),
        Span::from(hint).dim(),
    ])
}

fn draw_actions(f: &mut Frame, app: &App, area: Rect) {
    let width = area.width as usize;
    let mut lines = Vec::new();
    let mut selected_line = 0;
    let mut section = String::new();
    for (i, action) in actions::matching(app).into_iter().enumerate() {
        if action.section != section {
            if !lines.is_empty() {
                lines.push(Line::default());
            }
            lines.push(Line::from(format!("  {}", printable(&action.section))).dim());
            section = action.section.clone();
        }
        let is_selected = i == app.action_cursor.selected;
        if is_selected {
            selected_line = lines.len();
        }
        let spans = vec![
            Span::from(format!("  {:<8}", action.key_name())).bold(),
            title_if(is_selected, action.text.to_string()),
        ];
        lines.push(row(is_selected, spans, width));
    }
    if lines.is_empty() {
        lines.push(Line::from("     Nothing matches.").dim());
    }
    // The last line is kept free for the note that there is more
    let [area, note] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
    let scroll = scroll_to(selected_line, lines.len(), area);
    if lines.len() > (scroll + area.height) as usize {
        let more = Line::from("↓ more  ").dim().right_aligned();
        f.render_widget(more, note);
    }
    f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), area);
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
    let block = frame(title);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let value_width = (inner.width as usize).saturating_sub(LABEL_WIDTH + 3);
    let mut lines = Vec::new();
    let mut active_line = 0;
    for (i, field) in form.fields.iter().enumerate() {
        if !field.section.is_empty() {
            lines.push(Line::from(format!(" {}", field.section)).dim());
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
            if field.path == "use_for" {
                "both"
            } else {
                "automatic"
            }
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
            Span::from(label).bold(),
            Span::from(value).style(selected_style()),
        ])
    } else {
        Line::from(vec![Span::from(label).dim(), Span::from(value)])
    }
}

fn draw_updates(f: &mut Frame, app: &App, area: Rect) {
    let width = area.width as usize;
    let mut lines = Vec::new();
    for (i, component) in COMPONENTS.into_iter().enumerate() {
        let state = &app.components[component as usize];
        let is_selected = i == app.component_cursor.selected;
        let name = Span::from(format!("  {}", component.name())).bold();
        lines.push(row(is_selected, vec![name], width));

        let installed = match &state.installed {
            Some(version) => Span::from(version.clone()),
            None => Span::from("not installed, i installs it").yellow(),
        };
        let field = |name: &str| Span::from(format!("     {:<12}", name)).dim();
        lines.push(Line::from(vec![field("Installed"), installed]));

        let up_to_date = match (&state.installed, &state.available) {
            (Some(installed), Some(available)) if component == Component::App => {
                !self_update::is_newer(available, installed)
            }
            (Some(installed), Some(available)) => {
                installed.contains(available.trim_start_matches('v'))
            }
            _ => false,
        };
        let is_replaced = state
            .installed
            .as_deref()
            .is_some_and(|v| v != RUNNING_VERSION);
        let status = match (&state.progress, &state.available) {
            (Some(progress), _) => Span::from(progress.clone()).yellow(),
            _ if component == Component::App && is_replaced => {
                Span::from("start v2rayr again to use it").yellow()
            }
            (None, Some(_)) if up_to_date => Span::from("up to date"),
            (None, Some(version)) => Span::from(format!("{} available", version)).yellow(),
            (None, None) => Span::from("u looks for new versions").dim(),
        };
        lines.push(Line::from(vec![field("Status"), status]));
        lines.push(Line::default());
    }
    let end = (app.component_cursor.selected as u16 + 1) * 4 - 1;
    let hidden = end.saturating_sub(area.height);
    f.render_widget(Paragraph::new(lines).scroll((hidden, 0)), area);
}

/// What a route does, because the top bar only says its name.
fn route_note(ruleset: &RoutingRuleset, servers: &[ProfileItem]) -> String {
    let note = match header::ruleset_name(ruleset).as_str() {
        _ if !RoutingRuleset::presets().contains(ruleset) => {
            let rules = count_of(ruleset.rules.len(), "rule");
            return format!(
                "{}, the rest {}",
                rules,
                routing::rest_text(ruleset, servers)
            );
        }
        "China" => "Chinese sites open without the server",
        "Iran" => "Iranian sites open without the server",
        "Russia" => "Russian sites open without the server",
        _ => "every site goes through the server",
    };
    note.to_string()
}

fn draw_rulesets(f: &mut Frame, app: &App) {
    let area = popup(f, 70, app.rulesets.len() as u16 + 3);
    let width = area.width.saturating_sub(2) as usize;
    let mut lines: Vec<Line> = app
        .rulesets
        .iter()
        .enumerate()
        .map(|(i, ruleset)| {
            let is_selected = i == app.ruleset_cursor.selected;
            let is_active = ruleset.id == app.config.routing.active_ruleset;
            let note = route_note(ruleset, &app.servers);
            let name = pad(&header::ruleset_name(ruleset), 22);
            let spans = vec![
                Span::from(if is_active { "● " } else { "  " }).green(),
                title_if(is_selected, name),
                Span::from(note).dim(),
            ];
            row(is_selected, spans, width)
        })
        .collect();
    let is_selected = app.ruleset_cursor.selected == app.rulesets.len();
    let spans = vec![
        Span::from("+ ").green(),
        title_if(is_selected, pad("New route", 22)),
        Span::from("with your own rules").dim(),
    ];
    lines.push(row(is_selected, spans, width));
    let scroll = (app.ruleset_cursor.selected + 3).saturating_sub(area.height as usize);
    let list = Paragraph::new(lines).block(frame(" Route "));
    f.render_widget(list.scroll((scroll as u16, 0)), area);
}

/// Border of everything that opens over the list.
pub fn frame(title: &str) -> Block<'static> {
    Block::bordered()
        .title(title.to_string())
        .border_style(Style::new().dark_gray())
        .title_style(Style::new().fg(Color::Reset).bold())
}

fn draw_qr(f: &mut Frame, title: &str, qr: &str) {
    let width = qr.lines().next().map_or(0, |l| l.chars().count()) as u16;
    let height = qr.lines().count() as u16;
    let screen = f.area();
    if width > screen.width || height > screen.height {
        let area = popup(f, 60, 4);
        let text = format!("The code needs {} columns and {} lines.", width, height);
        let block = frame(" Terminal too small ");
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
    use crate::models::profile::ConfigType;
    use crate::services::monitor::Health;
    use crate::tui::app::{Connection, Question};
    use crossterm::event::KeyCode;
    use ratatui::backend::TestBackend;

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

    fn app() -> App {
        let mut app = App::empty(Default::default());
        for (name, delay) in [("Frankfurt 1", 42), ("Amsterdam 2", 640), ("Paris 3", 0)] {
            let address = format!("{}.example.net", name.to_lowercase().replace(' ', "-"));
            let mut server = ProfileItem::new(ConfigType::VLESS, address, 443);
            server.remarks = name.to_string();
            server.latency = (delay > 0).then_some(delay);
            app.servers.push(server);
        }
        app.update_visible();
        app
    }

    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer();
        let line = |cells: &[ratatui::buffer::Cell]| {
            let text: String = cells.iter().map(|c| c.symbol()).collect();
            text.trim_end().to_string()
        };
        buffer.content.chunks(width as usize).map(line).collect()
    }

    #[test]
    fn the_full_window_has_everything_in_its_place() {
        let mut app = app();
        let lines = screen(&mut app, 96, 28);
        let bar = lines.iter().position(|l| l.contains("Not connected"));
        assert_eq!(bar, Some(2), "{lines:#?}");
        assert!(lines[1].contains("Custom port 10808"));
        assert!(lines[2].contains("──   route"));
        assert!(lines[3].contains("TUN off"));
        assert!(lines[7].starts_with("  Servers   Subscriptions"));
        assert!(lines[8].starts_with("  ▔▔▔▔▔▔▔") && lines[9].contains("Delay ↑"));
        assert!(lines[10].starts_with(" ›   Frankfurt 1") && lines[10].ends_with("42 ms"));
        assert!(lines[11].ends_with("slow 640 ms") && lines[12].ends_with("not tested"));
        assert!(lines[27].starts_with("  Enter connect") && lines[27].ends_with("q close"));
        let switches = "  S system proxy on or off  t TUN on or off";
        assert_eq!(lines[5], switches);
        app.open_groups_panel();
        assert_eq!(screen(&mut app, 96, 28)[5], "", "other keys work there");
    }

    fn with_group() -> App {
        let mut app = app();
        let mut group = ProfileItem::new(ConfigType::Group, "group".to_string(), 0);
        group.remarks = "Work".to_string();
        group.members = vec![app.servers[1].id.clone(), "gone".to_string()];
        app.servers.push(group);
        app.groups = groups::load(&app);
        app.update_visible();
        app
    }

    #[test]
    fn a_group_shows_only_its_servers() {
        let mut app = with_group();
        let lines = screen(&mut app, 96, 28);
        assert_eq!(lines[9], "  All 3  Work 1");
        assert!(lines[10].is_empty() && lines[11].contains("Name"));
        assert_eq!(app.visible.len(), 3, "the group is no row");
        app.next_group(1);
        let lines = screen(&mut app, 96, 28);
        assert!(lines[12].contains("Amsterdam 2") && lines[13].is_empty());
        assert!(lines[27].contains("f fastest of Work"));
        app.next_group(1);
        assert!(app.group_id.is_none());

        app.open_groups_panel();
        let lines = screen(&mut app, 96, 28);
        assert!(
            lines.contains(&"  Groups of Frankfurt 1".to_string()),
            "{lines:#?}"
        );
        assert!(lines.iter().any(|l| l.starts_with(" ›   [ ] Work")));
    }

    #[test]
    fn the_current_group_is_visible_in_a_long_row() {
        let mut app = with_group();
        let group = app.servers.pop().unwrap();
        for i in 0..20 {
            let mut group = group.clone();
            (group.id, group.remarks) = (i.to_string(), format!("Group number {i}"));
            app.servers.push(group);
        }
        app.groups = groups::load(&app);
        app.group_id = Some("12".to_string());
        for width in [20, 40, 96] {
            let line = groups::line(&app, width);
            assert!(line.width() <= width.max(24), "{line}");
            assert!(line.to_string().contains("Group number 12"), "{line}");
        }
    }

    /// Paris 3 is the 2nd and Amsterdam 2 the 3rd server.
    fn with_fallback() -> App {
        let mut app = app();
        let ids = [2, 1].map(|i| app.servers[i].id.clone());
        let general = &mut app.config.general;
        general.fallback = true;
        general.fallback_servers = ids.to_vec();
        general.active_server_id = Some(app.servers[0].id.clone());
        app
    }

    /// As if the connection used this server, and the server answered or not.
    fn connect(app: &mut App, server: usize, delay_ms: Option<u32>) {
        let session = |app: &App| {
            let (first, server) = (&app.servers[0], &app.servers[server]);
            let first = serde_json::json!({"id": first.id, "name": first.label()});
            let session = serde_json::json!({
                "server": server.label(), "server_id": server.id, "core": "xray", "binary": "",
                "config_path": "", "tun": false, "can_check": true, "started_at": 0,
                "has_fallback": true, "instead_of": Some(first).filter(|f| f["id"] != server.id),
            });
            serde_json::from_value(session).unwrap()
        };
        app.connection = Some(Connection {
            server_id: Some(app.servers[server].id.clone()),
            pid: 1,
            session: Some(session(app)),
        });
        app.health = Some(Health {
            delay_ms,
            checked_at: 0,
            offline: false,
        });
    }

    #[test]
    fn fallback_servers_are_only_shown_while_they_are_on() {
        let mut app = with_fallback();
        let lines = screen(&mut app, 96, 28);
        let order = "  1 Frankfurt 1 → 2 Paris 3 → 3 Amsterdam 2 ";
        assert!(lines[9].starts_with(order), "{}", lines[9]);
        assert!(lines[9].ends_with("F changes it"));
        assert!(lines[10].is_empty() && lines[11].contains("  Name"));
        assert!(
            lines[12].starts_with(" ›   1 Frankfurt 1  "),
            "{}",
            lines[12]
        );
        assert!(lines[13].starts_with("     3 Amsterdam 2  "));
        assert!(lines[14].starts_with("     2 Paris 3  "));

        assert!(!lines[27].contains("F 2nd server"), "{}", lines[27]);

        app.config.general.fallback = false;
        let off = screen(&mut app, 96, 28);
        assert_eq!(off, screen(&mut super::tests::app(), 96, 28));
        assert!(off[27].contains("F 2nd server"), "{}", off[27]);

        // Nothing can test such a connection
        app.config.general.fallback = true;
        connect(&mut app, 0, None);
        let session = app.connection.as_mut().unwrap().session.as_mut();
        session.unwrap().can_check = false;
        let line = screen(&mut app, 96, 28)[9].clone();
        assert!(line.contains("1 Frankfurt 1 → 2 Paris 3"), "{line}");
        assert!(line.ends_with("not used with this connection"), "{line}");
    }

    #[test]
    fn the_line_with_the_order_fits() {
        let mut app = with_fallback();
        for name in [
            "Frankfurt 1",
            "A server with a very long name indeed, really",
        ] {
            app.servers[0].remarks = name.to_string();
            for width in 20..120 {
                let line = fallback::line(&app, width);
                assert!(line.width() <= width, "{width}: {line}");
                assert!(line.to_string().starts_with("  1 "), "{line}");
            }
        }
        app.config.general.active_server_id = None;
        app.config.general.fallback_servers.clear();
        let line = fallback::line(&app, 96).to_string();
        assert!(line.starts_with("  1 the server you connect to → F on another"));
    }

    #[test]
    fn the_panel_offers_the_next_free_place() {
        let mut app = with_fallback();
        app.config.general.fallback_servers.truncate(1);
        app.server_cursor.selected = 1;
        app.open_fallback();
        let lines = screen(&mut app, 96, 28);
        let has = |lines: &[String], start: &str| lines.iter().any(|l| l.starts_with(start));
        assert!(
            has(&lines, " › 3rd server    Enter puts Amsterdam 2 here"),
            "{lines:#?}"
        );
        assert!(has(&lines, "   2nd server    Paris 3 "), "{lines:#?}");
        assert!(lines[27].starts_with("  Enter put Amsterdam 2 here"));

        let press = |app: &mut App, key| fallback::handle_key(app, KeyCode::Char(key).into());
        press(&mut app, 'k');
        let keys = screen(&mut app, 96, 28)[27].clone();
        assert!(
            keys.starts_with("  Enter Amsterdam 2 instead of Paris 3"),
            "{keys}"
        );
        assert!(keys.contains("x take out"));
        let long = "A server with a very long name indeed, really".to_string();
        let name = std::mem::replace(&mut app.servers[2].remarks, long);
        for width in 20..120 {
            let keys = fallback::panel_keys(&app, width);
            assert!(keys.width() <= width, "{width}: {keys}");
            assert!(keys.to_string().starts_with("  Enter "), "{keys}");
            assert!(keys.to_string().ends_with("  Esc done"), "{keys}");
        }
        app.servers[2].remarks = name;
        press(&mut app, '1');
        assert!(app.mode == Mode::Fallback, "it only selects the 1st place");
        assert!(screen(&mut app, 96, 28)[27].starts_with("  Enter connect  ↑ ↓ choose"));

        // Opened on one that has a place, there is nothing to put
        app.server_cursor.selected = 2;
        app.open_fallback();
        let lines = screen(&mut app, 96, 28);
        assert!(has(&lines, " › 2nd server    Paris 3 "), "{lines:#?}");
        assert!(!lines[27].contains("Enter"), "{}", lines[27]);
    }

    #[test]
    fn choosing_starts_with_a_question_and_a_server() {
        let mut app = with_fallback();
        app.config.general.fallback = false;
        app.open_fallback();
        assert!(matches!(app.question, Some((Question::UseFallback, _))));
        assert!(app.mode == Mode::Normal);
        let is_whole = |line: &String| line.starts_with("  Use a 2nd") && line.ends_with("key no");
        assert!(screen(&mut app, 80, 24).iter().any(is_whole));
        app.question = None;

        app.config.general.fallback = true;
        app.config.general.fallback_servers.clear();
        app.open_fallback();
        assert!(app.mode == Mode::Normal, "the 1st server is selected");
        let lines = screen(&mut app, 96, 28);
        assert!(lines[26].contains("Select your 2nd server"), "{lines:#?}");
    }

    #[test]
    fn the_server_in_use_is_marked_in_the_order() {
        let mut app = with_fallback();
        connect(&mut app, 2, Some(50));
        let lines = screen(&mut app, 96, 28);
        let order = "  1 Frankfurt 1 → ● 2 Paris 3 → 3 Amsterdam 2 ";
        assert!(lines[9].starts_with(order), "{}", lines[9]);
        let expected =
            "  Your 2nd server took over from Frankfurt 1. Enter on Frankfurt 1 goes back.";
        assert_eq!(lines[26], expected);

        app.servers[0].test_failed = true;
        let expected =
            "  Your 2nd server took over from Frankfurt 1. p on Frankfurt 1 tests it again.";
        assert_eq!(screen(&mut app, 96, 28)[26], expected);
        connect(&mut app, 2, None);
        let lines = screen(&mut app, 96, 28);
        let order = "  1 Frankfurt 1 failed → ✗ 2 Paris 3 → 3 Amsterdam 2 ";
        assert!(lines[9].starts_with(order), "{}", lines[9]);
        let expected = "  The server does not answer. Your 1st server is next.";
        assert_eq!(lines[26], expected);

        // Without them, the time when they are missed is the time to offer them
        app.config.general.fallback = false;
        assert!(screen(&mut app, 96, 28)[26].contains("F chooses a 2nd and a 3rd server"));
    }

    #[test]
    fn small_windows_keep_name_and_delay() {
        for (width, height) in [(80, 24), (60, 24), (40, 14)] {
            let lines = screen(&mut app(), width, height);
            let row = lines.iter().find(|l| l.contains('›'));
            let row = row.unwrap_or_else(|| panic!("{lines:#?}"));
            assert!(
                row.contains("Frankfurt 1") && row.ends_with("42 ms"),
                "{row}"
            );
            assert!(lines.last().unwrap().contains("q close"));
        }
    }

    #[test]
    fn updates_show_the_program_itself() {
        let mut app = with_group();
        app.tab = Tab::Update;
        let mut status = |installed: &str, available: Option<&str>| {
            let state = &mut app.components[Component::App as usize];
            state.installed = Some(installed.to_string());
            state.available = available.map(String::from);
            screen(&mut app, 96, 28).join("\n")
        };
        assert!(status(RUNNING_VERSION, Some("v999.0.0")).contains("v999.0.0 available"));
        assert!(status(RUNNING_VERSION, Some("v0.0.1")).contains("up to date"));
        assert!(status("999.0.0", None).contains("start v2rayr again"));

        // The last one is visible in a low window too
        app.component_cursor.selected = COMPONENTS.len() - 1;
        assert!(screen(&mut app, 60, 16)
            .join("\n")
            .contains("sing-box core"));
    }

    #[test]
    fn every_view_fits_into_any_window() {
        let modes = [
            Mode::Normal,
            Mode::Search,
            Mode::Rulesets,
            Mode::Actions,
            Mode::Groups,
            Mode::Columns,
            Mode::Fallback,
            Mode::Log,
        ];
        for tab in [
            Tab::Servers,
            Tab::Subscriptions,
            Tab::Settings,
            Tab::Update,
            Tab::Help,
        ] {
            for mode in &modes {
                for (width, height) in [(20, 10), (60, 22), (96, 28), (200, 60)] {
                    let mut app = with_group();
                    app.config.general.fallback = *mode != Mode::Search;
                    app.config.general.fallback_servers = vec![app.servers[1].id.clone()];
                    (app.tab, app.mode) = (tab, mode.clone());
                    screen(&mut app, width, height);
                }
            }
        }
    }
}
