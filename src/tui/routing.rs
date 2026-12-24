//! The ruleset popup and the rules inside a ruleset.

use crate::models::profile::ProfileItem;
use crate::models::routing::{RoutingRule, RoutingRuleset, SERVER};
use crate::services::{routing, storage};
use crate::tui::app::{count_of, App, Mode, Question};
use crate::tui::form::{Form, Target};
use crate::tui::header::ruleset_name;
use crate::tui::ui::{frame, popup, selected_style};
use crate::utils::text::{printable, truncate};
use anyhow::{ensure, Context, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::prelude::*;
use ratatui::widgets::{Paragraph, Row, Table};

pub fn handle_rulesets(app: &mut App, key: KeyEvent) {
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    // The last row makes a new route
    let count = app.rulesets.len() + 1;
    match key.code {
        KeyCode::Char('v') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.paste_clipboard()
        }
        KeyCode::Esc | KeyCode::Char('q') => app.mode = Mode::Normal,
        KeyCode::Char('J') => app.move_ruleset(1),
        KeyCode::Char('K') => app.move_ruleset(-1),
        KeyCode::Down if shift => app.move_ruleset(1),
        KeyCode::Up if shift => app.move_ruleset(-1),
        KeyCode::Down | KeyCode::Char('j') => app.ruleset_cursor.step(1, count),
        KeyCode::Up | KeyCode::Char('k') => app.ruleset_cursor.step(-1, count),
        KeyCode::Char('a') => app.name_ruleset(None, true),
        KeyCode::Enter if app.open_ruleset().is_none() => app.name_ruleset(None, true),
        KeyCode::Enter => app.choose_ruleset(),
        KeyCode::Char('e') if app.open_ruleset().is_some() => app.open_rules(),
        KeyCode::Char('c') => app.name_ruleset(app.open_ruleset().cloned(), true),
        KeyCode::Char('n') if app.open_ruleset().is_some() => {
            app.name_ruleset(app.open_ruleset().cloned(), false)
        }
        KeyCode::Char('u') => app.ask_update_ruleset(),
        KeyCode::Char('x') | KeyCode::Delete => app.ask_delete_ruleset(),
        _ => {}
    }
}

pub fn handle_rules(app: &mut App, key: KeyEvent) {
    let count = app.open_ruleset().map_or(0, |r| r.rules.len());
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    match key.code {
        KeyCode::Char('v') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.paste_clipboard()
        }
        KeyCode::Esc | KeyCode::Char('q') => app.close_rules(),
        KeyCode::Char('J') => app.move_rule(1),
        KeyCode::Char('K') => app.move_rule(-1),
        KeyCode::Down if shift => app.move_rule(1),
        KeyCode::Up if shift => app.move_rule(-1),
        KeyCode::Down | KeyCode::Char('j') => app.rule_cursor.step(1, count),
        KeyCode::Up | KeyCode::Char('k') => app.rule_cursor.step(-1, count),
        KeyCode::Char('a') => {
            let index = (app.rule_cursor.selected + 1).min(count);
            app.open_form(Form::rule(
                RoutingRule::new("direct"),
                String::new(),
                index,
                true,
            ));
        }
        KeyCode::Char('e') | KeyCode::Enter => {
            if let Some(rule) = app.selected_rule().cloned() {
                let server = app.route_server(&rule.outbound_tag);
                app.open_form(Form::rule(rule, server, app.rule_cursor.selected, false));
            }
        }
        KeyCode::Char(' ') => app.toggle_rule(),
        KeyCode::Char('x') | KeyCode::Delete => app.ask_delete_rule(),
        _ => {}
    }
}

impl App {
    /// The ruleset selected in the popup, which is also the one whose rules are shown.
    fn open_ruleset(&self) -> Option<&RoutingRuleset> {
        self.rulesets.get(self.ruleset_cursor.selected)
    }

    pub fn new_route(&mut self) {
        self.open_rulesets();
        self.name_ruleset(None, true);
    }

    fn open_rules(&mut self) {
        self.rule_cursor = Default::default();
        self.mode = Mode::Rules;
    }

    fn selected_rule(&self) -> Option<&RoutingRule> {
        self.open_ruleset()?.rules.get(self.rule_cursor.selected)
    }

    fn open_form(&mut self, form: Form) {
        self.form = Some(form);
        self.enter_form();
    }

    /// Name of the server in an outbound tag, or nothing.
    fn route_server(&self, tag: &str) -> String {
        match tag.starts_with(SERVER) {
            true => routing::outbound_name(tag, &self.servers),
            false => String::new(),
        }
    }

    fn reload_rulesets(&mut self) -> Result<()> {
        self.rulesets = storage::load_routing_rulesets()?;
        self.ruleset_cursor.clamp(self.rulesets.len());
        let rules = self.open_ruleset().map_or(0, |r| r.rules.len());
        self.rule_cursor.clamp(rules);
        Ok(())
    }

    /// Asks for the name of a new ruleset, of a copy, or a new name for `ruleset`.
    fn name_ruleset(&mut self, ruleset: Option<RoutingRuleset>, is_new: bool) {
        let copy_from = ruleset.as_ref().map(|r| r.id.clone()).filter(|_| is_new);
        let mut ruleset = ruleset.unwrap_or(RoutingRuleset::new(""));
        if copy_from.is_some() {
            ruleset.remarks += " copy";
        }
        let server = self.route_server(&ruleset.final_outbound);
        self.open_form(Form::ruleset(ruleset, server, copy_from, is_new));
    }

    fn ask_delete_ruleset(&mut self) {
        let Some(RoutingRuleset { id, remarks, .. }) = self.open_ruleset().cloned() else {
            return;
        };
        let what = match routing::is_preset(&id) {
            true => format!("Restore the original rules of '{remarks}'"),
            false => format!("Delete '{remarks}'"),
        };
        let text = format!("{what}? y yes, any other key cancels");
        self.ask(Question::DeleteRuleset(id), text);
    }

    pub fn delete_ruleset(&mut self, id: &str) {
        let result = routing::delete(id).and_then(|_| self.reload_rulesets());
        if self.check(result).is_some() {
            let preset = routing::is_preset(id);
            self.notify(if preset { "Restored" } else { "Deleted" });
        }
    }

    pub fn import_rulesets(&mut self, text: &str) -> Result<()> {
        ensure!(
            !text.trim().starts_with("http"),
            "Enter the address in the settings of a route (n), then u loads the rules"
        );
        let imports = routing::import(text, "Imported", None)?;
        self.reload_rulesets()?;
        self.ruleset_cursor.selected = self.rulesets.len() - 1;
        let names: Vec<String> = imports
            .iter()
            .map(|i| format!("'{}'", i.ruleset.remarks))
            .collect();
        let warnings: Vec<String> = imports.into_iter().flat_map(|i| i.warnings).collect();
        self.report_import(format!("Imported {}", names.join(", ")), &warnings);
        Ok(())
    }

    fn report_import(&mut self, done: String, warnings: &[String]) {
        match warnings.first() {
            None => self.notify(done),
            // Shown like an error to get room for the whole text
            Some(first) => {
                let count = warnings.len();
                self.error(format!("{done}, {count} warning(s): {first}"))
            }
        }
    }

    /// Adds rules from the clipboard to the open ruleset.
    pub fn import_rules(&mut self, text: &str) -> Result<()> {
        let ruleset = self.open_ruleset().context("No route selected")?;
        let (id, before) = (ruleset.id.clone(), ruleset.rules.len());
        let import = routing::import_into(&id, text, true)?;
        self.reload_rulesets()?;
        self.rules_changed |= id == self.config.routing.active_ruleset;
        let added = import.ruleset.rules.len() - before.min(import.ruleset.rules.len());
        self.report_import(
            format!("Added {}", count_of(added, "rule")),
            &import.warnings,
        );
        Ok(())
    }

    fn ask_update_ruleset(&mut self) {
        let Some(RoutingRuleset {
            id, remarks, url, ..
        }) = self.open_ruleset().cloned()
        else {
            return;
        };
        if url.is_none() {
            return self.error(format!(
                "'{remarks}' has no update address. n opens its settings"
            ));
        }
        let text = format!(
            "Replace the rules of '{remarks}' with those at its address? y yes, any other key cancels"
        );
        self.ask(Question::UpdateRuleset(id), text);
    }

    pub fn ruleset_updated(&mut self, result: Result<routing::Import>) {
        let Some(import) = self.check(result) else {
            return;
        };
        let result = self.reload_rulesets();
        self.check(result);
        let ruleset = import.ruleset;
        if ruleset.id == self.config.routing.active_ruleset && import.warnings.is_empty() {
            return self.reconnect("Route updated");
        }
        let count = count_of(ruleset.rules.len(), "rule");
        let done = format!("'{}' now has {}", ruleset.remarks, count);
        self.report_import(done, &import.warnings);
    }

    /// Changes the rules of the open ruleset, unless another program did so since they were
    /// read: positions would then point to other rules.
    fn change_rules(&mut self, change: impl FnOnce(&mut Vec<RoutingRule>)) -> Result<()> {
        let seen = self.open_ruleset().context("No route selected")?;
        let id = seen.id.clone();
        let result = routing::modify(&id, |stored| {
            ensure!(
                stored == seen,
                "Another program changed this route, look at it again"
            );
            change(&mut stored.rules);
            Ok(())
        });
        self.reload_rulesets()?;
        result?;
        self.rules_changed |= id == self.config.routing.active_ruleset;
        Ok(())
    }

    fn move_ruleset(&mut self, step: isize) {
        let Some(id) = self.open_ruleset().map(|r| r.id.clone()) else {
            return;
        };
        let moved = routing::move_to(&id, |from, _| from.saturating_add_signed(step));
        let moved = moved.and_then(|to| self.reload_rulesets().map(|_| to));
        if let Some(to) = self.check(moved) {
            self.ruleset_cursor.selected = to;
        }
    }

    fn move_rule(&mut self, step: isize) {
        let from = self.rule_cursor.selected;
        let count = self.open_ruleset().map_or(0, |r| r.rules.len());
        let Some(to) = from.checked_add_signed(step).filter(|to| *to < count) else {
            return;
        };
        let result = self.change_rules(|rules| rules.swap(from, to));
        if self.check(result).is_some() {
            self.rule_cursor.selected = to;
        }
    }

    fn toggle_rule(&mut self) {
        let index = self.rule_cursor.selected;
        let Some(mut rule) = self.selected_rule().cloned() else {
            return;
        };
        rule.enabled = !rule.enabled;
        let valid = match rule.enabled {
            true => routing::check_rule(&rule),
            false => Ok(()),
        };
        let result = valid.and_then(|_| self.change_rules(|rules| rules[index] = rule));
        self.check(result);
    }

    fn ask_delete_rule(&mut self) {
        let index = self.rule_cursor.selected;
        if self.selected_rule().is_some() {
            let text = format!("Delete rule {index}? y yes, any other key cancels");
            self.ask(Question::DeleteRule(index), text);
        }
    }

    pub fn delete_rule(&mut self, index: usize) {
        let result = self.change_rules(|rules| {
            rules.remove(index);
        });
        if self.check(result).is_some() {
            self.notify(format!("Deleted rule {}", index));
        }
    }

    /// Several edits cost one reconnect, when the rules are closed.
    fn close_rules(&mut self) {
        self.mode = Mode::Rulesets;
        if std::mem::take(&mut self.rules_changed) {
            self.reconnect("Rules changed");
        }
    }

    pub fn save_ruleset(&mut self, form: &Form) -> Result<()> {
        let Target::Ruleset { ruleset, copy_from } = &form.target else {
            return Ok(());
        };
        let last = form.outbound("final_outbound", &ruleset.final_outbound)?;
        let change = |stored: &mut RoutingRuleset| {
            form.apply(stored)?;
            stored.final_outbound = last;
            Ok(())
        };
        let id = if form.is_new {
            routing::create(&ruleset.remarks, copy_from.as_deref(), change)?.id
        } else {
            routing::edit(&ruleset.id, change)?;
            ruleset.id.clone()
        };
        self.reload_rulesets()?;
        let position = self.rulesets.iter().position(|r| r.id == id);
        self.ruleset_cursor.selected = position.unwrap_or(0);
        let Some(saved) = self.open_ruleset() else {
            return Ok(());
        };
        let name = saved.remarks.clone();
        let is_changed = saved.final_outbound != ruleset.final_outbound
            || saved.domain_strategy != ruleset.domain_strategy;
        if form.is_new {
            self.open_rules();
            self.notify(format!("Saved '{}'. Now add its rules with a", name));
        } else if is_changed && id == self.config.routing.active_ruleset {
            self.reconnect("Route changed");
        } else {
            self.notify(format!("Saved '{}'", name));
        }
        Ok(())
    }

    pub fn save_rule(&mut self, form: &Form) -> Result<()> {
        let Target::Rule { rule, index } = &form.target else {
            return Ok(());
        };
        let rule_tag = rule.outbound_tag.clone();
        let mut rule = rule.clone();
        form.apply(&mut rule)?;
        rule.outbound_tag = form.outbound("outbound_tag", &rule_tag)?;
        routing::check_rule(&rule)?;
        self.change_rules(|rules| match form.is_new {
            true => rules.insert(*index, rule),
            false => rules[*index] = rule,
        })?;
        self.rule_cursor.selected = *index;
        self.notify(format!("Saved rule {}", index));
        Ok(())
    }
}

/// What happens to traffic without a rule.
pub fn rest_text(ruleset: &RoutingRuleset, servers: &[ProfileItem]) -> String {
    match ruleset.final_outbound.as_str() {
        "direct" => "goes direct".to_string(),
        "block" => "is blocked".to_string(),
        "proxy" => "uses the server".to_string(),
        tag => {
            let name = printable(&routing::outbound_name(tag, servers));
            format!("uses {}", truncate(&name, 20))
        }
    }
}

pub fn draw_rules(f: &mut Frame, app: &mut App) {
    let Some(ruleset) = app.rulesets.get(app.ruleset_cursor.selected) else {
        return;
    };
    // The status box below has to stay visible
    let highest = f.area().height.saturating_sub(12).max(6);
    let height = (ruleset.rules.len().max(1) as u16 + 3).min(highest);
    let area = popup(f, 100, height);
    let block = frame(&format!(" {} ", ruleset_name(ruleset)));
    if ruleset.rules.is_empty() {
        let rest = rest_text(ruleset, &app.servers);
        let text = Paragraph::new(format!(" No rules yet, everything {rest}. a adds one"));
        f.render_widget(text.block(block), area);
        return;
    }
    let range = app
        .rule_cursor
        .window(height as usize - 3, ruleset.rules.len());
    let selected = app.rule_cursor.selected;
    let rows = range.map(|i| {
        let rule = &ruleset.rules[i];
        let style = match rule.enabled {
            true => Style::new().fg(Color::Reset),
            false => Style::new().dim(),
        };
        Row::new([
            i.to_string(),
            if rule.enabled { "on" } else { "off" }.to_string(),
            printable(&routing::outbound_name(&rule.outbound_tag, &app.servers)),
            rule.summary(),
            rule.remarks.clone().unwrap_or_default(),
        ])
        .style(match i == selected {
            true => style.patch(selected_style()),
            false => style,
        })
    });
    let has_server = ruleset
        .rules
        .iter()
        .any(|r| r.outbound_tag.starts_with(SERVER));
    let widths = [
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Length(if has_server { 18 } else { 8 }),
        Constraint::Fill(3),
        Constraint::Fill(2),
    ];
    let header = Row::new(["#", "", "Send to", "Conditions", "Name"]).dim();
    f.render_widget(Table::new(rows, widths).header(header).block(block), area);
}
