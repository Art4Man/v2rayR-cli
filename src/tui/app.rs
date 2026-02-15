use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Paragraph, Row, Table, Tabs, Wrap},
};
use std::io;

use crate::core::{config_gen, process};
use crate::models::profile::ProfileItem;
use crate::services::storage;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tab {
    Servers,
    Subscriptions,
    Logs,
}

#[derive(Debug, Clone)]
enum StatusMessage {
    Info(String),
    Error(String),
}

struct App {
    active_tab: Tab,
    servers: Vec<ProfileItem>,
    selected: usize,
    should_quit: bool,
    connected_server_id: Option<String>,
    connected_pid: Option<u32>,
    status_message: Option<StatusMessage>,
    confirm_delete: bool,
}

impl App {
    fn new() -> Result<Self> {
        let servers = storage::load_servers().unwrap_or_default();
        let pid = process::get_running_pid();
        let config = storage::load_config().unwrap_or_default();
        let connected_id = if pid.is_some() {
            config.general.active_server_id
        } else {
            None
        };

        Ok(Self {
            active_tab: Tab::Servers,
            servers,
            selected: 0,
            should_quit: false,
            connected_server_id: connected_id,
            connected_pid: pid,
            status_message: None,
            confirm_delete: false,
        })
    }

    fn next_tab(&mut self) {
        self.active_tab = match self.active_tab {
            Tab::Servers => Tab::Subscriptions,
            Tab::Subscriptions => Tab::Logs,
            Tab::Logs => Tab::Servers,
        };
        self.confirm_delete = false;
    }

    fn prev_tab(&mut self) {
        self.active_tab = match self.active_tab {
            Tab::Servers => Tab::Logs,
            Tab::Subscriptions => Tab::Servers,
            Tab::Logs => Tab::Subscriptions,
        };
        self.confirm_delete = false;
    }

    fn select_next(&mut self) {
        if !self.servers.is_empty() {
            self.selected = (self.selected + 1) % self.servers.len();
            self.confirm_delete = false;
        }
    }

    fn select_prev(&mut self) {
        if !self.servers.is_empty() {
            self.selected = self.selected.checked_sub(1).unwrap_or(self.servers.len() - 1);
            self.confirm_delete = false;
        }
    }

    fn refresh(&mut self) {
        self.servers = storage::load_servers().unwrap_or_default();
        self.connected_pid = process::get_running_pid();
        if self.connected_pid.is_none() {
            self.connected_server_id = None;
        }
        if self.selected >= self.servers.len() && !self.servers.is_empty() {
            self.selected = self.servers.len() - 1;
        }
        self.set_info("Refreshed");
    }

    fn connect_selected(&mut self) {
        if self.servers.is_empty() {
            self.set_error("No servers available");
            return;
        }

        let profile = &self.servers[self.selected];
        let config = match storage::load_config() {
            Ok(c) => c,
            Err(e) => {
                self.set_error(&format!("Config error: {}", e));
                return;
            }
        };

        // Stop existing connection
        if self.connected_pid.is_some() {
            let _ = process::stop_background();
        }

        // Generate config
        let config_path = match config_gen::generate_and_write(profile, &config) {
            Ok(p) => p,
            Err(e) => {
                self.set_error(&format!("Config gen failed: {}", e));
                return;
            }
        };

        // Find xray binary
        let xray_bin = match process::find_xray_binary(config.core.xray_path.as_deref()) {
            Ok(p) => p,
            Err(e) => {
                self.set_error(&format!("{}", e));
                return;
            }
        };

        // Start
        match process::start_background(&config_path, &xray_bin) {
            Ok(pid) => {
                self.connected_server_id = Some(profile.id.clone());
                self.connected_pid = Some(pid);

                // Update active server in config
                let mut config = config;
                config.general.active_server_id = Some(profile.id.clone());
                let _ = storage::save_config(&config);

                self.set_info(&format!("Connected to '{}' (PID: {})", profile.label(), pid));
            }
            Err(e) => {
                self.set_error(&format!("Failed to start: {}", e));
            }
        }
    }

    fn disconnect(&mut self) {
        if self.connected_pid.is_none() {
            self.set_error("Not connected");
            return;
        }

        match process::stop_background() {
            Ok(()) => {
                self.connected_server_id = None;
                self.connected_pid = None;
                self.set_info("Disconnected");
            }
            Err(e) => {
                self.set_error(&format!("Disconnect failed: {}", e));
            }
        }
    }

    fn delete_selected(&mut self) {
        if self.servers.is_empty() {
            return;
        }

        if !self.confirm_delete {
            self.confirm_delete = true;
            self.set_info("Press 'x' again to confirm delete");
            return;
        }

        let server = &self.servers[self.selected];
        let label = server.label();
        let id = server.id.clone();

        // Don't delete if currently connected
        if self.connected_server_id.as_deref() == Some(&id) {
            self.set_error("Cannot delete connected server. Disconnect first.");
            self.confirm_delete = false;
            return;
        }

        match storage::remove_server(&id) {
            Ok(true) => {
                self.set_info(&format!("Deleted '{}'", label));
                self.refresh();
            }
            Ok(false) => self.set_error("Server not found"),
            Err(e) => self.set_error(&format!("Delete failed: {}", e)),
        }
        self.confirm_delete = false;
    }

    fn set_info(&mut self, msg: &str) {
        self.status_message = Some(StatusMessage::Info(msg.to_string()));
    }

    fn set_error(&mut self, msg: &str) {
        self.status_message = Some(StatusMessage::Error(msg.to_string()));
    }

    fn selected_server(&self) -> Option<&ProfileItem> {
        self.servers.get(self.selected)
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
                    KeyCode::Char('r') => app.refresh(),
                    KeyCode::Enter | KeyCode::Char('c') => {
                        if app.active_tab == Tab::Servers {
                            app.connect_selected();
                        }
                    }
                    KeyCode::Char('d') => {
                        if app.active_tab == Tab::Servers {
                            app.disconnect();
                        }
                    }
                    KeyCode::Char('x') => {
                        if app.active_tab == Tab::Servers {
                            app.delete_selected();
                        }
                    }
                    KeyCode::Char('g') | KeyCode::Home => {
                        app.selected = 0;
                        app.confirm_delete = false;
                    }
                    KeyCode::Char('G') | KeyCode::End => {
                        if !app.servers.is_empty() {
                            app.selected = app.servers.len() - 1;
                        }
                        app.confirm_delete = false;
                    }
                    KeyCode::Esc => {
                        app.confirm_delete = false;
                        app.status_message = None;
                    }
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
            Constraint::Length(3), // Tab bar
            Constraint::Min(0),   // Content
            Constraint::Length(3), // Connection status
            Constraint::Length(3), // Help bar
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

    // Connection status bar
    render_status_bar(f, app, chunks[2]);

    // Help bar
    let help = match app.active_tab {
        Tab::Servers => " q:quit  Tab:switch  j/k:move  Enter/c:connect  d:disconnect  x:delete  r:refresh  g/G:top/bottom",
        Tab::Subscriptions => " q:quit  Tab:switch  r:refresh",
        Tab::Logs => " q:quit  Tab:switch  r:refresh",
    };
    let help_bar = Paragraph::new(help)
        .style(Style::default().fg(Color::DarkGray))
        .block(Block::default().borders(Borders::ALL));
    f.render_widget(help_bar, chunks[3]);
}

fn render_status_bar(f: &mut Frame, app: &App, area: Rect) {
    let config = storage::load_config().unwrap_or_default();

    let (status_text, style) = if let Some(pid) = app.connected_pid {
        let server_name = app
            .connected_server_id
            .as_ref()
            .and_then(|id| app.servers.iter().find(|s| &s.id == id))
            .map(|s| s.label())
            .unwrap_or_else(|| "unknown".to_string());

        let text = format!(
            " Connected: {} | PID: {} | SOCKS: 127.0.0.1:{} | HTTP: 127.0.0.1:{}",
            server_name, pid, config.inbound.socks_port, config.inbound.http_port
        );
        (text, Style::default().fg(Color::Green))
    } else {
        (" Disconnected".to_string(), Style::default().fg(Color::Red))
    };

    // Override with status message if present
    let (final_text, final_style) = match &app.status_message {
        Some(StatusMessage::Info(msg)) => (format!(" {}", msg), Style::default().fg(Color::Yellow)),
        Some(StatusMessage::Error(msg)) => (format!(" Error: {}", msg), Style::default().fg(Color::Red)),
        None => (status_text, style),
    };

    let status_bar = Paragraph::new(final_text)
        .style(final_style)
        .block(Block::default().borders(Borders::ALL).title(" Status "));
    f.render_widget(status_bar, area);
}

fn render_servers(f: &mut Frame, app: &App, area: Rect) {
    if app.servers.is_empty() {
        let msg = Paragraph::new("\n  No servers found.\n\n  Add servers via CLI:\n    v2rayn server add vmess --address <addr> --port <port> --password <uuid>\n    v2rayn import \"vless://...\"\n    v2rayn sub add <url> --remarks \"My Sub\"")
            .block(Block::default().borders(Borders::ALL).title(" Servers (0) "))
            .wrap(Wrap { trim: false });
        f.render_widget(msg, area);
        return;
    }

    let header = Row::new(vec!["", "#", "Remarks", "Address", "Type", "Network", "TLS", "Latency"])
        .style(Style::default().bold())
        .bottom_margin(1);

    let rows: Vec<Row> = app
        .servers
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let is_selected = i == app.selected;
            let is_connected = app.connected_server_id.as_deref() == Some(&s.id);

            let indicator = if is_connected { ">" } else { " " };

            let style = if is_selected && is_connected {
                Style::default().fg(Color::Green).bold()
            } else if is_selected {
                Style::default().fg(Color::Cyan).bold()
            } else if is_connected {
                Style::default().fg(Color::Green)
            } else {
                Style::default()
            };

            Row::new(vec![
                indicator.to_string(),
                format!("{}", i + 1),
                s.label(),
                format!("{}:{}", s.address, s.port),
                s.config_type.to_string(),
                s.network.to_string(),
                s.stream_security.to_string(),
                s.latency
                    .map(|l| format!("{}ms", l))
                    .unwrap_or_else(|| "-".to_string()),
            ])
            .style(style)
        })
        .collect();

    let widths = [
        Constraint::Length(1),
        Constraint::Length(4),
        Constraint::Percentage(25),
        Constraint::Percentage(22),
        Constraint::Length(8),
        Constraint::Length(8),
        Constraint::Length(8),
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

    if subs.is_empty() {
        let msg = Paragraph::new("\n  No subscriptions.\n\n  Add via CLI:\n    v2rayn sub add <url> --remarks \"My Sub\"\n    v2rayn sub update --all")
            .block(Block::default().borders(Borders::ALL).title(" Subscriptions "))
            .wrap(Wrap { trim: false });
        f.render_widget(msg, area);
        return;
    }

    let header = Row::new(vec!["ID", "Remarks", "Servers", "Last Updated"])
        .style(Style::default().bold())
        .bottom_margin(1);

    let rows: Vec<Row> = subs
        .iter()
        .map(|s| {
            Row::new(vec![
                s.id[..8.min(s.id.len())].to_string(),
                s.remarks.clone(),
                s.profile_count.to_string(),
                s.last_updated
                    .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                    .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_else(|| "never".to_string()),
            ])
        })
        .collect();

    let widths = [
        Constraint::Length(10),
        Constraint::Percentage(40),
        Constraint::Length(10),
        Constraint::Length(18),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" Subscriptions ({}) ", subs.len())),
        );

    f.render_widget(table, area);
}

fn render_logs(f: &mut Frame, area: Rect) {
    let log_path = crate::utils::paths::xray_log_file();
    let text = if log_path.exists() {
        let content = std::fs::read_to_string(&log_path).unwrap_or_default();
        let lines: Vec<&str> = content.lines().rev().take(100).collect();
        lines.into_iter().rev().collect::<Vec<_>>().join("\n")
    } else {
        "No logs available. Connect to a server first.".to_string()
    };

    let paragraph = Paragraph::new(text)
        .block(Block::default().borders(Borders::ALL).title(" Xray Logs "))
        .wrap(Wrap { trim: false });
    f.render_widget(paragraph, area);
}
