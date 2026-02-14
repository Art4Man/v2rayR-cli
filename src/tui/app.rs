use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Paragraph, Row, Table, Tabs},
};
use std::io;

use crate::models::profile::ProfileItem;
use crate::services::storage;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tab {
    Servers,
    Subscriptions,
    Logs,
}

struct App {
    active_tab: Tab,
    servers: Vec<ProfileItem>,
    selected: usize,
    should_quit: bool,
}

impl App {
    fn new() -> Result<Self> {
        let servers = storage::load_servers().unwrap_or_default();
        Ok(Self {
            active_tab: Tab::Servers,
            servers,
            selected: 0,
            should_quit: false,
        })
    }

    fn next_tab(&mut self) {
        self.active_tab = match self.active_tab {
            Tab::Servers => Tab::Subscriptions,
            Tab::Subscriptions => Tab::Logs,
            Tab::Logs => Tab::Servers,
        };
    }

    fn prev_tab(&mut self) {
        self.active_tab = match self.active_tab {
            Tab::Servers => Tab::Logs,
            Tab::Subscriptions => Tab::Servers,
            Tab::Logs => Tab::Subscriptions,
        };
    }

    fn select_next(&mut self) {
        if !self.servers.is_empty() {
            self.selected = (self.selected + 1) % self.servers.len();
        }
    }

    fn select_prev(&mut self) {
        if !self.servers.is_empty() {
            self.selected = self.selected.checked_sub(1).unwrap_or(self.servers.len() - 1);
        }
    }

    fn refresh_servers(&mut self) {
        self.servers = storage::load_servers().unwrap_or_default();
    }
}

pub fn run() -> Result<()> {
    // Setup panic hook to restore terminal
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        original_hook(panic_info);
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new()?;

    loop {
        terminal.draw(|f| ui(f, &app))?;

        if event::poll(std::time::Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                match key.code {
                    KeyCode::Char('q') => app.should_quit = true,
                    KeyCode::Tab => app.next_tab(),
                    KeyCode::BackTab => app.prev_tab(),
                    KeyCode::Down | KeyCode::Char('j') => app.select_next(),
                    KeyCode::Up | KeyCode::Char('k') => app.select_prev(),
                    KeyCode::Char('r') => app.refresh_servers(),
                    _ => {}
                }
            }
        }

        if app.should_quit {
            break;
        }
    }

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;

    Ok(())
}

fn ui(f: &mut Frame, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),  // Tab bar
            Constraint::Min(0),    // Content
            Constraint::Length(3), // Status bar
        ])
        .split(f.area());

    // Tab bar
    let tab_titles = vec!["Servers", "Subscriptions", "Logs"];
    let tab_index = match app.active_tab {
        Tab::Servers => 0,
        Tab::Subscriptions => 1,
        Tab::Logs => 2,
    };
    let tabs = Tabs::new(tab_titles)
        .block(Block::default().borders(Borders::ALL).title(" v2rayn "))
        .select(tab_index)
        .highlight_style(Style::default().fg(Color::Cyan).bold());
    f.render_widget(tabs, chunks[0]);

    // Content
    match app.active_tab {
        Tab::Servers => render_servers(f, app, chunks[1]),
        Tab::Subscriptions => render_subscriptions(f, chunks[1]),
        Tab::Logs => render_logs(f, chunks[1]),
    }

    // Status bar
    let status = Paragraph::new(" q:quit  Tab:switch  j/k:navigate  r:refresh")
        .block(Block::default().borders(Borders::ALL));
    f.render_widget(status, chunks[2]);
}

fn render_servers(f: &mut Frame, app: &App, area: Rect) {
    let header = Row::new(vec!["#", "Remarks", "Address", "Type", "Network", "Latency"])
        .style(Style::default().bold())
        .bottom_margin(1);

    let rows: Vec<Row> = app
        .servers
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let style = if i == app.selected {
                Style::default().fg(Color::Cyan).bold()
            } else {
                Style::default()
            };
            Row::new(vec![
                format!("{}", i + 1),
                s.label(),
                format!("{}:{}", s.address, s.port),
                s.config_type.to_string(),
                s.network.to_string(),
                s.latency
                    .map(|l| format!("{}ms", l))
                    .unwrap_or_else(|| "-".to_string()),
            ])
            .style(style)
        })
        .collect();

    let widths = [
        Constraint::Length(4),
        Constraint::Percentage(30),
        Constraint::Percentage(25),
        Constraint::Length(8),
        Constraint::Length(10),
        Constraint::Length(10),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" Servers ({}) ", app.servers.len())),
        );

    f.render_widget(table, area);
}

fn render_subscriptions(f: &mut Frame, area: Rect) {
    let subs = storage::load_subscriptions().unwrap_or_default();
    let text = if subs.is_empty() {
        "No subscriptions. Add with CLI: v2rayn sub add <url>".to_string()
    } else {
        subs.iter()
            .map(|s| format!("  {} - {} ({} servers)", &s.id[..8], s.remarks, s.profile_count))
            .collect::<Vec<_>>()
            .join("\n")
    };

    let paragraph = Paragraph::new(text)
        .block(Block::default().borders(Borders::ALL).title(" Subscriptions "));
    f.render_widget(paragraph, area);
}

fn render_logs(f: &mut Frame, area: Rect) {
    let log_path = crate::utils::paths::xray_log_file();
    let text = if log_path.exists() {
        let content = std::fs::read_to_string(&log_path).unwrap_or_default();
        let lines: Vec<&str> = content.lines().rev().take(50).collect();
        lines.into_iter().rev().cloned().collect::<Vec<_>>().join("\n")
    } else {
        "No logs available. Connect to a server first.".to_string()
    };

    let paragraph = Paragraph::new(text)
        .block(Block::default().borders(Borders::ALL).title(" Logs "));
    f.render_widget(paragraph, area);
}
