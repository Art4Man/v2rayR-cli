//! The ruleset popup and the rules inside a ruleset.

use crate::models::routing::{RoutingRule, RoutingRuleset};
use crate::services::{routing, storage};
use crate::tui::app::{App, Mode};
use crate::tui::form::{Form, Target};
use crate::tui::ui::popup;
use anyhow::{ensure, Context, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::prelude::*;
use ratatui::widgets::{Block, Paragraph, Row, Table};

/// Where a closed form leads back to.
pub fn mode_after(target: &Target) -> Mode {
    match target {
        Target::Ruleset { .. } => Mode::Rulesets,
        Target::Rule { .. } => Mode::Rules,
        _ => Mode::Normal,
    }
}

pub fn handle_rulesets(app: &mut App, key: KeyEvent) {
    let confirmed = std::mem::take(&mut app.confirm_delete);
    let count = app.rulesets.len();
    match key.code {
        KeyCode::Char('v') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.paste_clipboard()
        }
        KeyCode::Esc | KeyCode::Char('q') => app.mode = Mode::Normal,
        KeyCode::Down | KeyCode::Char('j') => app.ruleset_cursor.step(1, count),
        KeyCode::Up | KeyCode::Char('k') => app.ruleset_cursor.step(-1, count),
        KeyCode::Enter => app.choose_ruleset(),
        KeyCode::Char('e') => {
            app.rule_cursor = Default::default();
            app.mode = Mode::Rules;
        }
        KeyCode::Char('a') => app.name_ruleset(None, true),
        KeyCode::Char('c') => app.name_ruleset(app.open_ruleset().cloned(), true),
        KeyCode::Char('n') => app.name_ruleset(app.open_ruleset().cloned(), false),
        KeyCode::Char('x') | KeyCode::Delete => app.delete_ruleset(confirmed),
        _ => {}
    }
}

pub fn handle_rules(app: &mut App, key: KeyEvent) {
    let confirmed = std::mem::take(&mut app.confirm_delete);
    let count = app.open_ruleset().map_or(0, |r| r.rules.len());
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => app.close_rules(),
        KeyCode::Char('J') => app.move_rule(1),
        KeyCode::Char('K') => app.move_rule(-1),
        KeyCode::Down if shift => app.move_rule(1),
        KeyCode::Up if shift => app.move_rule(-1),
        KeyCode::Down | KeyCode::Char('j') => app.rule_cursor.step(1, count),
        KeyCode::Up | KeyCode::Char('k') => app.rule_cursor.step(-1, count),
        KeyCode::Char('a') => {
            let index = (app.rule_cursor.selected + 1).min(count);
            app.open_form(Form::rule(RoutingRule::new("direct"), index, true));
        }
        KeyCode::Char('e') | KeyCode::Enter => {
            if let Some(rule) = app.selected_rule().cloned() {
                app.open_form(Form::rule(rule, app.rule_cursor.selected, false));
            }
        }
        KeyCode::Char(' ') => app.toggle_rule(),
        KeyCode::Char('x') | KeyCode::Delete => app.delete_rule(confirmed),
        _ => {}
    }
}

impl App {
    /// The ruleset selected in the popup, which is also the one whose rules are shown.
    fn open_ruleset(&self) -> Option<&RoutingRuleset> {
        self.rulesets.get(self.ruleset_cursor.selected)
    }

    fn selected_rule(&self) -> Option<&RoutingRule> {
        self.open_ruleset()?.rules.get(self.rule_cursor.selected)
    }

    fn open_form(&mut self, form: Form) {
        self.form = Some(form);
        self.enter_form();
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
        let mut ruleset = ruleset.unwrap_or(RoutingRuleset {
            id: String::new(),
            remarks: String::new(),
            rules: Vec::new(),
        });
        if copy_from.is_some() {
            ruleset.remarks += " copy";
        }
        self.open_form(Form::ruleset(ruleset, copy_from, is_new));
    }

    fn delete_ruleset(&mut self, confirmed: bool) {
        let Some(RoutingRuleset { id, remarks, .. }) = self.open_ruleset().cloned() else {
            return;
        };
        let preset = routing::is_preset(&id);
        if !confirmed {
            self.confirm_delete = true;
            self.info(match preset {
                true => format!("Press x again to restore the original rules of '{remarks}'"),
                false => format!("Press x again to delete '{remarks}'"),
            });
            return;
        }
        let result = routing::delete(&id).and_then(|_| self.reload_rulesets());
        if self.check(result).is_some() {
            let done = if preset { "Restored" } else { "Deleted" };
            self.notify(format!("{} '{}'", done, remarks));
        }
    }

    pub fn import_rulesets(&mut self, text: &str) -> Result<()> {
        ensure!(
            !text.trim().starts_with("http"),
            "Import a URL with: v2rayr routing import <url>"
        );
        let imports = routing::import(text, "Imported")?;
        self.reload_rulesets()?;
        self.ruleset_cursor.selected = self.rulesets.len() - 1;
        let names: Vec<String> = imports
            .iter()
            .map(|i| format!("'{}'", i.ruleset.remarks))
            .collect();
        let warnings: Vec<String> = imports.into_iter().flat_map(|i| i.warnings).collect();
        let names = names.join(", ");
        match warnings.first() {
            None => self.notify(format!("Imported {}", names)),
            // Shown like an error to get room for the whole text
            Some(first) => self.error(format!(
                "Imported {}, {} warning(s): {}",
                names,
                warnings.len(),
                first
            )),
        }
        Ok(())
    }

    /// Changes the rules of the open ruleset, unless another program did so since they were
    /// read: positions would then point to other rules.
    fn change_rules(&mut self, change: impl FnOnce(&mut Vec<RoutingRule>)) -> Result<()> {
        let seen = self.open_ruleset().context("No ruleset selected")?;
        let id = seen.id.clone();
        let result = routing::modify(&id, |stored| {
            ensure!(
                stored == seen,
                "Another program changed this ruleset, look at it again"
            );
            change(&mut stored.rules);
            Ok(())
        });
        self.reload_rulesets()?;
        result?;
        self.rules_changed |= id == self.config.routing.active_ruleset;
        Ok(())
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

    fn delete_rule(&mut self, confirmed: bool) {
        let index = self.rule_cursor.selected;
        if self.selected_rule().is_none() {
            return;
        }
        if !confirmed {
            self.confirm_delete = true;
            self.info(format!("Press x again to delete rule {}", index));
            return;
        }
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
        let mut ruleset = ruleset.clone();
        form.apply(&mut ruleset)?;
        if form.is_new {
            ruleset = routing::create(&ruleset.remarks, copy_from.as_deref())?;
        } else {
            routing::rename(&ruleset.id, &ruleset.remarks)?;
        }
        self.reload_rulesets()?;
        let position = self.rulesets.iter().position(|r| r.id == ruleset.id);
        self.ruleset_cursor.selected = position.unwrap_or(0);
        self.notify(format!("Saved '{}'", ruleset.remarks));
        Ok(())
    }

    pub fn save_rule(&mut self, form: &Form) -> Result<()> {
        let Target::Rule { rule, index } = &form.target else {
            return Ok(());
        };
        let mut rule = rule.clone();
        form.apply(&mut rule)?;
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

pub fn draw_rules(f: &mut Frame, app: &mut App) {
    let Some(ruleset) = app.rulesets.get(app.ruleset_cursor.selected) else {
        return;
    };
    // The status box below has to stay visible
    let highest = f.area().height.saturating_sub(12).max(6);
    let height = (ruleset.rules.len().max(1) as u16 + 3).min(highest);
    let area = popup(f, 100, height);
    let block = Block::bordered()
        .title(format!(" {} ", ruleset.remarks))
        .cyan();
    if ruleset.rules.is_empty() {
        let text = Paragraph::new(" No rules yet, everything goes through the proxy. a adds one");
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
            false => Style::new().dark_gray(),
        };
        Row::new([
            i.to_string(),
            if rule.enabled { "on" } else { "off" }.to_string(),
            rule.outbound_tag.clone(),
            rule.summary(),
            rule.remarks.clone().unwrap_or_default(),
        ])
        .style(match i == selected {
            true => style.reversed(),
            false => style,
        })
    });
    let widths = [
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Length(8),
        Constraint::Fill(3),
        Constraint::Fill(2),
    ];
    let header = Row::new(["#", "", "Outbound", "Conditions", "Name"]).bold();
    f.render_widget(Table::new(rows, widths).header(header).block(block), area);
}
