//! The first start: one box to fill in, the rest runs by itself.

use crate::services::storage;
use crate::tui::app::{App, Mode, Status};
use crate::tui::ui::{fit_end, pad};
use crate::utils::text::progress_bar;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::prelude::*;
use ratatui::widgets::{Paragraph, Wrap};

#[derive(Default)]
pub struct Start {
    pub input: String,
    pub is_running: bool,
}

pub fn handle_key(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => app.mode = Mode::Normal,
        _ if app.start.is_running => {}
        KeyCode::Enter => app.begin_start(),
        KeyCode::Backspace => {
            app.start.input.pop();
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.start.input.clear()
        }
        KeyCode::Char('v') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.paste_clipboard()
        }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.start.input.push(c)
        }
        _ => {}
    }
}

impl App {
    fn begin_start(&mut self) {
        let text = self.start.input.trim().to_string();
        if text.is_empty() {
            self.notify("Paste a link first. Esc opens the empty list");
            return;
        }
        self.status = None;
        self.import(&text);
        if matches!(self.status, Some(Status::Error(_))) {
            return;
        }
        self.start.is_running = true;
        if !self.servers.is_empty() {
            self.continue_start();
        }
    }

    pub fn continue_start(&mut self) {
        if self.mode != Mode::Start || !self.start.is_running {
            return;
        }
        if self.servers.is_empty() {
            self.start.is_running = false;
            let result = storage::modify_subscriptions(|subs| {
                subs.clear();
                Ok(())
            });
            self.check(result);
            return;
        }
        self.connect_fastest();
    }

    pub fn close_start(&mut self) {
        if self.mode == Mode::Start {
            self.mode = Mode::Normal;
        }
    }
}

pub fn draw(f: &mut Frame, app: &App, area: Rect) {
    let width = (area.width as usize).saturating_sub(8).min(74);
    let input = app.start.input.replace(['\n', '\r'], " ");
    let text = format!("{}{}", input, if app.start.is_running { "" } else { "▏" });
    let mut lines = vec![
        Line::from(" Welcome to v2rayR").bold(),
        Line::default(),
        Line::from(" Paste the link or address from your provider or a friend and press Enter."),
        Line::default(),
        Line::from(format!("  ┌{}┐", "─".repeat(width))),
        Line::from(format!("  │{}│", pad(&fit_end(&text, width), width))),
        Line::from(format!("  └{}┘", "─".repeat(width))),
        Line::default(),
        Line::from(" The rest runs by itself:").dark_gray(),
        Line::default(),
    ];
    let count = app.servers.len();
    let testing = app.test_progress();
    let step = match (app.start.is_running, count, testing, &app.busy) {
        (false, ..) => 0,
        (true, 0, ..) => 1,
        (true, _, _, Some(_)) => 4,
        (true, _, Some((0, _)), None) => 2,
        (true, ..) => 3,
    };
    let steps = [
        match count {
            0 => "Get the servers".to_string(),
            n => format!("{} added", crate::tui::app::count_of(n, "server")),
        },
        match &app.status {
            Some(Status::Info(text)) if step == 2 && !text.is_empty() => text.clone(),
            _ => "Download the core that makes the connection".to_string(),
        },
        match testing {
            Some((done, total)) if step == 3 => format!(
                "Testing servers  {}  {} of {}",
                progress_bar(done as u64, total as u64),
                done,
                total
            ),
            Some(_) => "Test the servers".to_string(),
            None => "Test the servers".to_string(),
        },
        "Connect to the fastest one".to_string(),
        "Ask you: use it for browsers and most apps?".to_string(),
    ];
    for (number, text) in (1..).zip(steps) {
        let mark = match number {
            n if n < step => Span::from("   ✓ ").green(),
            n if n == step => Span::from("   … ").yellow(),
            _ => Span::from("   · ").dark_gray(),
        };
        lines.push(Line::from(vec![mark, Span::from(text)]));
    }
    lines.push(Line::default());
    for (title, text) in [
        (
            " If the address is blocked:",
            " paste a server link instead (vless://, vmess://...).",
        ),
        (
            " If the core cannot be downloaded:",
            " ask a friend for the \"offline\" archive.",
        ),
    ] {
        lines.push(Line::from(vec![
            Span::from(title).dark_gray(),
            Span::from(text),
        ]));
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}
