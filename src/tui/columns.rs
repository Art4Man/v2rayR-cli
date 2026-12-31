//! The columns of the server list. Those that do not fit are named in the footer.

use crate::models::app_config::GeneralConfig;
use crate::models::profile::{ProfileItem, SortMode};
use crate::tui::app::{App, Cursor, Mode, Tab};
use crate::tui::ui::{delay, pad, selected_style, server_kind, sides, title_if, width_of};
use crate::utils::text::{format_bytes, printable};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::prelude::*;
use ratatui::widgets::Paragraph;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Column {
    Address,
    Type,
    Subscription,
    Core,
    Delay,
    Speed,
    DownToday,
    UpToday,
    DownTotal,
    UpTotal,
}

use Column::*;

/// In the order of the list
pub const ALL: [Column; 10] = [
    Address,
    Type,
    Subscription,
    Core,
    Delay,
    Speed,
    DownToday,
    UpToday,
    DownTotal,
    UpTotal,
];
/// The first ones stay when there is no room for all
const BY_WEIGHT: [Column; 10] = [
    Delay,
    Speed,
    DownToday,
    UpToday,
    DownTotal,
    UpTotal,
    Address,
    Type,
    Subscription,
    Core,
];
/// Before the name: cursor, mark and spaces
const START: usize = 5;
/// Also before the name while fallback servers are on: the place of the server
const PLACE: usize = 2;
const NAME_MIN: usize = 16;
const NAME_USUAL: usize = 20;
const NAME_MAX: usize = 48;

impl Column {
    /// Name in the settings.
    pub fn key(self) -> &'static str {
        crate::models::app_config::COLUMNS[self as usize]
    }

    pub fn title(self) -> &'static str {
        match self {
            Address => "Address",
            Type => "Type",
            Subscription => "Subscription",
            Core => "Core",
            Delay => "Delay",
            Speed => "Speed",
            DownToday => "Down today",
            UpToday => "Up today",
            DownTotal => "Down total",
            UpTotal => "Up total",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Address => "where the server is",
            Type => "protocol, transport and encryption",
            Subscription => "where the server came from",
            Core => "the program that makes the connection",
            Delay => "time until a page starts to open, p tests it",
            Speed => "download speed of the last test, b tests it",
            DownToday => "received through the server today",
            UpToday => "sent through the server today",
            DownTotal => "received through the server so far",
            UpTotal => "sent through the server so far",
        }
    }

    pub fn is_number(self) -> bool {
        self as usize >= Delay as usize
    }

    /// Narrowest, usual and widest text. Numbers have one width.
    fn limits(self) -> (usize, usize, usize) {
        match self {
            Address => (28, 31, 48),
            Type => (16, 14, 28),
            Subscription => (12, 12, 24),
            Core => (8, 8, 8),
            Delay => (12, 12, 12),
            Speed | DownToday | UpToday | DownTotal | UpTotal => (11, 11, 11),
        }
    }

    fn is_sorted_by(self, sort: SortMode) -> bool {
        matches!(
            (self, sort),
            (Delay, SortMode::Latency) | (Speed, SortMode::Speed) | (Type, SortMode::Protocol)
        )
    }

    pub fn cell(self, app: &App, server: &ProfileItem) -> Span<'static> {
        let bytes = |count: u64| match count {
            0 => Span::from("–").dim(),
            _ => Span::from(format_bytes(count)),
        };
        let usage = app.usage.get(&server.id);
        let today = usage.map(|u| u.today()).unwrap_or_default();
        let total = usage.map(|u| u.total).unwrap_or_default();
        match self {
            Address => Span::from(format!("{}:{}", server.address, server.port)).dim(),
            Type => Span::from(server_kind(server)).dim(),
            Subscription => {
                let id = server.subscription_id.as_ref();
                let sub = app.subscriptions.iter().find(|s| Some(&s.id) == id);
                Span::from(sub.map_or("–".to_string(), |s| printable(&s.remarks))).dim()
            }
            Core => {
                let core = server.effective_core(app.config.core.default_core);
                Span::from(core.label()).dim()
            }
            Delay => delay(app, server),
            Speed => match server.speed {
                Some(speed) => Span::from(format!("{:.1} MB/s", speed)),
                None => Span::from("–").dim(),
            },
            DownToday => bytes(today.1),
            UpToday => bytes(today.0),
            DownTotal => bytes(total.1),
            UpTotal => bytes(total.0),
        }
    }

    /// The value with enough words to be understood without a title, if there is one.
    fn fact(self, app: &App, server: &ProfileItem) -> Option<String> {
        let text = self.cell(app, server).content.into_owned();
        if text == "–" {
            return None;
        }
        Some(match self {
            DownToday => format!("today ↓{}", text),
            UpToday => format!("today ↑{}", text),
            DownTotal => format!("total ↓{}", text),
            UpTotal => format!("total ↑{}", text),
            _ => printable(&text),
        })
    }
}

/// Which columns are shown and how wide they are.
pub struct Table {
    width: usize,
    /// Before the name
    start: usize,
    pub name: usize,
    shown: Vec<(Column, usize)>,
    hidden: Vec<Column>,
}

impl Table {
    pub fn new<'a>(
        app: &App,
        width: usize,
        servers: impl Iterator<Item = &'a ProfileItem>,
    ) -> Self {
        let wanted: Vec<Column> = ALL
            .into_iter()
            .filter(|c| {
                let chosen = &app.config.general.columns;
                chosen.iter().any(|name| name == c.key()) || c.is_sorted_by(app.sort)
            })
            .collect();
        let texts: Vec<Column> = wanted.iter().copied().filter(|c| !c.is_number()).collect();
        let mut longest = vec![0; texts.len()];
        let mut name = 0;
        for server in servers {
            name = name.max(width_of(&server.label()));
            for (column, longest) in texts.iter().zip(&mut longest) {
                *longest = (*longest).max(column.cell(app, server).width());
            }
        }
        let longest_of = |column: Column| {
            let position = texts.iter().position(|c| *c == column);
            position.map_or(0, |i| longest[i])
        };

        let name_min = name.min(NAME_MIN);
        let start = match app.config.general.fallback {
            true => START + PLACE,
            false => START,
        };
        let mut room = width.saturating_sub(start + name_min + 2 + 2);
        let mut shown: Vec<(Column, usize)> = Vec::new();
        let mut hidden = Vec::new();
        for column in BY_WEIGHT.into_iter().filter(|c| wanted.contains(c)) {
            let (min, _, _) = column.limits();
            let needed = match column.is_number() {
                true => min,
                false => longest_of(column).clamp(column.title().len(), min) + 2,
            };
            match room.checked_sub(needed) {
                Some(rest) => {
                    room = rest;
                    shown.push((column, needed));
                }
                None => hidden.push(column),
            }
        }
        shown.sort_by_key(|(column, _)| *column as usize);
        hidden.sort_by_key(|column| *column as usize);

        // What is left makes the texts complete, the name first
        let mut take = |wish: usize, now: usize| {
            let extra = wish.saturating_sub(now).min(room);
            room -= extra;
            now + extra
        };
        let name = take(name.clamp(NAME_USUAL, NAME_MAX), name_min);
        for (column, size) in shown.iter_mut().filter(|(c, _)| !c.is_number()) {
            let (_, usual, max) = column.limits();
            *size = take(longest_of(*column).clamp(usual, max) + 2, *size);
        }
        Self {
            width,
            start,
            name,
            shown,
            hidden,
        }
    }

    /// Facts about a server that its row has no room for.
    pub fn hidden_facts(&self, app: &App, server: &ProfileItem) -> Vec<String> {
        let facts = self.hidden.iter().filter_map(|c| c.fact(app, server));
        facts.collect()
    }

    pub fn hidden_count(&self) -> usize {
        self.hidden.len()
    }

    pub fn title(&self, sort: SortMode) -> Line<'static> {
        let name = match sort {
            SortMode::Name => "Name ↑",
            _ => "Name",
        };
        let cells = self.shown.iter().map(|(column, _)| {
            let arrow = match column.is_sorted_by(sort) {
                true if *column == Speed => " ↓",
                true => " ↑",
                false => "",
            };
            Span::from(format!("{}{}", column.title(), arrow))
        });
        let start = Span::from(" ".repeat(self.start));
        self.line(vec![start], Span::from(name), cells.collect())
            .dim()
    }

    pub fn server(
        &self,
        app: &App,
        server: &ProfileItem,
        start: Vec<Span<'static>>,
        name: Span<'static>,
    ) -> Line<'static> {
        let cells = self.shown.iter().map(|(c, _)| c.cell(app, server));
        self.line(start, name, cells.collect())
    }

    fn line(
        &self,
        start: Vec<Span<'static>>,
        name: Span<'static>,
        cells: Vec<Span<'static>>,
    ) -> Line<'static> {
        let mut spans = Vec::new();
        let name_text = pad(&printable(&name.content), self.name);
        spans.push(Span::styled(name_text + "  ", name.style));
        let mut texts = Vec::new();
        let mut numbers = Vec::new();
        for ((column, size), cell) in self.shown.iter().zip(cells) {
            if column.is_number() {
                let missing = size.saturating_sub(cell.width());
                numbers.push(Span::from(" ".repeat(missing)));
                numbers.push(cell);
            } else {
                let text = pad(&printable(&cell.content), size - 2);
                texts.push(Span::styled(text + "  ", cell.style));
            }
        }
        spans.extend(texts);
        let used = self.start + spans.iter().chain(&numbers).map(Span::width).sum::<usize>();
        spans.push(" ".repeat(self.width.saturating_sub(used + 2)).into());
        spans.extend(numbers);
        spans.push(Span::from("  "));
        Line::from([start, spans].concat())
    }
}

/// Rows of the panel, the other half of the columns stands beside them.
const ROWS: usize = ALL.len() / 2;
pub const PANEL_HEIGHT: u16 = ROWS as u16 + 2;
const PANEL_COLUMN: usize = 28;

impl App {
    pub fn has_column(&self, column: Column) -> bool {
        self.config
            .general
            .columns
            .iter()
            .any(|c| c == column.key())
    }

    /// The panel stands under the list, where the result can be seen.
    pub fn open_columns(&mut self) {
        self.columns_from = self.tab;
        if !matches!(self.tab, Tab::Servers | Tab::Subscriptions) {
            self.tab = Tab::Servers;
        }
        self.column_cursor = Cursor::default();
        self.status = None;
        self.mode = Mode::Columns;
    }

    fn set_column(&mut self, column: Column, is_on: bool) {
        self.modify_config(|config| {
            let chosen = &config.general.columns;
            let is_chosen = |c: &Column| match *c == column {
                true => is_on,
                false => chosen.iter().any(|name| name == c.key()),
            };
            let chosen = ALL.iter().filter(|c| is_chosen(c));
            config.general.columns = chosen.map(|c| c.key().to_string()).collect();
        });
    }

    pub fn turn_on(&mut self, column: Column) {
        if !self.has_column(column) {
            self.set_column(column, true);
        }
    }
}

pub fn handle_key(app: &mut App, key: KeyEvent) {
    let selected = app.column_cursor.selected;
    let other_half = (selected + ROWS) % ALL.len();
    match key.code {
        KeyCode::Esc | KeyCode::Enter | KeyCode::Char('v' | 'q') => {
            app.mode = Mode::Normal;
            app.tab = app.columns_from;
        }
        KeyCode::Down | KeyCode::Char('j') => app.column_cursor.step(1, ALL.len()),
        KeyCode::Up | KeyCode::Char('k') => app.column_cursor.step(-1, ALL.len()),
        KeyCode::Left | KeyCode::Right | KeyCode::Char('h' | 'l') => {
            app.column_cursor.selected = other_half
        }
        KeyCode::Char(' ') => app.set_column(ALL[selected], !app.has_column(ALL[selected])),
        KeyCode::Char('r') => {
            app.modify_config(|c| c.general.columns = GeneralConfig::default().columns);
        }
        _ => {}
    }
}

pub fn draw_panel(f: &mut Frame, app: &App, table: Option<&Table>, area: Rect) {
    let selected = ALL[app.column_cursor.selected];
    let is_hidden = |c: Column| table.is_some_and(|t| t.hidden.contains(&c));
    let help = match is_hidden(selected) {
        true => "no room for it, so it stands in the line below",
        false => selected.help(),
    };
    let title = vec![Span::from("  Columns   ").bold(), Span::from(help).dim()];
    let right = Line::from(Span::from("Name is always shown  ").dim());
    let mut lines = vec![
        Line::default(),
        sides(Line::from(title), right, area.width as usize),
    ];
    let cell = |index: usize| {
        let column = ALL[index];
        let is_selected = column == selected;
        let mark = match app.has_column(column) {
            true => Span::from("[x] "),
            false => Span::from("[ ] ").dim(),
        };
        let name = pad(column.title(), PANEL_COLUMN - 9);
        let mut spans = vec![
            Span::from(if is_selected { " › " } else { "   " })
                .cyan()
                .bold(),
            mark,
            title_if(is_selected, name),
        ];
        if is_selected {
            for span in &mut spans {
                span.style = selected_style()
                    .patch(span.style)
                    .remove_modifier(Modifier::DIM);
            }
        }
        spans.push(Span::from("  "));
        spans
    };
    lines.extend((0..ROWS).map(|i| Line::from([cell(i), cell(i + ROWS)].concat())));
    f.render_widget(Paragraph::new(lines), area);
}
