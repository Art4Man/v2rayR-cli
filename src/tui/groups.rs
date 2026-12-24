//! Groups of servers: the row above the list, and the panel that changes them. A group is a
//! `ProfileItem` of its own, a subscription is one without any work.

use crate::core::plan::group_members;
use crate::models::profile::{ConfigType, ProfileItem};
use crate::services::storage;
use crate::tui::app::{count_of, App, Cursor, Mode, Question, Tab};
use crate::tui::form::Form;
use crate::tui::ui::{fit, row, selected_style, sides, title_if, width_of};
use crate::utils::text::{printable, truncate};
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::prelude::*;
use ratatui::widgets::Paragraph;
use std::collections::HashSet;

const NAME_WIDTH: usize = 24;
const PANEL_ROWS: usize = 6;

pub struct Group {
    pub id: String,
    pub name: String,
    pub is_sub: bool,
    members: HashSet<String>,
    /// Members that come from any subscription
    from_subs: usize,
}

/// What the panel changes. The servers are fixed when it opens, because the list below the
/// cursor changes with the groups.
#[derive(Default)]
pub struct Panel {
    servers: Vec<ProfileItem>,
    cursor: Cursor,
}

pub fn load(app: &App) -> Vec<Group> {
    let make = |id: &str, name: String, is_sub, members: Vec<&ProfileItem>| Group {
        id: id.to_string(),
        name: printable(&name),
        is_sub,
        from_subs: members
            .iter()
            .filter(|s| s.subscription_id.is_some())
            .count(),
        members: members.into_iter().map(|s| s.id.clone()).collect(),
    };
    let own = app
        .servers
        .iter()
        .filter(|s| s.config_type == ConfigType::Group);
    let own = own.map(|g| make(&g.id, g.label(), false, group_members(g, &app.servers)));
    let subs = app.subscriptions.iter().map(|sub| {
        let is_member = |s: &&ProfileItem| s.subscription_id.as_ref() == Some(&sub.id);
        let members = app.servers.iter().filter(is_member).collect();
        make(&sub.id, sub.remarks.clone(), true, members)
    });
    own.chain(subs).collect()
}

impl App {
    pub fn group(&self) -> Option<&Group> {
        let id = self.group_id.as_ref()?;
        self.groups.iter().find(|g| g.id == *id)
    }

    pub fn is_in_group(&self, server: &ProfileItem) -> bool {
        self.group().is_none_or(|g| g.members.contains(&server.id))
    }

    fn own_groups(&self) -> impl Iterator<Item = &Group> {
        self.groups.iter().filter(|g| !g.is_sub)
    }

    pub fn next_group(&mut self, step: isize) {
        if self.groups.is_empty() {
            return self.notify("No groups yet. n puts the selected server into one");
        }
        let current = self.group_id.as_ref();
        let current = current.and_then(|id| self.groups.iter().position(|g| g.id == *id));
        let count = self.groups.len() as isize + 1;
        let next = (current.map_or(0, |i| i as isize + 1) + step).rem_euclid(count);
        let next = (next > 0).then(|| self.groups[next as usize - 1].id.clone());
        self.show_group(next);
    }

    /// `None` shows all servers.
    pub fn show_group(&mut self, id: Option<String>) {
        if self.group_id == id {
            return;
        }
        self.group_id = id;
        self.marked.clear();
        self.server_cursor = Cursor::default();
        self.sub_cursor = Cursor::default();
        self.update_visible();
        self.update_tree();
        self.select_active();
    }

    pub fn open_groups_panel(&mut self) {
        self.group_panel = Panel {
            servers: self.chosen_servers(),
            cursor: Cursor::default(),
        };
        self.status = None;
        match self.own_groups().count() {
            0 => self.new_group(),
            _ => self.mode = Mode::Groups,
        }
    }

    fn new_group(&mut self) {
        let mut group = ProfileItem::new(ConfigType::Group, "group".to_string(), 0);
        let servers = self.group_panel.servers.iter();
        group.members = servers.map(|s| s.id.clone()).collect();
        self.form = Some(Form::server(group, true));
        self.enter_form();
    }

    fn panel_group(&self) -> Option<(String, String)> {
        let group = self.own_groups().nth(self.group_panel.cursor.selected)?;
        Some((group.id.clone(), group.name.clone()))
    }

    fn edit_group(&mut self) {
        let id = self.panel_group().map(|(id, _)| id);
        if let Some(mut group) = id.and_then(|id| self.server(&id)).cloned() {
            self.name_chain(&mut group.via, &mut group.exit);
            self.form = Some(Form::server(group, false));
            self.enter_form();
        }
    }

    /// Puts the servers into the selected group, or takes them out when all are in it.
    fn toggle_group(&mut self) {
        let Some((id, name)) = self.panel_group() else {
            return;
        };
        let ids: Vec<String> = self
            .group_panel
            .servers
            .iter()
            .map(|s| s.id.clone())
            .collect();
        if ids.is_empty() {
            return self.notify("Select a server in the list first");
        }
        let result = change_members(&id, &ids).and_then(|()| self.reload());
        if self.check(result).is_none() {
            return;
        }
        self.marked.clear();
        let after = self.groups.iter().find(|g| g.id == id);
        let is_still_in = after.is_some_and(|g| ids.iter().all(|id| g.members.contains(id)));
        let follows = self.server(&id).is_some_and(|g| g.member_sub.is_some());
        let in_use = self.connection.as_ref().and_then(|c| c.server_id.as_ref()) == Some(&id);
        if in_use {
            self.notify(format!(
                "'{}' is in use. The change counts from the next connection on",
                name
            ));
        } else if follows && is_still_in {
            self.notify(format!("'{}' always has its whole subscription", name));
        }
    }

    fn ask_to_delete_group(&mut self) {
        if let Some((id, name)) = self.panel_group() {
            let name = truncate(&name, 30);
            self.ask(
                Question::DeleteGroup(id),
                format!("Delete the group '{name}'? Its servers stay. y yes, any other key no"),
            );
        }
    }

    pub fn delete_group(&mut self, id: &str) {
        if self.is_in_use(|server| server.id == id) {
            return;
        }
        let result = storage::remove_servers(&[id.to_string()]);
        if self.check(result).is_none() {
            return;
        }
        self.reload_or_report();
        let count = self.own_groups().count();
        self.group_panel.cursor.clamp(count);
        if count == 0 {
            self.mode = Mode::Normal;
        }
        self.notify("Deleted the group. Its servers are still there");
    }

    /// The mode after the form of a group.
    pub fn mode_after_group(&mut self, id: &str) -> Mode {
        let position = self.own_groups().position(|g| g.id == *id);
        if let Some(position) = position {
            self.group_panel.cursor.selected = position;
        }
        match self.own_groups().next() {
            Some(_) => Mode::Groups,
            None => Mode::Normal,
        }
    }

    pub fn is_group_name_taken(&self, group: &ProfileItem) -> bool {
        self.own_groups()
            .any(|g| g.id != group.id && g.name == printable(&group.label()))
    }
}

fn change_members(group: &str, ids: &[String]) -> Result<()> {
    storage::modify_server(group, |group| {
        let are_in = ids.iter().all(|id| group.members.contains(id));
        group.members.retain(|id| !ids.contains(id));
        if !are_in {
            group.members.extend_from_slice(ids);
        }
        Ok(())
    })
}

pub fn handle_key(app: &mut App, key: KeyEvent) {
    let count = app.own_groups().count();
    match key.code {
        KeyCode::Esc | KeyCode::Enter | KeyCode::Char('n' | 'q') => app.mode = Mode::Normal,
        KeyCode::Down | KeyCode::Char('j') => app.group_panel.cursor.step(1, count),
        KeyCode::Up | KeyCode::Char('k') => app.group_panel.cursor.step(-1, count),
        KeyCode::Char(' ') => app.toggle_group(),
        KeyCode::Char('a') => app.new_group(),
        KeyCode::Char('e') => app.edit_group(),
        KeyCode::Char('x') | KeyCode::Delete => app.ask_to_delete_group(),
        _ => {}
    }
}

/// `All` and every group with its number of servers. Those around the current one are shown
/// when there is no room for all.
pub fn line(app: &App, width: usize) -> Line<'static> {
    let on_subs = app.tab == Tab::Subscriptions;
    let real = app
        .servers
        .iter()
        .filter(|s| s.config_type != ConfigType::Group);
    let all = match on_subs {
        true => real.filter(|s| s.subscription_id.is_some()).count(),
        false => real.count(),
    };
    let mut items = vec![("All".to_string(), all, app.group().is_none())];
    items.extend(app.groups.iter().map(|g| {
        let count = if on_subs {
            g.from_subs
        } else {
            g.members.len()
        };
        let is_current = app.group_id.as_ref() == Some(&g.id);
        (fit(&g.name, NAME_WIDTH), count, is_current)
    }));
    let size = |(name, count, _): &(String, usize, bool)| {
        width_of(name) + count.to_string().len() + 3 // two spaces around, one between
    };
    let current = items.iter().position(|i| i.2).unwrap_or(0);
    let (mut first, mut last) = (current, current);
    let mut room = width.saturating_sub(size(&items[current]) + 5);
    loop {
        let next = items.get(last + 1).map(size).filter(|s| *s <= room);
        let before = first.checked_sub(1).map(|i| size(&items[i]));
        if let Some(size) = next {
            last += 1;
            room -= size;
        } else if let Some(size) = before.filter(|s| *s <= room) {
            first -= 1;
            room -= size;
        } else {
            break;
        }
    }
    let mut spans = vec![Span::from(if first > 0 { "…" } else { " " }).dim()];
    for (name, count, is_current) in &items[first..=last] {
        let (name, count) = (format!(" {}", name), format!(" {} ", count));
        spans.extend(match is_current {
            true => [
                Span::from(name).style(selected_style()).bold(),
                Span::from(count).style(selected_style()),
            ],
            false => [Span::from(name).dim(), Span::from(count).dim()],
        });
    }
    if last + 1 < items.len() {
        spans.push(Span::from(" …").dim());
    }
    Line::from(spans)
}

pub fn panel_height(app: &App) -> u16 {
    app.own_groups().count().min(PANEL_ROWS) as u16 + 2
}

pub fn draw_panel(f: &mut Frame, app: &mut App, area: Rect) {
    let width = area.width as usize;
    let servers = &app.group_panel.servers;
    let what = match servers.as_slice() {
        [] => "Groups".to_string(),
        [server] => format!("Groups of {}", printable(&server.label())),
        servers => format!("Groups of {}", count_of(servers.len(), "server")),
    };
    let sub = match servers.as_slice() {
        [server] => server.subscription_id.as_ref(),
        _ => None,
    };
    let sub = sub.and_then(|id| app.groups.iter().find(|g| g.id == *id));
    let sub = sub.map_or(String::new(), |g| {
        format!("also in subscription {}  ", g.name)
    });
    let title = Span::from(format!("  {}", fit(&what, width.saturating_sub(4)))).bold();
    let title = sides(Line::from(title), Line::from(Span::from(sub).dim()), width);

    let mut cursor = app.group_panel.cursor;
    let own: Vec<&Group> = app.own_groups().collect();
    let height = (area.height as usize).saturating_sub(2);
    let mut lines = vec![Line::default(), title];
    lines.extend(cursor.window(height, own.len()).map(|i| {
        let group = own[i];
        let is_in = |s: &ProfileItem| group.members.contains(&s.id);
        let count = servers.iter().filter(|s| is_in(s)).count();
        let mark = match count {
            0 => Span::from("[ ] ").dim(),
            n if n == servers.len() => Span::from("[x] "),
            _ => Span::from("[-] "),
        };
        let name = fit(&group.name, NAME_WIDTH);
        let gap = " ".repeat(18usize.saturating_sub(width_of(&name)).max(2));
        let spans = vec![
            Span::from("  "),
            mark,
            title_if(i == cursor.selected, name),
            Span::from(gap),
            Span::from(count_of(group.members.len(), "server")).dim(),
        ];
        row(i == cursor.selected, spans, width)
    }));
    f.render_widget(Paragraph::new(lines), area);
    app.group_panel.cursor = cursor;
}
