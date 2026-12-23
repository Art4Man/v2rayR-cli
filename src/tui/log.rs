//! The log, as a panel under the list and on the whole screen.

use crate::models::app_config::LoggingConfig;
use crate::services::conn_log::{self, Event, Visit, Way};
use crate::tui::app::{App, Cursor, Mode};
use crate::tui::ui::{bar, fit, pad, rule};
use crate::utils::paths;
use crate::utils::text::printable;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::prelude::*;
use ratatui::widgets::Paragraph;
use std::time::SystemTime;

const PAGE: isize = 15;

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum View {
    #[default]
    Everything,
    Problems,
    App,
}

type FileState = Option<(u64, SystemTime)>;

#[derive(Default)]
pub struct Log {
    pub visits: Vec<Visit>,
    events: Vec<Event>,
    seen: Option<[FileState; 3]>,
    pub view: View,
    pub search: String,
    pub is_typing: bool,
    /// Showing older lines, which must not move away under the reader
    pub is_paused: bool,
    cursor: Cursor,
}

struct Row<'a> {
    time: &'a str,
    text: &'a str,
    way: String,
    color: Color,
    is_problem: bool,
    original: &'a str,
}

impl<'a> Row<'a> {
    fn visit(visit: &'a Visit) -> Self {
        Self {
            time: &visit.time,
            text: &visit.site,
            way: visit.result(),
            color: match visit.way {
                _ if visit.is_problem() => Color::Red,
                Way::Server | Way::Other(_) => Color::Green,
                Way::Direct => Color::Cyan,
                Way::Blocked | Way::Unknown => Color::DarkGray,
            },
            is_problem: visit.is_problem(),
            original: &visit.original,
        }
    }

    fn event(event: &'a Event) -> Self {
        Self {
            time: &event.time,
            text: &event.text,
            way: String::new(),
            color: Color::Reset,
            is_problem: event.is_problem,
            original: &event.text,
        }
    }

    fn line(&self, width: usize, is_selected: bool) -> Line<'static> {
        let way = printable(&self.way);
        let mark = if self.is_problem { "✗ " } else { "" };
        let way_width = match way.is_empty() {
            true => 0,
            false => (width / 3).clamp(20, 26),
        };
        let left = self.time.len() + 3 + way_width;
        let text = format!("{}{}", mark, printable(self.text));
        let text = pad(&text, width.saturating_sub(left + 1));
        if is_selected {
            let line = format!(" {}  {}{}", self.time, text, fit(&way, way_width));
            return bar(&line, width);
        }
        let text = Span::from(text);
        Line::from(vec![
            Span::from(format!(" {}  ", self.time)).dark_gray(),
            if self.is_problem { text.red() } else { text },
            Span::from(fit(&way, way_width)).fg(self.color),
        ])
    }
}

fn state(path: std::path::PathBuf) -> FileState {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

impl Log {
    /// Reads the files if they changed. Returns whether they did.
    pub fn refresh(&mut self, config: &LoggingConfig) -> bool {
        let files = [
            paths::access_log_file(),
            paths::xray_log_file(),
            paths::app_log_file(),
        ];
        let now = Some(files.map(state));
        if self.is_paused || self.seen == now {
            return false;
        }
        self.seen = now;
        self.visits = conn_log::latest(config.network_log_max_lines as usize);
        self.events = conn_log::latest_events(config.app_log_max_lines as usize);
        true
    }

    fn rows(&self) -> Vec<Row<'_>> {
        let mut rows: Vec<Row> = match self.view {
            View::App => self.events.iter().map(Row::event).collect(),
            _ => self.visits.iter().map(Row::visit).collect(),
        };
        let query = self.search.to_lowercase();
        rows.retain(|row| {
            (self.view != View::Problems || row.is_problem)
                && (query.is_empty()
                    || row.text.to_lowercase().contains(&query)
                    || row.way.to_lowercase().contains(&query))
        });
        rows
    }

    fn go_live(&mut self) {
        self.is_paused = false;
        self.seen = None;
    }

    fn scroll(&mut self, delta: isize) {
        let count = self.rows().len();
        if !self.is_paused {
            if delta > 0 || count == 0 {
                return;
            }
            self.is_paused = true;
            self.cursor.selected = count - 1;
        }
        self.cursor.page(delta, count);
    }

    fn original(&self) -> Option<String> {
        let rows = self.rows();
        let row = match self.is_paused {
            true => rows.get(self.cursor.selected),
            false => rows.last(),
        };
        row.map(|r| printable(r.original))
    }
}

pub fn handle_key(app: &mut App, key: KeyEvent) {
    let log = &mut app.log;
    if log.is_typing {
        match key.code {
            KeyCode::Enter => log.is_typing = false,
            KeyCode::Esc => {
                log.is_typing = false;
                log.search.clear();
            }
            KeyCode::Backspace => {
                log.search.pop();
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                log.search.push(c)
            }
            _ => {}
        }
        return log.go_live();
    }
    match key.code {
        KeyCode::Esc if !log.search.is_empty() => {
            log.search.clear();
            log.go_live();
        }
        KeyCode::Esc | KeyCode::Char('q' | 'l' | 'L') => {
            log.go_live();
            app.mode = Mode::Normal;
        }
        KeyCode::Tab | KeyCode::BackTab => {
            log.view = match log.view {
                View::Everything => View::Problems,
                View::Problems => View::App,
                View::App => View::Everything,
            };
            log.go_live();
        }
        KeyCode::Char('/') => log.is_typing = true,
        KeyCode::Up | KeyCode::Char('k') => log.scroll(-1),
        KeyCode::Down | KeyCode::Char('j') => log.scroll(1),
        KeyCode::PageUp => log.scroll(-PAGE),
        KeyCode::PageDown => log.scroll(PAGE),
        KeyCode::Home | KeyCode::Char('g') => log.scroll(isize::MIN / 2),
        KeyCode::End | KeyCode::Char('G') => log.go_live(),
        KeyCode::Char('y') => match log.original() {
            Some(line) => app.copy(line, "this line"),
            None => app.notify("There is no line to copy"),
        },
        _ => {}
    }
}

pub fn draw_panel(f: &mut Frame, app: &App, area: Rect) {
    let width = area.width as usize;
    let problems = app.log.visits.iter().filter(|v| v.is_problem()).count();
    let state = match (app.config.logging.network_log_enabled, problems) {
        (false, _) => "turned off in the settings".to_string(),
        (true, 0) => "live".to_string(),
        (true, n) => format!("live, {}", crate::tui::app::count_of(n, "problem")),
    };
    let mut lines = vec![rule("Log", &state, width)];
    let height = area.height.saturating_sub(1) as usize;
    let visits = &app.log.visits;
    let newest = &visits[visits.len().saturating_sub(height)..];
    lines.extend(newest.iter().map(|v| Row::visit(v).line(width, false)));
    if newest.is_empty() {
        lines.push(Line::from("   Sites appear here as soon as a program opens them.").dark_gray());
    }
    f.render_widget(Paragraph::new(lines), area);
}

pub fn title(app: &App) -> Line<'static> {
    let log = &app.log;
    let mut spans = vec![
        Span::from(" Log   ").bold(),
        Span::from("Show: ").dark_gray(),
    ];
    for (view, name) in [
        (View::Everything, "Everything"),
        (View::Problems, "Problems"),
        (View::App, "v2rayr"),
    ] {
        spans.push(match view == log.view {
            true => Span::from(format!("[{}] ", name)).bold(),
            false => Span::from(format!(" {}  ", name)).dark_gray(),
        });
    }
    if log.is_typing || !log.search.is_empty() {
        let cursor = if log.is_typing { "▏" } else { "" };
        spans.push(Span::from(format!(" / {}{}", printable(&log.search), cursor)).cyan());
    } else if log.is_paused {
        spans.push(Span::from(" paused, End goes on").yellow());
    } else {
        spans.push(Span::from(" live, newest at the bottom").dark_gray());
    }
    Line::from(spans)
}

pub fn detail(app: &App) -> String {
    match app.log.original() {
        Some(line) if app.log.view != View::App => format!("Original line: {}", line),
        Some(line) => line,
        None => String::new(),
    }
}

pub fn draw_full(f: &mut Frame, app: &mut App, area: Rect) {
    let (height, width) = (area.height as usize, area.width as usize);
    let mut cursor = app.log.cursor;
    let rows = app.log.rows();
    if !app.log.is_paused {
        cursor.selected = rows.len().saturating_sub(1);
    }
    let range = cursor.window(height, rows.len());
    let mut lines: Vec<Line> = range
        .map(|i| rows[i].line(width, app.log.is_paused && i == cursor.selected))
        .collect();
    if lines.is_empty() {
        let logging = &app.config.logging;
        let text = match app.log.view {
            _ if !app.log.search.is_empty() => "Nothing matches the search.",
            View::App if !logging.app_log => "This log is turned off in the settings.",
            View::App => "Nothing happened yet.",
            _ if !logging.network_log_enabled => "This log is turned off in the settings.",
            View::Problems => "No problems.",
            View::Everything => "Sites appear here as soon as a program opens them.",
        };
        lines = vec![
            Line::default(),
            Line::from(format!("   {}", text)).dark_gray(),
        ];
    }
    app.log.cursor = cursor;
    f.render_widget(Paragraph::new(lines), area);
}
