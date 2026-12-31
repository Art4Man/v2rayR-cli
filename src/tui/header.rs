//! The top bar: the connection, who uses it, and how fast it is.

use crate::models::app_config::{AppConfig, RoutingMode};
use crate::models::routing::RoutingRuleset;
use crate::tui::app::{App, Mode, Phase};
use crate::tui::ui::{fit, keys, sides, width_of, SLOW_MS};
use crate::utils::text::{format_bytes, printable};
use ratatui::prelude::*;
use std::time::{Duration, Instant};

const STEP: Duration = Duration::from_millis(130);
/// The longest usual state, so that nothing moves when the state changes
const STATE_WIDTH: usize = 12;
const ROUTE_WIDTH: usize = 24;

/// The port label leaves to the top and comes back from there when it changes.
#[derive(Default)]
pub struct Motion {
    shown: Option<bool>,
    since: Option<Instant>,
}

/// Where the label of the port is: (for system programs, one row higher)
type Place = Option<(bool, bool)>;

impl Motion {
    pub fn is_running(&self) -> bool {
        self.since.is_some_and(|since| since.elapsed() < STEP * 4)
    }

    fn place(&mut self, is_system: bool) -> Place {
        if self
            .shown
            .replace(is_system)
            .is_some_and(|old| old != is_system)
        {
            self.since = Some(Instant::now());
        }
        let steps = self.since.map_or(u128::MAX, |since| {
            since.elapsed().as_millis() / STEP.as_millis()
        });
        match steps {
            0 => Some((!is_system, true)),
            1 => None,
            2 => Some((is_system, true)),
            _ => Some((is_system, false)),
        }
    }
}

fn state(phase: Phase) -> Span<'static> {
    match phase {
        Phase::Connecting => Span::from("Connecting").yellow(),
        Phase::Disconnecting => Span::from("Disconnecting").yellow(),
        Phase::Checking => Span::from("Checking").yellow(),
        Phase::Works(_) => Span::from("Connected").green(),
        Phase::Untested => Span::from("Connected").yellow(),
        Phase::NoTraffic => Span::from("No traffic").red(),
        Phase::Offline => Span::from("No internet").red(),
        Phase::Restarting => Span::from("Restarting").yellow(),
        Phase::Disconnected => Span::from("Not connected"),
    }
    .bold()
}

/// What stands at the right, longest first. The first one that fits is used.
fn results(app: &App, phase: Phase, gap: &str) -> Vec<Line<'static>> {
    let text = |text: &'static str| vec![Line::from(text)];
    let ms = match phase {
        Phase::Works(ms) => ms,
        Phase::Checking => return vec![Line::from("does it work?").dim()],
        Phase::Untested => return vec![Line::from("not tested").dim()],
        Phase::NoTraffic => return text("stopped answering"),
        Phase::Offline => return text("goes on by itself"),
        Phase::Restarting => return text(app.restarting.unwrap_or("the core stopped")),
        _ => return vec![Line::default()],
    };
    let number = Span::from(format!("{} ms", ms));
    let delay = vec![
        Span::from("delay ").dim(),
        match ms {
            SLOW_MS.. => number.yellow(),
            _ => number,
        },
    ];
    let (up, down) = app.traffic.speed;
    let mut with_down = delay.clone();
    with_down.push(Span::from(format!("{}↓", gap)).dim());
    with_down.push(Span::from(format!("{}/s", format_bytes(down))));
    let mut with_both = with_down.clone();
    with_both.push(Span::from("  ↑").dim());
    with_both.push(Span::from(format!("{}/s", format_bytes(up))));
    [with_both, with_down, delay].map(Line::from).to_vec()
}

/// Grey while nothing listens there.
fn port_label(port: u16, is_system: bool, is_open: bool) -> Vec<Span<'static>> {
    let name = |text: &'static str, stands_out: bool| match stands_out {
        true => Span::from(text),
        false => Span::from(text).dim(),
    };
    let number = Span::from(port.to_string());
    vec![
        name(
            if is_system { "System" } else { "Custom" },
            is_system && is_open,
        ),
        Span::from(" port ").dim(),
        if is_open { number } else { number.dim() },
    ]
}

/// Name of the route for the top bar.
pub fn route_name(config: &AppConfig, rulesets: &[RoutingRuleset]) -> String {
    let active = &config.routing.active_ruleset;
    let ruleset = rulesets.iter().find(|r| r.id == *active);
    match (config.routing.routing_mode, ruleset) {
        (RoutingMode::Global, _) => "Global".to_string(),
        (RoutingMode::Direct, _) => "Direct".to_string(),
        (RoutingMode::Rule, None) => "none".to_string(),
        (RoutingMode::Rule, Some(ruleset)) => ruleset_name(ruleset),
    }
}

/// Country names say enough for the built-in ones.
pub fn ruleset_name(ruleset: &RoutingRuleset) -> String {
    match RoutingRuleset::presets().iter().any(|p| p == ruleset) {
        true if ruleset.id == RoutingRuleset::default_global().id => "Global".to_string(),
        true => ruleset.remarks.replace("Bypass ", ""),
        false => printable(&ruleset.remarks),
    }
}

pub fn draw(app: &mut App, width: usize, is_compact: bool) -> Vec<Line<'static>> {
    let place = app.motion.place(app.uses_system_proxy());
    let phase = app.phase();
    let session = app.connection.as_ref().and_then(|c| c.session.as_ref());
    let config = session.map_or(&app.config, |s| &s.config);
    let port = config.inbound.socks_port;

    let is_open = phase != Phase::Disconnected;
    let state = state(phase);
    let gap = " ".repeat(STATE_WIDTH.saturating_sub(state.width()).max(2));
    let name = match (&app.busy, app.connected_name()) {
        (Some(name), _) => name.clone(),
        (None, Some(name)) => name,
        (None, None) => String::new(),
    };
    let start = 2 + state.width() + gap.len();
    let name = |room: usize| match phase {
        Phase::Disconnected if app.blocked.is_some() => Span::from(fit("internet blocked", room)),
        Phase::Disconnected => match room {
            30.. => Span::from("normal internet, not protected").dim(),
            _ => Span::from(fit("not protected", room)).dim(),
        },
        _ => Span::from(fit(&name, room)).bold(),
    };
    let route = route_name(config, &app.rulesets);
    let route = vec![
        Span::from("route ").dim(),
        match config.routing.routing_mode {
            RoutingMode::Direct => Span::from(route).yellow(),
            _ => Span::from(fit(&route, ROUTE_WIDTH)),
        },
    ];
    let route_width: usize = route.iter().map(Span::width).sum();
    let tun = tun(app, config);
    let tun_width: usize = tun.iter().map(Span::width).sum();
    let port_width = width_of("Custom port ") + width_of(&port.to_string());

    if is_compact {
        let is_system = place.map_or(app.uses_system_proxy(), |(is_system, _)| is_system);
        let mut first = vec![Span::from("  "), state, Span::from(gap)];
        first.push(name(width.saturating_sub(start + port_width + 4)));
        first.push(Span::from("  "));
        first.extend(port_label(port, is_system, is_open));

        let mut second = vec![Span::from("  ")];
        second.extend(tun);
        second.push(
            " ".repeat(start.saturating_sub(2 + tun_width).max(2))
                .into(),
        );
        second.extend(route);
        let second = Line::from(second);
        let room = width.saturating_sub(second.width() + 4);
        let right = first_that_fits(results(app, phase, "  "), room);
        return vec![Line::from(first), sides(second, right, width - 2)];
    }

    let name_room = width.saturating_sub(start + port_width + route_width + 3 * 3 + 2);
    let wanted = name(usize::MAX).width();
    let right = first_that_fits(results(app, phase, "   "), name_room.saturating_sub(wanted));
    let right = match right.width() {
        0 => results(app, phase, "   ").pop().unwrap_or_default(),
        _ => right,
    };
    let name = name(name_room.saturating_sub(right.width()));
    let indent = " ".repeat(start + name.width() + 3);

    let mut label = vec![Span::from(indent.clone())];
    let is_up = place.is_some_and(|(_, is_up)| is_up);
    if let Some((is_system, is_up)) = place {
        let spans = port_label(port, is_system, is_open).into_iter();
        label.extend(spans.map(|s| if is_up { s.dim() } else { s }));
    }
    let label = Line::from(label);
    let (above, label) = match is_up {
        true => (label, Line::default()),
        false => (Line::default(), label),
    };
    let mut bar = vec![Span::from("  "), state, Span::from(gap), name, "   ".into()];
    bar.push(Span::from("─".repeat(port_width)).dark_gray());
    bar.push(Span::from("   "));
    bar.extend(route);
    // Always centered for "TUN off", so that the word stays in its place
    let mut below = vec![
        Span::from(indent),
        " ".repeat(port_width.saturating_sub(7) / 2).into(),
    ];
    below.extend(tun);
    let switches = match app.mode {
        Mode::Normal => keys(
            &[("S", "system proxy on or off"), ("t", "TUN on or off")],
            width,
        ),
        _ => Line::default(),
    };
    vec![
        above,
        label,
        sides(Line::from(bar), right, width - 2),
        Line::from(below),
        Line::default(),
        switches,
    ]
}

fn first_that_fits(lines: Vec<Line<'static>>, room: usize) -> Line<'static> {
    let mut lines = lines.into_iter();
    lines.find(|l| l.width() <= room).unwrap_or_default()
}

/// What is really running while connected, what will be used otherwise.
fn tun(app: &App, config: &AppConfig) -> Vec<Span<'static>> {
    let is_on = match &app.connection {
        Some(connection) => connection.is_tun(),
        None => config.general.tun_mode,
    };
    let has_stopped = app
        .problem
        .as_ref()
        .is_some_and(|p| p.code == "tun_stopped");
    // While there is a core, only TUN can be what is started again
    let is_restarting = app.connection.is_some() && app.phase() == Phase::Restarting;
    vec![
        Span::from("TUN ").dim(),
        match is_on {
            true if has_stopped || is_restarting => Span::from("stopped").red(),
            true => Span::from("on"),
            false => Span::from("off").dim(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_label_leaves_and_comes_back() {
        let mut motion = Motion::default();
        assert_eq!(
            motion.place(false),
            Some((false, false)),
            "nothing to show first"
        );
        assert_eq!(motion.place(true), Some((false, true)));
        let mut after = |steps: u32| {
            motion.since = Some(Instant::now() - STEP * steps);
            (motion.place(true), motion.is_running())
        };
        assert_eq!(after(1), (None, true));
        assert_eq!(after(2), (Some((true, true)), true));
        assert_eq!(after(3), (Some((true, false)), true));
        assert_eq!(after(4), (Some((true, false)), false));
    }

    #[test]
    fn built_in_routes_have_short_names() {
        let names: Vec<String> = RoutingRuleset::presets().iter().map(ruleset_name).collect();
        assert_eq!(names, ["China", "Iran", "Russia", "Global"]);
    }
}
