//! The fallback servers in the server list: the line above it with their order, and the panel
//! that changes it. What the order means is in `services::fallback`.

use crate::core::session::Replaced;
use crate::models::profile::ProfileItem;
use crate::services::fallback::{self, MAX};
use crate::services::storage;
use crate::tui::app::{count_of, App, Cursor, Mode, Question, Tab};
use crate::tui::ui::{connected_mark, delay, fit, keys, pad, row, sides, title_if, width_of};
use crate::utils::text::{ordinal, printable, truncate};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::prelude::*;
use ratatui::widgets::Paragraph;

/// A row of the panel without the name
const ROW_WIDTH: usize = 31;
const SELECT_FIRST: &str = "Select your 2nd server in the list and press F";

/// The servers are fixed when the panel opens, like those of the groups.
#[derive(Default)]
pub struct Panel {
    /// What Enter puts at the selected place
    servers: Vec<ProfileItem>,
    cursor: Cursor,
}

impl App {
    /// The place of a server in the order, while fallback servers are on.
    pub fn place_of(&self, id: &str) -> Option<usize> {
        let general = &self.config.general;
        let is_first = general.active_server_id.as_deref() == Some(id);
        // Called for every row, and most servers have no place
        let is_chosen = is_first || general.fallback_servers.iter().any(|other| other == id);
        if !general.fallback || !is_chosen {
            return None;
        }
        let order = fallback::order(general, &self.servers).into_iter();
        let mut places = order.filter(|(_, server)| server.id == id);
        places.next().map(|(place, _)| place)
    }

    /// The 1st server, while the connection uses another one because that one did not answer.
    pub fn stood_in_for(&self) -> Option<&Replaced> {
        let session = self.connection.as_ref()?.session.as_ref()?;
        session.instead_of.as_ref()
    }

    pub fn open_fallback(&mut self) {
        if !self.config.general.fallback {
            return self.ask(
                Question::UseFallback,
                "Use a 2nd and 3rd server when the first one fails? y yes, any other key no",
            );
        }
        let mut servers = self.chosen_servers();
        // Several marked ones get their places as they stand on the screen
        servers.sort_by_key(|server| {
            let is_same = |i: &usize| self.servers[*i].id == server.id;
            self.visible.iter().position(is_same).unwrap_or(usize::MAX)
        });
        let own = servers.first().and_then(|server| self.place_of(&server.id));
        servers.retain(|server| self.place_of(&server.id) != Some(1));
        if servers.is_empty() && self.chosen_count() == 0 {
            self.mode = Mode::Normal;
            return self.info(SELECT_FIRST);
        }
        let place = own.unwrap_or(self.chosen_count() + 2);
        let mut cursor = Cursor::default();
        cursor.selected = (place - 1).min(self.place_count() - 1);
        self.fallback_panel = Panel { servers, cursor };
        self.status = None;
        self.mode = Mode::Fallback;
    }

    /// After a yes to the question of `open_fallback`.
    pub fn use_fallback(&mut self) {
        if self.modify_config(|config| config.general.fallback = true) {
            self.open_fallback();
        }
    }

    /// Also from the Settings tab, where no server can be selected.
    pub fn toggle_fallback(&mut self) {
        if !self.modify_config(|config| config.general.fallback = !config.general.fallback) {
            return;
        }
        if !self.config.general.fallback {
            return self.notify(match self.chosen_count() {
                0 => "Fallback servers are off",
                _ => "Fallback servers are off. Your choice is remembered",
            });
        }
        if self.chosen_count() == 0 {
            return self.ask(
                Question::ChooseFallback,
                "On. Choose your 2nd server in the list now? y yes, any other key later",
            );
        }
        match self.is_fallback_unknown() {
            true => self.ask_to_reconnect(),
            false => self.notify("Fallback servers are on"),
        }
    }

    pub fn choose_fallback(&mut self) {
        self.tab = Tab::Servers;
        self.select_active();
        self.info(SELECT_FIRST);
    }

    /// Goes behind the question whether these servers should be deleted.
    pub fn lost_places(&self, are_deleted: impl Fn(&ProfileItem) -> bool) -> Option<String> {
        fallback::places(&self.config.general, &self.servers, are_deleted)
    }

    /// Goes behind messages about the 2nd server while there is no 3rd one.
    pub fn third_hint(&self) -> &'static str {
        match self.chosen_count() {
            1 => ". F on another one chooses the 3rd",
            _ => "",
        }
    }

    /// What comes next while the server in use does not answer.
    pub fn next_text(&self) -> Option<String> {
        let session = self.connection.as_ref()?.session.as_ref()?;
        let next = fallback::next(&self.config.general, &self.servers, session);
        let (place, _) = next.first()?;
        Some(match &self.problem {
            Some(problem) => format!("{}.", problem.message),
            None => {
                let place = ordinal(*place);
                format!("The server does not answer. Your {place} server is next.")
            }
        })
    }

    /// What happened while another server is used than the 1st one.
    pub fn stand_in_text(&self) -> Option<String> {
        let first = truncate(&printable(&self.stood_in_for()?.name), 30);
        let place = self.connection.as_ref()?.server_id.as_ref();
        let current = match place.and_then(|id| self.place_of(id)) {
            Some(place) => format!("Your {} server", ordinal(place)),
            None => "This server".to_string(),
        };
        let next = match self.has_first_failed() {
            true => format!("p on {first} tests it again."),
            false => format!("Enter on {first} goes back."),
        };
        Some(format!("{current} took over from {first}. {next}"))
    }

    /// Going back to a server that still does not work costs a minute without a connection.
    fn has_first_failed(&self) -> bool {
        let is_first = |s: &&ProfileItem| self.stood_in_for().is_some_and(|f| f.id == s.id);
        let first = self.servers.iter().find(is_first);
        first.is_some_and(|server| delay(self, server).content == "failed")
    }

    /// Goes behind the result of testing the 1st server while another one stands in for it.
    pub fn way_back(&self, tested: &str) -> &'static str {
        match self.stood_in_for() {
            Some(first) if first.id == tested => ". Enter on it goes back",
            _ => "",
        }
    }

    fn chosen_count(&self) -> usize {
        fallback::chosen(&self.config.general, &self.servers).len()
    }

    /// The places in the panel: the 1st, those chosen and an empty one, but never less than 3.
    fn place_count(&self) -> usize {
        (self.chosen_count() + 2).clamp(3, MAX + 1)
    }

    /// The selected place and the server there.
    fn panel_place(&self) -> (usize, Option<&ProfileItem>) {
        let place = self.fallback_panel.cursor.selected + 1;
        let mut order = fallback::order(&self.config.general, &self.servers).into_iter();
        (place, order.find(|(p, _)| *p == place).map(|(_, s)| s))
    }

    /// Whether the running connection has to be made again to use the chosen servers.
    pub fn is_fallback_unknown(&self) -> bool {
        let session = self.connection.as_ref().and_then(|c| c.session.as_ref());
        let (general, subs) = (&self.config.general, &self.subscriptions);
        session.is_some_and(|s| fallback::needs_reconnect(s, general, &self.servers, subs))
    }

    fn change_place(&mut self, place: usize, servers: &[ProfileItem]) -> bool {
        let ids: Vec<String> = servers.iter().map(|s| s.id.clone()).collect();
        let result = self.modify_config_or_fail(|config| {
            for server in servers {
                fallback::check(server, config)?;
            }
            fallback::put(&mut config.general, &storage::load_servers()?, place, &ids)
        });
        self.check(result).is_some()
    }

    /// Enter: puts the servers at the selected place. The 1st place belongs to the server that
    /// the user connects to, so there it connects.
    fn choose_here(&mut self) {
        let (place, at_place) = self.panel_place();
        let at_place = at_place.cloned();
        if place == 1 {
            let Some(first) = at_place else {
                return self.notify("The 1st server is the one you connect to");
            };
            if self.is_connected_to(&first) {
                return self.notify("It is in use. Enter in the list makes another server the 1st");
            }
            self.mode = Mode::Normal;
            return self.connect_to(first);
        }
        let servers = std::mem::take(&mut self.fallback_panel.servers);
        if servers.is_empty() {
            return self.notify("Go back with Esc and select another server first");
        }
        if matches!(servers.as_slice(), [server] if self.place_of(&server.id) == Some(place)) {
            self.mode = Mode::Normal;
            return;
        }
        if !self.change_place(place, &servers) {
            self.fallback_panel.servers = servers;
            return;
        }
        self.mode = Mode::Normal;
        self.marked.clear();
        let place = self.place_of(&servers[0].id).unwrap_or(place);
        let name = truncate(&servers[0].label(), 30);
        let replaced = at_place.filter(|old| self.place_of(&old.id).is_none());
        let instead = replaced.map(|old| format!(" instead of {}", truncate(&old.label(), 30)));
        let mut message = match servers.len() {
            1 => format!(
                "{} is your {} server now{}",
                name,
                ordinal(place),
                instead.unwrap_or_default()
            ),
            count => format!(
                "{} take over, {} is the {} one",
                count_of(count, "server"),
                name,
                ordinal(place)
            ),
        };
        message += self.third_hint();
        // It may need another core, which cannot be downloaded once the connection is down
        self.test_new(servers);
        self.notify(message);
        if self.is_fallback_unknown() {
            self.ask_to_reconnect();
        }
    }

    fn move_place(&mut self, step: isize) {
        let (place, at_place) = self.panel_place();
        let new = place.saturating_add_signed(step);
        let Some(server) = at_place.cloned().filter(|_| place > 1) else {
            return;
        };
        if (2..self.chosen_count() + 2).contains(&new) && self.change_place(new, &[server]) {
            self.fallback_panel.cursor.selected = new - 1;
        }
    }

    fn clear_place(&mut self) {
        let (place, at_place) = self.panel_place();
        let Some(server) = at_place.cloned() else {
            return;
        };
        if place == 1 {
            return self.notify("The 1st server is the one you connect to, it stays");
        }
        let result = self.modify_config_or_fail(|config| {
            fallback::remove(&mut config.general, &storage::load_servers()?, &server.id);
            Ok(())
        });
        if self.check(result).is_some() {
            let name = truncate(&server.label(), 40);
            self.notify(format!("{} no longer takes over", name));
        }
    }
}

pub fn handle_key(app: &mut App, key: KeyEvent) {
    let count = app.place_count();
    match key.code {
        KeyCode::Esc | KeyCode::Char('F' | 'q') => app.mode = Mode::Normal,
        KeyCode::Down | KeyCode::Char('j') => app.fallback_panel.cursor.step(1, count),
        KeyCode::Up | KeyCode::Char('k') => app.fallback_panel.cursor.step(-1, count),
        KeyCode::Enter => app.choose_here(),
        KeyCode::Char('J') => app.move_place(1),
        KeyCode::Char('K') => app.move_place(-1),
        KeyCode::Char('x') | KeyCode::Delete => app.clear_place(),
        KeyCode::Char('o') => {
            app.mode = Mode::Normal;
            app.toggle_fallback();
        }
        KeyCode::Char(c @ '1'..='9') => {
            let index = c as usize - '1' as usize;
            if index < count {
                app.fallback_panel.cursor.selected = index;
                // Nobody expects this key to leave the connected server
                if index > 0 {
                    app.choose_here();
                }
            }
        }
        _ => {}
    }
}

/// What Enter puts at the selected place.
fn wanted(app: &App, width: usize) -> Option<String> {
    match app.fallback_panel.servers.as_slice() {
        [] => None,
        [server] => Some(fit(&printable(&server.label()), width)),
        servers => Some(count_of(servers.len(), "server")),
    }
}

/// What Enter does at the selected place, with names of at most this width.
fn enter_text(app: &App, name_width: usize) -> Option<String> {
    let (place, at_place) = app.panel_place();
    let servers = app.fallback_panel.servers.as_slice();
    match (at_place, servers) {
        (Some(first), _) if place == 1 => {
            (!app.is_connected_to(first)).then(|| "connect".to_string())
        }
        (None, _) if place == 1 => None,
        (Some(old), [new]) if old.id == new.id => None,
        (Some(old), [new]) if app.place_of(&new.id).is_none() => {
            let name = |server: &ProfileItem| fit(&printable(&server.label()), name_width);
            Some(format!("{} instead of {}", name(new), name(old)))
        }
        _ => wanted(app, name_width).map(|name| format!("put {} here", name)),
    }
}

pub fn panel_keys(app: &App, width: usize) -> Line<'static> {
    let (place, at_place) = app.panel_place();
    let enter = enter_text(app, 20).map(|text| {
        let shorter = [12, 8]
            .into_iter()
            .filter_map(|width| enter_text(app, width));
        let mut texts = shorter.chain(["put it here".to_string()]);
        // Long names must not push away the key that closes the panel
        let fits = |text: &String| width_of(text) + "  Enter   Esc done".len() <= width;
        match fits(&text) {
            true => text,
            false => texts.find(fits).unwrap_or_default(),
        }
    });
    // What does not fit is left out from the end
    let mut items = Vec::new();
    items.extend(enter.as_ref().map(|text| ("Enter", text.as_str())));
    items.push(("↑ ↓", "choose"));
    if place > 1 && at_place.is_some() {
        items.extend([("J K", "later, earlier"), ("x", "take out")]);
    }
    items.extend([("o", "turn off"), ("Esc", "done")]);
    keys(&items, width)
}

/// The order in one line. The mark is that of the list and stands at the server in use.
pub fn line(app: &App, width: usize) -> Line<'static> {
    let general = &app.config.general;
    let order = fallback::order(general, &app.servers);
    let mut servers: Vec<(usize, Option<&ProfileItem>)> = order
        .into_iter()
        .map(|(place, s)| (place, Some(s)))
        .collect();
    if servers.first().is_none_or(|(place, _)| *place != 1) {
        servers.insert(0, (1, None));
    }
    let has_others = servers.len() > 1;
    let build = |count: usize, name_width: usize| {
        let mut line = Line::from("  ");
        for (place, server) in &servers[..count] {
            if *place > 1 {
                line.push_span(Span::from(" → ").dim());
            }
            let Some(server) = server else {
                line.push_span(Span::from("1 the server you connect to").dim());
                continue;
            };
            let is_used = app.is_connected_to(server);
            if is_used {
                line.push_span(connected_mark(app));
                line.push_span(" ");
            }
            line.push_span(Span::from(format!("{} ", place)).cyan());
            line.push_span(title_if(
                is_used,
                fit(&printable(&server.label()), name_width),
            ));
            let state = delay(app, server);
            if !is_used && state.content == "failed" {
                line.push_span(" ");
                line.push_span(state);
            }
        }
        if count < servers.len() {
            line.push_span(Span::from(" → …").dim());
        } else if !has_others {
            line.push_span(Span::from(" → ").dim());
            line.push_span(Span::from("F on another server makes it the 2nd").dim());
        }
        line
    };
    let all = servers.len();
    let session = app.connection.as_ref().and_then(|c| c.session.as_ref());
    let hint = match has_others {
        true if session.is_some_and(|s| !s.can_check) => {
            Line::from(Span::from("not used with this connection  ").dim())
        }
        true => Line::from(Span::from("F changes it  ").dim()),
        false => Line::default(),
    };
    for name_width in [24, 16, 10] {
        let line = build(all, name_width);
        if line.width() + 2 + hint.width() <= width {
            return sides(line, hint, width);
        }
    }
    let shorter = (1..=all).rev().map(|count| build(count, 10));
    let mut fitting = shorter.filter(|line| line.width() <= width);
    fitting.next().unwrap_or_else(|| build(1, 10))
}

pub fn panel_height(app: &App) -> u16 {
    app.place_count() as u16 + 2
}

pub fn draw_panel(f: &mut Frame, app: &mut App, area: Rect) {
    let width = area.width as usize;
    let about = match app.config.general.auto_switch {
        true => "if one stops answering, the next takes over, at last any other  ",
        false => "if one stops answering, the next one takes over  ",
    };
    let title = Line::from(Span::from("  Fallback servers").bold());
    let title = sides(title, Line::from(Span::from(about).dim()), width);
    let mut lines = vec![Line::default(), title];

    let name_width = width.saturating_sub(ROW_WIDTH).clamp(8, 30);
    let order = fallback::order(&app.config.general, &app.servers);
    let mut cursor = app.fallback_panel.cursor;
    let height = (area.height as usize).saturating_sub(2);
    lines.extend(cursor.window(height, app.place_count()).map(|i| {
        let place = i + 1;
        let is_selected = i == cursor.selected;
        let label = pad(&format!("{} server", ordinal(place)), 12);
        let server = order.iter().find(|(p, _)| *p == place).map(|(_, s)| *s);
        let is_used = server.is_some_and(|s| app.is_connected_to(s));
        let mut spans = vec![title_if(is_selected, label)];
        spans.push(match is_used {
            true => connected_mark(app),
            false => Span::from(" "),
        });
        spans.push(Span::from(" "));
        match server {
            Some(server) => {
                let name = pad(&printable(&server.label()), name_width);
                spans.push(title_if(is_selected, format!("{}  ", name)));
                spans.push(delay(app, server));
            }
            None if place == 1 => spans.push(Span::from("the one you connect to").dim()),
            None => spans.push(match wanted(app, name_width).filter(|_| is_selected) {
                Some(name) => Span::from(format!("Enter puts {} here", name)).dim(),
                None => Span::from("–").dim(),
            }),
        }
        row(is_selected, spans, width)
    }));
    f.render_widget(Paragraph::new(lines), area);
    app.fallback_panel.cursor = cursor;
}
