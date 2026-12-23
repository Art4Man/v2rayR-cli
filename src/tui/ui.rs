use crate::core::plan;
use crate::models::app_config::RoutingMode;
use crate::models::profile::{ConfigType, CoreType, ProfileItem, SortMode};
use crate::tui::app::{App, Mode, Status, Tab, COMPONENTS};
use crate::tui::form::{Field, Form};
use crate::tui::input::HELP;
use crate::tui::routing;
use crate::utils::paths;
use crate::utils::text::{format_bytes, local_time, truncate};
use ratatui::prelude::*;
use ratatui::widgets::{Block, Clear, Paragraph, Row, Table, Tabs, Wrap};

const CORE_LOG_HEIGHT: u16 = 10;
const LABEL_WIDTH: usize = 22;

pub fn draw(f: &mut Frame, app: &mut App) {
    // On small terminals the list matters more than the log
    let show_log = app.show_core_log && f.area().height >= 30;
    let [tabs, content, log, status, hints] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(5),
        Constraint::Length(if show_log { CORE_LOG_HEIGHT } else { 0 }),
        Constraint::Length(5),
        Constraint::Length(1),
    ])
    .areas(f.area());

    draw_tabs(f, app, tabs);
    match app.tab {
        Tab::Servers => draw_servers(f, app, content),
        Tab::Subscriptions => draw_subscriptions(f, app, content),
        Tab::Settings => draw_settings(f, app, content),
        Tab::Update => draw_updates(f, app, content),
        Tab::Logs => draw_app_log(f, app, content),
    }
    if show_log {
        draw_core_log(f, app, log);
    }
    draw_status(f, app, status);
    f.render_widget(Paragraph::new(hints_for(app)).dark_gray(), hints);

    match &app.mode {
        Mode::Form if app.tab != Tab::Settings => {
            if let Some(form) = &app.form {
                let height = form_height(form) + 2;
                let area = popup(f, 76, height);
                let title = format!(" {} ", form.title);
                draw_form(f, form, area, &title, form.active, true);
            }
        }
        Mode::Rulesets => draw_rulesets(f, app),
        Mode::Rules => routing::draw_rules(f, app),
        Mode::Help => draw_help(f, app.tab),
        Mode::Qr(title, qr) => draw_qr(f, title, qr),
        _ => {}
    }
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

fn hints_for(app: &App) -> &'static str {
    match (&app.mode, app.tab) {
        (Mode::Form, Tab::Settings) => {
            " ↑↓ move  ←→ change  F2 or Ctrl+S save  Ctrl+R defaults  Esc cancel"
        }
        (Mode::Form, _) => " ↑↓ move  ←→ change  F2 or Ctrl+S save  Esc cancel",
        (Mode::Search, _) => " Type to filter  ↑↓ move  Enter keep  Esc clear",
        (Mode::Rulesets, _) => {
            " Enter choose  e open rules  a new  c copy  n rename  x delete  Ctrl+V import  Esc close"
        }
        (Mode::Rules, _) => " a add  e edit  Space on/off  J K move  x delete  Esc back",
        (Mode::Help | Mode::Qr(..), _) => " Press any key to close",
        (_, Tab::Servers) => {
            " Enter connect  d disconnect  p delay  Space mark  / search  t TUN  S proxy  ? all keys"
        }
        (_, Tab::Subscriptions) => {
            " Enter expand  c connect  u update  U update all  a add  Space on/off  ? all keys"
        }
        (_, Tab::Settings) => " e edit  ? all keys  q quit",
        (_, Tab::Update) => " u check  i install  I install newest  ? all keys",
        (_, Tab::Logs) => " ↑↓ scroll  G newest  ? all keys",
    }
}

fn draw_tabs(f: &mut Frame, app: &App, area: Rect) {
    let mut titles = vec!["Servers", "Subscriptions", "Settings", "Update"];
    if app.config.logging.app_log_enabled {
        titles.push("App Log");
    }
    let tabs = Tabs::new(titles)
        .block(Block::bordered().title(" v2rayR "))
        .select(app.tab as usize)
        .highlight_style(Style::new().cyan().bold());
    f.render_widget(tabs, area);
}

/// Colour and marker of a list row.
fn row_look(selected: bool, connected: bool) -> (&'static str, Style) {
    let style = match (selected, connected) {
        (_, true) => Style::new().green(),
        (true, false) => Style::new().cyan(),
        (false, false) => Style::new(),
    };
    let marker = match (selected, connected) {
        (_, true) => "*",
        (true, false) => ">",
        (false, false) => " ",
    };
    (
        marker,
        if selected {
            style.bold().reversed()
        } else {
            style
        },
    )
}

fn is_connected(app: &App, server: &ProfileItem) -> bool {
    app.connection
        .as_ref()
        .is_some_and(|c| c.server_id.as_ref() == Some(&server.id))
}

fn latency_text(app: &App, server: &ProfileItem) -> String {
    match (app.test_notes.get(&server.id), server.latency) {
        (Some(note), _) => note.clone(),
        (None, Some(ms)) => format!("{}ms", ms),
        (None, None) if server.test_failed => "failed".to_string(),
        (None, None) => "-".to_string(),
    }
}

fn speed_text(server: &ProfileItem) -> String {
    server
        .speed
        .map_or("-".to_string(), |speed| format!("{:.1} MB/s", speed))
}

fn address_text(app: &App, server: &ProfileItem) -> String {
    if server.config_type == ConfigType::Group {
        let count = plan::group_members(server, &app.servers).len();
        return format!("{} servers", count);
    }
    format!("{}:{}", server.address, server.port)
}

fn core_text(server: &ProfileItem) -> String {
    let raw = |core| server.raw_config(core).is_some();
    let custom = match server.core_override {
        Some(core) => raw(core),
        None => raw(CoreType::Xray) || raw(CoreType::Singbox),
    };
    let core = server.core_override.map_or("", CoreType::label);
    format!("{}{}", core, if custom { " custom" } else { "" })
}

/// Lines available for table rows inside a border, below the header.
fn table_height(area: Rect) -> usize {
    area.height.saturating_sub(3) as usize
}

fn draw_empty(f: &mut Frame, area: Rect, title: &str, text: &str) {
    let block = Block::bordered().title(format!(" {} ", title));
    let text = Paragraph::new(text).block(block).wrap(Wrap { trim: false });
    f.render_widget(text, area);
}

fn draw_servers(f: &mut Frame, app: &mut App, area: Rect) {
    if app.servers.is_empty() {
        let text = "\n  No servers yet.\n\n  a        add one by hand\n  Ctrl+V   paste share links or a subscription URL";
        return draw_empty(f, area, "Servers", text);
    }

    let range = app
        .server_cursor
        .window(table_height(area), app.visible.len());
    let app = &*app;
    // Without room for both, the speed takes the place of the delay while sorted by it
    let wide = area.width >= 110;
    let (latency, speed) = (
        wide || app.sort != SortMode::Speed,
        wide || app.sort == SortMode::Speed,
    );
    let rows = range.map(|position| {
        let index = app.visible[position];
        let server = &app.servers[index];
        let selected = position == app.server_cursor.selected;
        let (marker, style) = row_look(selected, is_connected(app, server));
        let marked = app.marked.contains(&server.id);
        let mut cells = vec![
            format!("{}{}", marker, if marked { "+" } else { " " }),
            (index + 1).to_string(),
            server.label(),
            address_text(app, server),
            server.config_type.to_string(),
            server.network.to_string(),
            server.stream_security.to_string(),
            core_text(server),
        ];
        cells.extend(latency.then(|| latency_text(app, server)));
        cells.extend(speed.then(|| speed_text(server)));
        Row::new(cells).style(style)
    });

    let (shown, total) = (app.visible.len(), app.servers.len());
    let mut title = match shown < total {
        true => format!(" Servers {}/{} ", shown, total),
        false => format!(" Servers {} ", total),
    };
    if app.mode == Mode::Search || !app.search.is_empty() {
        let cursor = if app.mode == Mode::Search { "▏" } else { "" };
        title += &format!("| search: {}{} ", app.search, cursor);
    }
    if app.sort != SortMode::Default {
        title += &format!("| by {} ", format!("{:?}", app.sort).to_lowercase());
    }
    if !app.marked.is_empty() {
        title += &format!("| {} marked ", app.marked.len());
    }

    let mut widths = vec![
        Constraint::Length(2),
        Constraint::Length(5),
        Constraint::Fill(4),
        Constraint::Fill(3),
        Constraint::Length(9),
        Constraint::Length(11),
        Constraint::Length(7),
        Constraint::Length(8),
    ];
    let mut header = vec!["", "#", "Name", "Address", "Type", "Network", "TLS", "Core"];
    for (_, name) in [(latency, "Latency"), (speed, "Speed")]
        .into_iter()
        .filter(|column| column.0)
    {
        widths.push(Constraint::Length(12));
        header.push(name);
    }
    let table = Table::new(rows, widths)
        .header(Row::new(header).bold())
        .block(Block::bordered().title(title));
    f.render_widget(table, area);
}

fn draw_subscriptions(f: &mut Frame, app: &mut App, area: Rect) {
    if app.subscriptions.is_empty() {
        let text = "\n  No subscriptions yet.\n\n  a        add one\n  Ctrl+V   add the URL in the clipboard";
        return draw_empty(f, area, "Subscriptions", text);
    }

    let range = app
        .sub_cursor
        .window(table_height(area), app.sub_tree.len());
    let app = &*app;
    let connected_sub = app
        .connection
        .as_ref()
        .and_then(|c| app.server(c.server_id.as_ref()?))
        .and_then(|s| s.subscription_id.as_ref());
    let rows = range.map(|position| {
        let row = app.sub_tree[position];
        let selected = position == app.sub_cursor.selected;
        if let Some(index) = row.server {
            let server = &app.servers[index];
            let (marker, style) = row_look(selected, is_connected(app, server));
            return Row::new([
                marker.to_string(),
                String::new(),
                format!("  └ {}", server.label()),
                address_text(app, server),
                server.config_type.to_string(),
                latency_text(app, server),
            ])
            .style(style);
        }
        let sub = &app.subscriptions[row.sub];
        let (marker, style) = row_look(selected, connected_sub == Some(&sub.id));
        let arrow = if app.is_expanded(&sub.id) { "v" } else { ">" };
        let updated = local_time(sub.last_updated, "%m-%d %H:%M");
        Row::new([
            marker.to_string(),
            if sub.enabled { "on" } else { "off" }.to_string(),
            format!("{} {} ({})", arrow, sub.remarks, sub.profile_count),
            sub.usage
                .as_ref()
                .map_or_else(|| sub.url.clone(), ToString::to_string),
            match sub.auto_update_interval {
                Some(minutes) => format!("{} min", minutes),
                None => String::new(),
            },
            updated,
        ])
        .style(style)
    });

    let widths = [
        Constraint::Length(1),
        Constraint::Length(3),
        Constraint::Fill(4),
        Constraint::Fill(3),
        Constraint::Length(9),
        Constraint::Length(12),
    ];
    let header = [
        "",
        "",
        "Name",
        "Address/Quota",
        "Type/Every",
        "Latency/Date",
    ];
    let title = format!(" Subscriptions {} ", app.subscriptions.len());
    let table = Table::new(rows, widths)
        .header(Row::new(header).bold())
        .block(Block::bordered().title(title));
    f.render_widget(table, area);
}

fn draw_settings(f: &mut Frame, app: &App, area: Rect) {
    match &app.form {
        Some(form) if app.mode == Mode::Form => {
            draw_form(f, form, area, " Settings (editing) ", form.active, true);
        }
        _ => {
            let form = Form::settings(&app.config, app.autostart);
            let selected = app.settings_cursor.selected;
            draw_form(f, &form, area, " Settings ", selected, false);
        }
    }
}

fn form_height(form: &Form) -> u16 {
    let sections = form.fields.iter().filter(|f| !f.section.is_empty()).count();
    (form.fields.len() + sections) as u16
}

fn draw_form(f: &mut Frame, form: &Form, area: Rect, title: &str, active: usize, editing: bool) {
    let block = Block::bordered()
        .title(title.to_string())
        .border_style(if editing {
            Style::new().cyan()
        } else {
            Style::new()
        });
    let inner = block.inner(area);
    f.render_widget(block, area);

    let value_width = (inner.width as usize).saturating_sub(LABEL_WIDTH + 3);
    let mut lines = Vec::new();
    let mut active_line = 0;
    for (i, field) in form.fields.iter().enumerate() {
        if !field.section.is_empty() {
            lines.push(Line::from(format!("── {} ──", field.section)).cyan().bold());
        }
        if i == active {
            active_line = lines.len();
        }
        lines.push(form_line(form, field, i == active, editing, value_width));
    }
    let scroll = (active_line + 2).saturating_sub(inner.height as usize);
    f.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), inner);
}

fn form_line<'a>(
    form: &Form,
    field: &'a Field,
    active: bool,
    editing: bool,
    width: usize,
) -> Line<'a> {
    let value = if active && editing && !field.choices.is_empty() {
        let shown = if field.value.is_empty() {
            "automatic"
        } else {
            &field.value
        };
        format!("< {} >", shown)
    } else if active && editing {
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
    let mut lines = vec![Line::default()];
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
            None => Span::from("not installed — press i").red(),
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
            (None, None) => Span::from("press u to check").dark_gray(),
        };
        lines.push(Line::from(vec![Span::from("     Status     "), status]));
        lines.push(Line::default());
    }
    lines.push(Line::from(format!("   Installed in {}", paths::bin_dir().display())).dark_gray());
    let block = Block::bordered().title(" Updates ");
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_core_log(f: &mut Frame, app: &App, area: Rect) {
    let height = area.height.saturating_sub(2) as usize;
    let log = &app.core_log.lines;
    let lines: Vec<Line> = log[log.len().saturating_sub(height)..]
        .iter()
        .map(|line| {
            let failed = ["ERROR", "rejected", "failed"];
            if failed.iter().any(|word| line.contains(word)) {
                Line::from(line.as_str()).red()
            } else {
                Line::from(line.as_str()).gray()
            }
        })
        .collect();
    let block = Block::bordered().title(" Core log ");
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_app_log(f: &mut Frame, app: &App, area: Rect) {
    let height = area.height.saturating_sub(2) as usize;
    let log = &app.app_log.lines;
    let end = log.len().saturating_sub(app.app_log_scroll);
    let lines: Vec<Line> = log[end.saturating_sub(height)..end]
        .iter()
        .map(|raw| {
            let Ok(entry) = serde_json::from_str::<serde_json::Value>(raw) else {
                return Line::from(raw.as_str());
            };
            let text = |key: &str| entry[key].as_str().unwrap_or_default().to_string();
            let time = text("ts").get(11..19).unwrap_or_default().to_string();
            let event = Span::from(format!("[{}] ", text("event")));
            let event = match entry["level"].as_str() {
                Some("error") => event.red(),
                Some("warn") => event.yellow(),
                _ => event.cyan(),
            };
            Line::from(vec![
                Span::from(format!("{} ", time)).dark_gray(),
                event,
                Span::from(text("msg")),
            ])
        })
        .collect();
    let block = Block::bordered().title(" App log ");
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_status(f: &mut Frame, app: &App, area: Rect) {
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)]).areas(area);

    let mut modes = Vec::new();
    match app.config.routing.routing_mode {
        RoutingMode::Global => modes.push("GLOBAL".to_string()),
        RoutingMode::Direct => modes.push("DIRECT".to_string()),
        RoutingMode::Rule => {
            let active = &app.config.routing.active_ruleset;
            let name = app.rulesets.iter().find(|r| r.id == *active);
            modes.push(name.map_or(active, |r| &r.remarks).clone());
        }
    }
    if app.config.general.tun_mode {
        modes.push("TUN".to_string());
    }
    if app.config.general.system_proxy_enabled {
        modes.push("system proxy".to_string());
    }
    if let Some(port) = app.config.inbound.lan_login_port() {
        modes.push(format!("LAN port {}", port));
    } else if app.config.inbound.is_open_to_lan() {
        modes.push("LAN without password".to_string());
    }
    let modes = modes.join(" | ");

    let delay = app.health.as_ref().map(|h| h.delay_ms);
    let state = match &app.connection {
        Some(_) if delay == Some(None) => {
            Line::from(" No traffic gets through: the server does not answer").red()
        }
        Some(connection) => Line::from(format!(
            " Connected{} ({}, PID {}) SOCKS {} HTTP {}",
            delay
                .flatten()
                .map_or(String::new(), |ms| format!(" {}ms", ms)),
            connection.core,
            connection.pid,
            app.config.inbound.socks_port,
            app.config.inbound.http_port
        ))
        .green(),
        None => Line::from(" Disconnected").red(),
    };
    let mut lines = vec![state, Line::from(format!(" {}", modes))];
    match &app.status {
        // Long errors may take the whole box
        Some(Status::Error(message)) => {
            lines = vec![Line::from(format!(" {}", message)).red()];
        }
        // First, because a long state would push it out of the box
        Some(Status::Info(message)) => {
            lines.insert(0, Line::from(format!(" {}", message)).yellow());
        }
        None => {}
    }
    let status = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .block(Block::bordered().title(" Status "));
    f.render_widget(status, left);

    let server = app
        .connection
        .as_ref()
        .and_then(|c| app.server(c.server_id.as_ref()?));
    let lines = match server {
        Some(server) => {
            let (up, down) = app.traffic.shown();
            vec![
                Line::from(format!(" {}", server.label())).cyan(),
                Line::from(format!(
                    " {} {}  {}",
                    server.config_type,
                    address_text(app, server),
                    latency_text(app, server)
                )),
                Line::from(format!(" ↑ {}  ↓ {}", format_bytes(up), format_bytes(down))).magenta(),
            ]
        }
        None => vec![Line::from(" Not connected").dark_gray()],
    };
    let panel = Paragraph::new(lines).block(Block::bordered().title(" Server "));
    f.render_widget(panel, right);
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
                if active { "*" } else { " " },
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
    let block = Block::bordered().title(" Routing ruleset ").cyan();
    let list = Paragraph::new(lines).block(block);
    f.render_widget(list.scroll((scroll as u16, 0)), area);
}

fn draw_help(f: &mut Frame, tab: Tab) {
    let section_lines = |(section, keys): &(&'static str, &[(&'static str, &'static str)])| {
        let title = Line::from(format!(" {}", section)).cyan().bold();
        let keys = keys
            .iter()
            .map(|(key, action)| Line::from(format!("  {:<29}{}", key, action)));
        std::iter::once(title).chain(keys).collect::<Vec<_>>()
    };
    let mut lines: Vec<Line> = HELP.iter().flat_map(section_lines).collect();
    if lines.len() + 2 > f.area().height as usize {
        // Not everything fits: show what works on this tab
        let current = match tab {
            Tab::Subscriptions => 2,
            Tab::Update => 3,
            _ => 1,
        };
        lines = [current, 0]
            .into_iter()
            .flat_map(|i| section_lines(&HELP[i]))
            .collect();
    }
    let area = popup(f, 78, lines.len() as u16 + 2);
    let block = Block::bordered().title(" Keys ");
    f.render_widget(Paragraph::new(lines).block(block), area);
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
    fn formats_sizes() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(1_610_612_736), "1.5 GB");
    }
}
