use crate::core::session::{Replaced, SessionInfo};
use crate::core::{manager, plan};
use crate::models::app_config::{AppConfig, RoutingMode};
use crate::models::profile::{ConfigType, CoreType, ProfileItem, SortMode};
use crate::models::routing::RoutingRuleset;
use crate::models::subscription::SubItem;
use crate::services::autostart::Autostart;
use crate::services::core_updater::Missing;
use crate::services::monitor::{self, Health, Problem};
use crate::services::speed_test::{self, TestResult};
use crate::services::subscription::{self, Route};
use crate::services::{
    app_logger, autostart, config_parser, core_updater, fallback, ip_check, kill_switch, routing,
    self_update, share_link, storage, system_proxy, traffic, tun,
};
use crate::tui::columns::Column;
use crate::tui::fallback::Panel;
use crate::tui::form::{Form, Target};
use crate::tui::groups::{self, Group};
use crate::tui::header::Motion;
use crate::tui::help::Help;
use crate::tui::log::Log;
use crate::tui::start::Start;
use crate::tui::{input, ui};
use crate::utils::text::{ordinal, printable, truncate};
use crate::utils::{http, paths, process};
use anyhow::{bail, ensure, Context, Result};
use crossterm::event::{self, DisableBracketedPaste, EnableBracketedPaste, Event};
use crossterm::execute;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::Notify;

const TICK: Duration = Duration::from_millis(100);
/// Longer than TUN and a core need to start. Another program may hold the lock for connections.
const FINISH_TIMEOUT: Duration = Duration::from_secs(60);
const LIVENESS_INTERVAL: Duration = Duration::from_secs(3);
const TRAFFIC_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tab {
    Servers,
    Subscriptions,
    Settings,
    Update,
    Help,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    Normal,
    Form,
    Search,
    Rulesets,
    /// The rules of the ruleset selected in `Rulesets`
    Rules,
    Actions,
    /// The panel of `groups` under the list
    Groups,
    /// The panel of `columns` under the list
    Columns,
    /// The panel of `fallback` under the list
    Fallback,
    Log,
    Start,
    /// Title and QR code text
    Qr(String, String),
}

pub enum Status {
    Info(String),
    Error(String),
}

/// Something only `y` does. Any other key cancels it.
pub enum Question {
    DeleteServers(Vec<String>),
    DeleteSub(String),
    DeleteGroup(String),
    DeleteRuleset(String),
    UpdateRuleset(String),
    DeleteRule(usize),
    Reconnect,
    SystemProxy,
    /// Turns the fallback servers on
    UseFallback,
    /// Shows where they are chosen
    ChooseFallback,
}

/// Selected row of a list and the first visible one.
#[derive(Debug, Default, Clone, Copy)]
pub struct Cursor {
    pub selected: usize,
    offset: usize,
}

impl Cursor {
    pub fn step(&mut self, delta: isize, len: usize) {
        if len > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(len as isize) as usize;
        }
    }

    pub fn page(&mut self, delta: isize, len: usize) {
        let last = len.saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(delta).min(last);
    }

    pub fn clamp(&mut self, len: usize) {
        self.selected = self.selected.min(len.saturating_sub(1));
    }

    /// Range of rows to draw so that the selected one is visible.
    pub fn window(&mut self, height: usize, len: usize) -> std::ops::Range<usize> {
        let height = height.max(1);
        self.offset = self
            .offset
            .clamp((self.selected + 1).saturating_sub(height), self.selected)
            .min(len.saturating_sub(height));
        self.offset..(self.offset + height).min(len)
    }
}

/// Row of the subscription tree: a subscription, or one of its servers.
#[derive(Debug, Clone, Copy)]
pub struct TreeRow {
    pub sub: usize,
    pub server: Option<usize>,
    /// Shown servers of the subscription
    pub count: usize,
}

pub const RUNNING_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Component {
    App,
    Xray,
    Geo,
    Singbox,
}

pub const COMPONENTS: [Component; 4] = [
    Component::App,
    Component::Xray,
    Component::Geo,
    Component::Singbox,
];

impl Component {
    pub fn name(self) -> &'static str {
        match self {
            Self::App => "v2rayr",
            Self::Xray => "Xray core",
            Self::Geo => "Geo files (geoip.dat, geosite.dat)",
            Self::Singbox => "sing-box core",
        }
    }

    fn core(self) -> Option<CoreType> {
        match self {
            Self::Xray => Some(CoreType::Xray),
            Self::Singbox => Some(CoreType::Singbox),
            Self::App | Self::Geo => None,
        }
    }

    fn of(core: CoreType) -> Self {
        match core {
            CoreType::Singbox => Self::Singbox,
            _ => Self::Xray,
        }
    }
}

#[derive(Default)]
pub struct ComponentState {
    pub installed: Option<String>,
    pub available: Option<String>,
    /// Set while something is being checked or installed
    pub progress: Option<String>,
}

pub struct Connection {
    pub server_id: Option<String>,
    pub pid: u32,
    pub session: Option<SessionInfo>,
}

impl Connection {
    pub fn is_tun(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.tun)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Phase {
    Connecting,
    Disconnecting,
    Checking,
    Works(u32),
    Untested,
    NoTraffic,
    Offline,
    Restarting,
    Disconnected,
}

#[derive(Default)]
pub struct Traffic {
    totals: Option<((u64, u64), Instant)>,
    /// Upload and download in bytes per second
    pub speed: (u64, u64),
}

impl Traffic {
    fn update(&mut self, new: (u64, u64)) {
        let now = Instant::now();
        self.speed = self.totals.map_or((0, 0), |(old, at)| {
            let seconds = now.duration_since(at).as_secs_f64().max(0.1);
            let speed = |new: u64, old: u64| (new.saturating_sub(old) as f64 / seconds) as u64;
            (speed(new.0, old.0), speed(new.1, old.1))
        });
        self.totals = Some((new, now));
    }
}

/// Something that goes on when the downloads it needs are over.
struct Waiting {
    /// With the reason for each
    components: Vec<(Component, String)>,
    work: Work,
}

enum Work {
    Connect(ProfileItem, Option<Replaced>),
    /// Tests these servers. The time is that of `connect_fastest`
    Test(Vec<String>, Option<Option<i64>>),
}

/// Work that must not overlap: it changes the running core.
enum Action {
    /// With the 1st server, if this one goes on standing in for it
    Connect(ProfileItem, Option<Replaced>),
    Disconnect,
}

enum Msg {
    Connected(ProfileItem, Result<manager::Session>),
    Disconnected(Result<(bool, Option<String>)>),
    Alive(Alive),
    Traffic(u64, (u64, u64)),
    Latency(String, TestResult),
    LatencyDone,
    Measuring(String),
    MeasuringDone(Result<()>),
    Installed(Component, Option<String>),
    Available(Component, Result<String>),
    Progress(Component, String),
    InstallDone(Component, Result<String>),
    SubUpdated(String, Result<subscription::Update>),
    SubsDone,
    RulesetUpdated(Result<routing::Import>),
    Notice(Result<String>),
}

#[derive(PartialEq)]
struct Alive {
    running: Option<(CoreType, u32)>,
    health: Option<Health>,
    problem: Option<Problem>,
    monitored: bool,
    restarting: Option<&'static str>,
    blocked: Option<&'static str>,
}

impl Alive {
    fn look() -> Self {
        let running = manager::get_running_core();
        let session = running.and_then(|_| SessionInfo::load());
        Self {
            running,
            health: Health::load(),
            problem: Problem::load(),
            monitored: monitor::is_running(),
            restarting: monitor::restarting(running.is_some(), session.as_ref()),
            blocked: manager::blocked(),
        }
    }
}

pub struct App {
    pub tab: Tab,
    pub mode: Mode,
    pub should_quit: bool,
    pub force_quit: bool,
    pub config: AppConfig,
    /// State of the list files when they were read
    loaded: [Option<SystemTime>; 4],
    pub autostart: Autostart,
    pub servers: Vec<ProfileItem>,
    server_index: HashMap<String, usize>,
    pub subscriptions: Vec<SubItem>,
    pub sub_tree: Vec<TreeRow>,
    expanded_subs: HashSet<String>,
    /// Rows of the server list as indices into `servers`
    pub visible: Vec<usize>,
    /// Own groups first, then the subscriptions
    pub groups: Vec<Group>,
    /// The one that is shown, or all servers
    pub group_id: Option<String>,
    pub group_panel: groups::Panel,
    pub column_cursor: Cursor,
    /// Where the panel of the columns was opened
    pub columns_from: Tab,
    pub fallback_panel: Panel,
    pub marked: HashSet<String>,
    pub search: String,
    pub sort: SortMode,
    pub server_cursor: Cursor,
    pub sub_cursor: Cursor,
    pub settings_cursor: Cursor,
    pub settings_search: String,
    pub open_groups: HashSet<&'static str>,
    pub action_search: String,
    pub action_cursor: Cursor,
    pub component_cursor: Cursor,
    pub ruleset_cursor: Cursor,
    pub rule_cursor: Cursor,
    pub rulesets: Vec<RoutingRuleset>,
    /// Rules of the active ruleset changed since the connection started
    pub rules_changed: bool,
    pub form: Option<Form>,
    /// Saving the form may ask for a password
    form_needs_terminal: bool,
    pub status: Option<Status>,
    status_expires: Option<Instant>,
    pub question: Option<(Question, String)>,
    pub connection: Option<Connection>,
    /// The latest connection, also after it ended
    last_session: Option<SessionInfo>,
    /// What the connection monitor found last
    pub health: Option<Health>,
    pub problem: Option<Problem>,
    monitored: bool,
    /// What stopped and is being started again
    pub restarting: Option<&'static str>,
    /// What the kill switch blocks right now
    pub blocked: Option<&'static str>,
    queued: Option<Action>,
    /// Name of the server while connecting, empty while disconnecting
    pub busy: Option<String>,
    pub traffic: Traffic,
    /// Traffic by server id, saved by the monitor
    pub usage: HashMap<String, traffic::Usage>,
    usage_version: Option<SystemTime>,
    pub motion: Motion,
    /// Small windows leave out empty lines
    pub is_compact: bool,
    /// Increased to stop the traffic thread of an earlier connection
    traffic_generation: Arc<AtomicU64>,
    /// Test results that are not a number: running, timeout, or an error
    pub test_notes: HashMap<String, String>,
    /// Servers whose port answered, for those without a real delay
    pub port_pings: HashMap<String, u32>,
    testing: Option<Vec<(String, TestResult)>>,
    /// Whether the running test uses the servers, not only their ports
    testing_real: bool,
    testing_total: usize,
    /// Whether download speeds are being measured
    measuring: bool,
    /// Ends the running test
    stop_test: Arc<Notify>,
    /// The last test that started cores
    test_thread: Option<JoinHandle<()>>,
    /// Connect to the best server once the running test is done, unless another program
    /// started a connection since this time
    connect_fastest: Option<Option<i64>>,
    pub components: [ComponentState; 4],
    /// The first one runs, the others wait. The flag takes the newest release
    installs: VecDeque<(Component, bool)>,
    waiting: Vec<Waiting>,
    updating_subs: bool,
    sub_attempts: HashMap<String, Instant>,
    pub log: Log,
    pub show_log: bool,
    pub log_fits: bool,
    pub start: Start,
    pub help: Help,
    last_log_read: Option<Instant>,
    dirty: bool,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
}

pub async fn run() -> Result<()> {
    let mut app = App::new()?;
    app.start_background_work();

    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    let result = tokio::select! {
        // First, so that the signal is watched before any test core runs
        biased;
        _ = process::end_requested() => None,
        result = event_loop(&mut app, &mut terminal) => Some(result),
    };
    app.end_test();
    // From here on the terminal may be gone
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    let restored = ratatui::try_restore().and_then(|_| terminal.show_cursor());
    if !matches!(result, Some(Ok(()))) {
        app.finish_work().await;
    }
    if let Some(name) = app.connected_name() {
        let _ = writeln!(
            std::io::stdout(),
            "Still connected to {}. Stop it with: v2rayr disconnect",
            name
        );
    } else if let Some(blocked) = app.blocked {
        let _ = writeln!(
            std::io::stdout(),
            "{}. Turn it off with: v2rayr disconnect",
            blocked
        );
    }
    match result {
        Some(result) if restored.is_ok() => result,
        // Returning would wait for the thread that reads the keys, which may never end
        _ => std::process::exit(130),
    }
}

async fn event_loop(app: &mut App, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
    // Stopping halfway through a connect or disconnect would leave parts of it behind
    while !app.should_quit || (app.is_working() && !app.force_quit) {
        if app.dirty {
            app.dirty = false;
            terminal.draw(|frame| ui::draw(frame, app))?;
        }
        let events = next_events().await?;
        app.dirty |= !events.is_empty();
        input::handle_events(app, events);
        app.tick();
        if std::mem::take(&mut app.form_needs_terminal) {
            app.dirty = true;
            outside_tui(terminal, || app.write_form())?;
        }
        if let Some(action) = app.next_action() {
            if app.needs_password(&action) {
                app.dirty = true;
                if let Err(e) = outside_tui(terminal, tun::ensure_authorized)? {
                    app.error(format!("{:#}", e));
                    continue;
                }
            }
            app.start_action(action);
        }
    }
    Ok(())
}

/// sudo has to talk to the user, so the TUI steps aside for a moment.
fn outside_tui<T>(terminal: &mut ratatui::DefaultTerminal, work: impl FnOnce() -> T) -> Result<T> {
    ratatui::try_restore()?;
    let result = work();
    *terminal = ratatui::try_init()?;
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    terminal.clear()?;
    Ok(result)
}

/// Reads on a thread of its own, because without a terminal that neither ends nor fails.
async fn next_events() -> Result<Vec<Event>> {
    let mut events = tokio::task::spawn_blocking(read_burst);
    loop {
        match tokio::time::timeout(Duration::from_secs(1), &mut events).await {
            Ok(events) => return events?,
            // Not every closed window comes with a signal. A long paste takes that time too
            Err(_) => ensure!(
                std::io::stdin().is_terminal() || std::io::stdout().is_terminal(),
                "The terminal was closed"
            ),
        }
    }
}

/// Everything typed since the last draw, so key repeat and pasted text cost one redraw.
/// Empty when nothing is typed for a tick.
fn read_burst() -> Result<Vec<Event>> {
    let mut events = Vec::new();
    let mut wait = TICK;
    while event::poll(wait)? {
        events.push(event::read()?);
        // The rest of a long paste may still be on its way
        wait = match input::typed_paste(&events) {
            Some(_) => Duration::from_millis(30),
            None => Duration::ZERO,
        };
    }
    Ok(events)
}

/// Runs a future on the calling (background) thread.
fn block_on<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(future);
    // Dropping it would wait for names that are still being looked up
    runtime.shutdown_background();
    result
}

async fn until_stopped(stop: &Notify, work: impl Future<Output = Result<()>>) -> Result<()> {
    tokio::select! {
        result = work => result,
        _ = stop.notified() => Ok(()),
    }
}

/// Also ends the test when a bug ends the app.
impl Drop for App {
    fn drop(&mut self) {
        self.end_test();
    }
}

impl App {
    pub fn new() -> Result<Self> {
        let mut app = Self::empty(storage::load_config()?);
        app.reload()?;
        app.select_active();
        if app.servers.is_empty() && app.subscriptions.is_empty() {
            app.mode = Mode::Start;
        }
        Ok(app)
    }

    /// Without the stored lists.
    pub fn empty(config: AppConfig) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            autostart: Autostart::Off,
            form_needs_terminal: false,
            tab: Tab::Servers,
            mode: Mode::Normal,
            should_quit: false,
            force_quit: false,
            config,
            loaded: Default::default(),
            servers: Vec::new(),
            server_index: HashMap::new(),
            subscriptions: Vec::new(),
            sub_tree: Vec::new(),
            expanded_subs: HashSet::new(),
            visible: Vec::new(),
            groups: Vec::new(),
            group_id: None,
            group_panel: Default::default(),
            column_cursor: Cursor::default(),
            columns_from: Tab::Servers,
            fallback_panel: Panel::default(),
            marked: HashSet::new(),
            search: String::new(),
            sort: SortMode::Latency,
            server_cursor: Cursor::default(),
            sub_cursor: Cursor::default(),
            settings_cursor: Cursor::default(),
            settings_search: String::new(),
            open_groups: HashSet::new(),
            action_search: String::new(),
            action_cursor: Cursor::default(),
            component_cursor: Cursor::default(),
            ruleset_cursor: Cursor::default(),
            rule_cursor: Cursor::default(),
            rulesets: Vec::new(),
            rules_changed: false,
            form: None,
            status: None,
            status_expires: None,
            question: None,
            connection: None,
            last_session: None,
            health: None,
            problem: None,
            monitored: false,
            restarting: None,
            blocked: None,
            queued: None,
            busy: None,
            traffic: Traffic::default(),
            usage: HashMap::new(),
            usage_version: None,
            motion: Motion::default(),
            is_compact: false,
            traffic_generation: Arc::default(),
            test_notes: HashMap::new(),
            port_pings: HashMap::new(),
            testing: None,
            testing_real: false,
            testing_total: 0,
            measuring: false,
            stop_test: Arc::default(),
            test_thread: None,
            connect_fastest: None,
            components: Default::default(),
            installs: VecDeque::new(),
            waiting: Vec::new(),
            updating_subs: false,
            sub_attempts: HashMap::new(),
            log: Log::default(),
            show_log: false,
            log_fits: true,
            start: Start::default(),
            help: Help::default(),
            last_log_read: None,
            dirty: true,
            tx,
            rx,
        }
    }

    fn start_background_work(&mut self) {
        if let Some((core, pid)) = self.remember(Alive::look()) {
            self.attach(self.config.general.active_server_id.clone(), core, pid);
        }
        self.detect_all();
        self.spawn(|_| manager::cleanup_after_crash());
        self.spawn(|tx| loop {
            monitor::mark_watched();
            std::thread::sleep(LIVENESS_INTERVAL);
            if tx.send(Msg::Alive(Alive::look())).is_err() {
                break;
            }
        });
    }

    fn spawn(&self, work: impl FnOnce(mpsc::Sender<Msg>) + Send + 'static) -> JoinHandle<()> {
        let tx = self.tx.clone();
        std::thread::spawn(move || work(tx))
    }

    // --- Status line ---

    pub fn info(&mut self, message: impl Into<String>) {
        self.status = Some(Status::Info(message.into()));
        self.status_expires = None;
        self.dirty = true;
    }

    /// Shows a message that disappears by itself.
    pub fn notify(&mut self, message: impl Into<String>) {
        self.info(message);
        self.status_expires = Some(Instant::now() + Duration::from_secs(5));
    }

    pub fn error(&mut self, message: impl Into<String>) {
        let message = message.into();
        app_logger::error("error", &message);
        self.status = Some(Status::Error(message));
        self.status_expires = None;
        self.dirty = true;
    }

    /// Reports a failure, or returns the value.
    pub fn check<T>(&mut self, result: Result<T>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(e) => {
                self.error(format!("{:#}", e));
                None
            }
        }
    }

    pub fn ask(&mut self, question: Question, text: impl Into<String>) {
        self.question = Some((question, text.into()));
        self.dirty = true;
    }

    pub fn answer(&mut self, yes: bool) {
        let Some((question, _)) = self.question.take() else {
            return;
        };
        if !yes {
            let text = match question {
                Question::Reconnect => "Saved. Used from the next connection on",
                Question::SystemProxy => "The system proxy stays off. S turns it on",
                Question::UseFallback => "Nothing was changed",
                Question::ChooseFallback => "F in the server list chooses them",
                _ => "Nothing was deleted",
            };
            return self.notify(text);
        }
        match question {
            Question::DeleteServers(ids) => self.delete_servers(&ids),
            Question::DeleteSub(id) => self.delete_sub(&id),
            Question::DeleteGroup(id) => self.delete_group(&id),
            Question::DeleteRuleset(id) => self.delete_ruleset(&id),
            Question::UpdateRuleset(id) => self.update_ruleset(id),
            Question::DeleteRule(index) => self.delete_rule(index),
            Question::Reconnect => self.reconnect("Settings changed"),
            Question::SystemProxy => self.toggle_system_proxy(),
            Question::UseFallback => self.use_fallback(),
            Question::ChooseFallback => self.choose_fallback(),
        }
    }

    pub fn dismiss(&mut self) {
        self.settings_search.clear();
        self.help.search.clear();
        if !self.search.is_empty() && self.status.is_none() && self.marked.is_empty() {
            self.search.clear();
            self.update_visible();
        }
        self.status = None;
        self.marked.clear();
    }

    // --- Data ---

    pub fn reload(&mut self) -> Result<()> {
        let server_id = |app: &Self, i: usize| app.servers.get(i).map(|s| s.id.clone());
        let row_id = |app: &Self, row: &TreeRow| {
            let sub = app.subscriptions.get(row.sub).map(|s| s.id.clone());
            (sub, row.server.and_then(|i| server_id(app, i)))
        };
        let selected = self.visible.get(self.server_cursor.selected);
        let selected = selected.map(|i| server_id(self, *i));
        let selected_row = self.sub_tree.get(self.sub_cursor.selected);
        let selected_row = selected_row.map(|row| row_id(self, row));

        self.loaded = list_versions();
        self.servers = storage::load_servers()?;
        self.subscriptions = storage::load_subscriptions()?;
        self.config = storage::load_config()?;
        self.autostart = autostart::state();
        self.load_usage();
        self.rulesets = storage::load_routing_rulesets()?;
        self.server_index = (0..self.servers.len())
            .map(|i| (self.servers[i].id.clone(), i))
            .collect();
        self.marked.retain(|id| self.server_index.contains_key(id));
        self.groups = groups::load(self);
        if self.group().is_none() {
            self.group_id = None;
        }
        self.update_visible();
        self.update_tree();
        // The rows may have moved
        let is_selected = |i: &usize| Some(server_id(self, *i)) == selected;
        if let Some(row) = self.visible.iter().position(is_selected) {
            self.server_cursor.selected = row;
        }
        let is_selected = |row: &TreeRow| Some(row_id(self, row)) == selected_row;
        if let Some(row) = self.sub_tree.iter().position(is_selected) {
            self.sub_cursor.selected = row;
        }
        Ok(())
    }

    /// Shows what the monitor or another program changed, unless the user is in the middle
    /// of something.
    fn reload_changes(&mut self) {
        let idle = self.mode == Mode::Normal && self.testing.is_none();
        if idle && self.loaded != list_versions() {
            self.dirty = true;
            self.reload_or_report();
        }
    }

    fn load_usage(&mut self) {
        let version = modified(paths::traffic_file());
        if self.usage_version != version {
            self.usage_version = version;
            self.usage = traffic::by_server();
            self.dirty = true;
        }
    }

    pub fn reload_or_report(&mut self) {
        let result = self.reload();
        self.check(result);
    }

    pub fn refresh(&mut self) {
        if self
            .reload()
            .map_err(|e| self.error(format!("{:#}", e)))
            .is_ok()
        {
            self.notify("Refreshed");
        }
    }

    pub fn server(&self, id: &str) -> Option<&ProfileItem> {
        self.server_index.get(id).map(|i| &self.servers[*i])
    }

    pub fn update_visible(&mut self) {
        let query = self.search.to_lowercase();
        let servers = &self.servers;
        let mut visible: Vec<usize> = (0..servers.len())
            .filter(|&i| {
                let s = &servers[i];
                if s.config_type == ConfigType::Group || !self.is_in_group(s) {
                    return false;
                }
                query.is_empty()
                    || s.remarks.to_lowercase().contains(&query)
                    || s.address.to_lowercase().contains(&query)
                    || s.config_type.to_string().contains(&query)
                    || s.network.to_string().contains(&query)
            })
            .collect();
        visible.sort_by(|&a, &b| self.sort.compare(&servers[a], &servers[b]));
        self.visible = visible;
        self.server_cursor.clamp(self.visible.len());
    }

    pub fn update_tree(&mut self) {
        let mut members: HashMap<&str, Vec<usize>> = HashMap::new();
        let shown = self.servers.iter().enumerate();
        for (i, server) in shown.filter(|(_, s)| self.is_in_group(s)) {
            if let Some(sub) = &server.subscription_id {
                members.entry(sub).or_default().push(i);
            }
        }
        self.sub_tree.clear();
        for (sub, item) in self.subscriptions.iter().enumerate() {
            let servers = members.remove(item.id.as_str()).unwrap_or_default();
            let is_chosen = self.group_id.as_ref().is_none_or(|id| *id == item.id);
            if servers.is_empty() && !is_chosen {
                continue;
            }
            let count = servers.len();
            self.sub_tree.push(TreeRow {
                sub,
                server: None,
                count,
            });
            if self.expanded_subs.contains(&item.id) {
                self.sub_tree.extend(servers.into_iter().map(|i| TreeRow {
                    sub,
                    server: Some(i),
                    count,
                }));
            }
        }
        self.sub_cursor.clamp(self.sub_tree.len());
    }

    pub fn select_active(&mut self) {
        let active = self.config.general.active_server_id.as_deref();
        let is_active = |i: &usize| Some(self.servers[*i].id.as_str()) == active;
        if let Some(row) = self.visible.iter().position(is_active) {
            self.server_cursor.selected = row;
        }
    }

    /// Returns whether that changed anything.
    pub fn modify_config_or_fail(
        &mut self,
        change: impl FnOnce(&mut AppConfig) -> Result<()>,
    ) -> Result<bool> {
        let (old, new) = storage::modify_config(|config| {
            let old = config.clone();
            change(config)?;
            config.validate()?;
            Ok((old, config.clone()))
        })?;
        self.config = new;
        Ok(serde_json::to_value(old)? != serde_json::to_value(&self.config)?)
    }

    pub fn modify_config(&mut self, change: impl FnOnce(&mut AppConfig)) -> bool {
        let result = self.modify_config_or_fail(|config| {
            change(config);
            Ok(())
        });
        self.check(result).is_some()
    }

    // --- Navigation ---

    pub fn switch_tab(&mut self, forward: bool) {
        let tabs = [
            Tab::Servers,
            Tab::Subscriptions,
            Tab::Settings,
            Tab::Update,
            Tab::Help,
        ];
        let current = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
        let step = if forward { 1 } else { tabs.len() - 1 };
        self.tab = tabs[(current + step) % tabs.len()];
        if self.tab == Tab::Update {
            // Another window or the monitor may have installed something
            self.detect_all();
        }
    }

    fn cursor(&mut self) -> (&mut Cursor, usize) {
        match self.tab {
            Tab::Servers => (&mut self.server_cursor, self.visible.len()),
            Tab::Subscriptions => (&mut self.sub_cursor, self.sub_tree.len()),
            Tab::Settings => {
                let count = self.setting_rows().len();
                (&mut self.settings_cursor, count)
            }
            Tab::Update => (&mut self.component_cursor, COMPONENTS.len()),
            Tab::Help => {
                let count = self.help.row_count();
                (&mut self.help.cursor, count)
            }
        }
    }

    pub fn move_cursor(&mut self, delta: isize) {
        let (cursor, len) = self.cursor();
        cursor.step(delta, len);
    }

    pub fn page_cursor(&mut self, delta: isize) {
        let (cursor, len) = self.cursor();
        cursor.page(delta, len);
    }

    pub fn toggle_log(&mut self) {
        match self.log_fits {
            true => self.show_log = !self.show_log,
            false => self.mode = Mode::Log,
        }
    }

    pub fn open_actions(&mut self) {
        self.action_search.clear();
        self.action_cursor = Cursor::default();
        self.mode = Mode::Actions;
    }

    pub fn search_text(&mut self) -> &mut String {
        match self.tab {
            Tab::Settings => &mut self.settings_search,
            Tab::Help => &mut self.help.search,
            _ => &mut self.search,
        }
    }

    pub fn search_changed(&mut self) {
        match self.tab {
            Tab::Settings => self.settings_cursor = Cursor::default(),
            Tab::Help => self.help.cursor = Cursor::default(),
            _ => self.update_visible(),
        }
    }

    // --- Selection ---

    pub fn selected_server(&self) -> Option<&ProfileItem> {
        let index = match self.tab {
            Tab::Servers => *self.visible.get(self.server_cursor.selected)?,
            Tab::Subscriptions => self.sub_tree.get(self.sub_cursor.selected)?.server?,
            _ => return None,
        };
        self.servers.get(index)
    }

    pub fn selected_sub(&self) -> Option<&SubItem> {
        let row = self.sub_tree.get(self.sub_cursor.selected)?;
        self.subscriptions.get(row.sub)
    }

    /// The marked servers, or else the selected one.
    pub fn chosen_servers(&self) -> Vec<ProfileItem> {
        if self.tab == Tab::Servers && !self.marked.is_empty() {
            let is_marked = |s: &&ProfileItem| self.marked.contains(&s.id);
            return self.servers.iter().filter(is_marked).cloned().collect();
        }
        self.selected_server().cloned().into_iter().collect()
    }

    pub fn cycle_sort(&mut self) {
        self.sort = self.sort.next();
        self.update_visible();
    }

    /// Makes the order on screen the stored one, for all servers.
    pub fn keep_order(&mut self) {
        let sort = self.sort;
        if sort == SortMode::Default {
            self.notify("Choose an order with s first");
            return;
        }
        let result = storage::modify_servers(|servers| {
            servers.sort_by(|a, b| sort.compare(a, b));
            Ok(())
        });
        if self.check(result).is_some() {
            self.sort = SortMode::Default;
            self.reload_or_report();
            self.notify("Order saved, the servers have new numbers");
        }
    }

    pub fn toggle_mark(&mut self) {
        if let Some(id) = self.selected_server().map(|s| s.id.clone()) {
            if !self.marked.remove(&id) {
                self.marked.insert(id);
            }
            self.move_cursor(1);
        }
    }

    pub fn mark_all_visible(&mut self) {
        let ids = self.visible.iter().map(|&i| self.servers[i].id.clone());
        self.marked.extend(ids);
    }

    pub fn toggle_expanded(&mut self) {
        let is_sub = |row: &TreeRow| row.server.is_none();
        if !self
            .sub_tree
            .get(self.sub_cursor.selected)
            .is_some_and(is_sub)
        {
            return;
        }
        if let Some(id) = self.selected_sub().map(|s| s.id.clone()) {
            if !self.expanded_subs.remove(&id) {
                self.expanded_subs.insert(id);
            }
            self.update_tree();
        }
    }

    pub fn collapse(&mut self) {
        let Some(row) = self.sub_tree.get(self.sub_cursor.selected).copied() else {
            return;
        };
        self.expanded_subs.remove(&self.subscriptions[row.sub].id);
        self.update_tree();
        let position = self.sub_tree.iter().position(|r| r.sub == row.sub);
        self.sub_cursor.selected = position.unwrap_or(0);
    }

    pub fn is_expanded(&self, sub_id: &str) -> bool {
        self.expanded_subs.contains(sub_id)
    }

    // --- Connection ---

    pub fn connect_selected(&mut self) {
        match self.selected_server().cloned() {
            Some(server) => {
                self.connect_to(server);
            }
            None => self.error("No server selected"),
        }
    }

    /// Takes back a connection that waits for a test or a download. Returns whether one did.
    fn forget_choices(&mut self) -> bool {
        let mut found = self.connect_fastest.take().is_some();
        for waiting in &mut self.waiting {
            if let Work::Test(_, fastest) = &mut waiting.work {
                found |= fastest.take().is_some();
            }
        }
        let is_connect = |w: &Waiting| matches!(w.work, Work::Connect(..));
        if self.waiting.iter().any(is_connect) {
            self.waiting.retain(|w| !is_connect(w));
            self.busy = None;
            found = true;
        }
        found
    }

    pub fn connect_to(&mut self, server: ProfileItem) {
        self.connect_as(server, None);
    }

    fn connect_as(&mut self, server: ProfileItem, instead_of: Option<Replaced>) {
        // The latest choice counts, not that of a test still running
        self.forget_choices();
        self.status = None;
        self.queued = Some(Action::Connect(server, instead_of));
    }

    fn started_at(&self) -> Option<i64> {
        SessionInfo::load().map(|s| s.started_at)
    }

    pub fn connected_name(&self) -> Option<String> {
        let connection = self.connection.as_ref()?;
        let server = connection.server_id.as_ref().and_then(|id| self.server(id));
        let name = server.map(|s| match s.config_type {
            ConfigType::Group => format!("fastest of {}", s.label()),
            _ => s.label(),
        });
        let name = name.or_else(|| Some(connection.session.as_ref()?.server.clone()));
        Some(printable(&name.unwrap_or_else(|| "a server".to_string())))
    }

    pub fn is_connected_to(&self, server: &ProfileItem) -> bool {
        let id = self.connection.as_ref().and_then(|c| c.server_id.as_ref());
        id == Some(&server.id)
    }

    pub fn phase(&self) -> Phase {
        let can_check = |c: &Connection| c.session.as_ref().is_none_or(|s| s.can_check);
        match (&self.busy, &self.connection, &self.health) {
            (Some(name), _, _) if name.is_empty() => Phase::Disconnecting,
            (Some(_), _, _) => Phase::Connecting,
            (None, None, _) if self.monitored => Phase::Restarting,
            (None, Some(_), _) if self.restarting.is_some() => Phase::Restarting,
            (None, None, _) => Phase::Disconnected,
            (None, Some(c), _) if !can_check(c) => Phase::Untested,
            (None, Some(_), None) if self.monitored => Phase::Checking,
            (None, Some(_), None) => Phase::Untested,
            (None, Some(_), Some(health)) => match health.delay_ms {
                Some(ms) => Phase::Works(ms),
                None if health.offline => Phase::Offline,
                None => Phase::NoTraffic,
            },
        }
    }

    pub fn is_outdated(&self) -> bool {
        let session = self.connection.as_ref().and_then(|c| c.session.as_ref());
        session.is_some_and(|s| s.is_outdated(&self.config, &self.rulesets))
            || self.is_fallback_unknown()
    }

    /// Whether other devices can use the running connection.
    pub fn is_open_to_network(&self) -> bool {
        let session = self.connection.as_ref().and_then(|c| c.session.as_ref());
        session.is_some_and(|s| s.lan_port.is_some() || s.open_to_lan)
    }

    pub fn is_panel_open(&self) -> bool {
        matches!(self.mode, Mode::Groups | Mode::Columns | Mode::Fallback)
    }

    pub fn has_last_server(&self) -> bool {
        let id = self.config.general.active_server_id.as_deref();
        id.is_some_and(|id| {
            self.server(id).is_some()
                || subscription::replacement(id, &self.config, &self.servers).is_some()
        })
    }

    pub fn route_text(&self, config: &AppConfig) -> String {
        let active = &config.routing.active_ruleset;
        let ruleset = self.rulesets.iter().find(|r| r.id == *active);
        match (config.routing.routing_mode, ruleset) {
            (RoutingMode::Global, _) => "Everything goes through the server".to_string(),
            (RoutingMode::Direct, _) => "Nothing goes through the server".to_string(),
            (RoutingMode::Rule, None) => "Rules: none".to_string(),
            (RoutingMode::Rule, Some(ruleset)) => {
                match RoutingRuleset::presets().iter().position(|p| p == ruleset) {
                    Some(0) => "Chinese sites go direct".to_string(),
                    Some(1) => "Iranian sites go direct".to_string(),
                    Some(2) => "Russian sites go direct".to_string(),
                    Some(_) => "Everything goes through the server".to_string(),
                    None => format!("Rules: {}", truncate(&printable(&ruleset.remarks), 24)),
                }
            }
        }
    }

    /// Tests the marked servers, or all shown ones, and connects to the fastest. In an own
    /// group the core does that, and goes on doing it.
    pub fn connect_fastest(&mut self) {
        let is_plain = self.tab == Tab::Servers && self.marked.is_empty();
        let group = self.group_id.as_deref().filter(|_| is_plain);
        let group = group.and_then(|id| self.server(id)).cloned();
        if let Some(group) = group.filter(|_| self.search.is_empty()) {
            let in_use = self.is_connected_to(&group) && !self.is_outdated();
            match (in_use, self.phase()) {
                (false, _) => return self.connect_to(group),
                (true, Phase::Works(_)) => {
                    let name = truncate(&group.label(), 40);
                    return self.notify(format!("Already uses the fastest of '{}'", name));
                }
                // Another look at all of them
                (true, _) => {}
            }
        }
        let marked = self.tab == Tab::Servers && !self.marked.is_empty();
        self.begin_test(!marked, true, Some(self.started_at()));
    }

    pub fn disconnect(&mut self) {
        let was_waiting = self.forget_choices();
        let is_idle = self.connection.is_none() && !self.monitored && self.blocked.is_none();
        if is_idle && !self.is_working() {
            match was_waiting {
                true => self.notify("Cancelled, nothing will be connected"),
                false => self.error("Not connected"),
            }
            return;
        }
        self.queued = Some(Action::Disconnect);
    }

    /// Applies changed settings to the running connection.
    pub fn reconnect(&mut self, reason: &str) {
        let id = self.connection.as_ref().and_then(|c| c.server_id.clone());
        let mut message = format!("{} — reconnecting...", reason);
        let server = id.and_then(|id| {
            let replace = || subscription::replacement(&id, &self.config, &self.servers);
            self.server(&id).cloned().or_else(|| {
                let (server, change) = replace()?;
                message = change.clone();
                self.spawn(move |_| monitor::notify("Server replaced", &change));
                Some(server.clone())
            })
        });
        match server {
            Some(server) => {
                // The 1st one may still be down, so its stand-in stays
                let general = &self.config.general;
                let instead_of = self.stood_in_for();
                let instead_of =
                    instead_of.and_then(|_| fallback::replaced(general, &self.servers, &server));
                self.connect_as(server, instead_of);
                self.notify(message);
            }
            None => self.notify(reason),
        }
    }

    fn is_working(&self) -> bool {
        self.busy.is_some() || self.queued.is_some()
    }

    /// Ends what `is_working` once there is no terminal any more. Nobody can type a password
    /// or see the result of a test, so only what needs neither goes on.
    async fn finish_work(&mut self) {
        let started = Instant::now();
        while self.is_working() && started.elapsed() < FINISH_TIMEOUT {
            self.forget_choices();
            self.waiting.clear();
            self.tick();
            match self.next_action().filter(|a| !self.needs_password(a)) {
                Some(action) => self.start_action(action),
                None => tokio::time::sleep(TICK).await,
            }
        }
    }

    fn next_action(&mut self) -> Option<Action> {
        if self.busy.is_some() {
            return None;
        }
        self.queued.take()
    }

    fn needs_password(&self, action: &Action) -> bool {
        let wants_tun = matches!(action, Action::Connect(..)) && self.config.general.tun_mode;
        let keeps_tun = || match action {
            Action::Connect(server, _) => manager::keeps_tun(server, &self.config),
            Action::Disconnect => false,
        };
        let has_tun = tun::is_running() || kill_switch::is_on();
        (wants_tun || has_tun) && tun::needs_password() && !keeps_tun()
    }

    fn start_action(&mut self, action: Action) {
        self.busy = Some(match &action {
            Action::Connect(server, _) if server.config_type == ConfigType::Group => {
                format!("fastest of {}", printable(&server.label()))
            }
            Action::Connect(server, _) => printable(&server.label()),
            Action::Disconnect => String::new(),
        });
        self.dirty = true;
        match action {
            Action::Connect(server, instead_of) => {
                let absent = core_updater::absent_cores(&self.config);
                let missing = core_updater::missing_for_connection(
                    &absent,
                    &server,
                    &self.servers,
                    &self.subscriptions,
                    &self.config,
                    // Connecting reports what is wrong with the route
                    plan::active_route(&self.config).ok().as_ref(),
                );
                match missing.is_empty() {
                    true => self.connect_now(server, instead_of),
                    false => self.wait_for(&missing, Work::Connect(server, instead_of)),
                }
            }
            Action::Disconnect => {
                self.spawn(|tx| {
                    let _ = tx.send(Msg::Disconnected(manager::disconnect()));
                });
            }
        }
    }

    fn connect_now(&mut self, server: ProfileItem, instead_of: Option<Replaced>) {
        let config = self.config.clone();
        self.spawn(move |tx| {
            let result = manager::connect(&server, &config, instead_of);
            let _ = tx.send(Msg::Connected(server, result));
        });
    }

    fn attach(&mut self, server_id: Option<String>, core: CoreType, pid: u32) {
        let session = SessionInfo::load();
        let used = session.as_ref().map(|s| s.server_id.clone());
        let port = session.as_ref().and_then(|s| s.stats_port);
        self.last_session = session.clone();
        self.connection = Some(Connection {
            server_id: used.filter(|id| !id.is_empty()).or(server_id),
            pid,
            session,
        });
        self.traffic = Traffic::default();
        let generation = self.traffic_generation.fetch_add(1, Ordering::Relaxed) + 1;
        let current = self.traffic_generation.clone();
        let Some(port) = port else { return };
        self.spawn(move |tx| {
            let _ = block_on(async {
                let client = http::client(None)?
                    .no_proxy()
                    .timeout(TRAFFIC_INTERVAL)
                    .build()?;
                while current.load(Ordering::Relaxed) == generation {
                    if let Ok(totals) = traffic::totals(&client, core, port).await {
                        tx.send(Msg::Traffic(generation, totals))
                            .context("The app is gone")?;
                    }
                    tokio::time::sleep(TRAFFIC_INTERVAL).await;
                }
                Ok(())
            });
        });
    }

    fn detach(&mut self) {
        self.connection = None;
        self.health = None;
        self.traffic = Traffic::default();
        self.traffic_generation.fetch_add(1, Ordering::Relaxed);
    }

    /// Whether the monitor is changing the server of this connection at the moment.
    fn is_moving(&self) -> bool {
        let session = self.connection.as_ref().and_then(|c| c.session.as_ref());
        session.zip(SessionInfo::load()).is_some_and(|(old, new)| {
            old.started_at == new.started_at && old.server_id != new.server_id
        })
    }

    /// Returns the core that runs.
    fn remember(&mut self, now: Alive) -> Option<(CoreType, u32)> {
        // A core that makes room for the one of another server did not crash
        let restarting = now.restarting.filter(|_| !self.is_moving());
        self.dirty |= self.health != now.health
            || self.problem != now.problem
            || self.monitored != now.monitored
            || self.restarting != restarting
            || self.blocked != now.blocked;
        self.health = now.health;
        self.problem = now.problem;
        self.monitored = now.monitored;
        self.restarting = restarting;
        self.blocked = now.blocked;
        now.running
    }

    fn handle_alive(&mut self, now: Alive) {
        let was_restarting = self.phase() == Phase::Restarting;
        let running = self.remember(now);
        let works = self.health.as_ref().is_some_and(|h| h.delay_ms.is_some());
        let id = self.connection.as_ref().and_then(|c| c.server_id.as_ref());
        if let Some(id) = id.filter(|_| works) {
            // A test that failed earlier is out of date
            self.dirty |= self.test_notes.remove(id).is_some();
        }
        if self.busy.is_some() {
            return;
        }
        match (running, &self.connection) {
            (Some((_, pid)), Some(connection)) if connection.pid == pid => {}
            (Some((core, pid)), _) => {
                self.reload_or_report();
                let old = self.last_session.take();
                self.attach(self.config.general.active_server_id.clone(), core, pid);
                let message = match (&old, &self.last_session) {
                    // The monitor did it
                    (Some(old), Some(new)) if old.started_at == new.started_at => {
                        let name = |server: &str| truncate(&printable(server), 40);
                        match old.server_id == new.server_id {
                            true => "The core was started again".to_string(),
                            false => format!(
                                "{} stopped answering. Now connected to {}",
                                name(&old.server),
                                name(&new.server)
                            ),
                        }
                    }
                    // One that did not work at once, but the kill switch does not give up
                    _ if was_restarting => "The connection was started again".to_string(),
                    _ => "Connected from another window".to_string(),
                };
                self.notify(message);
            }
            // The next look finds the core of the other server
            (None, Some(_)) if self.monitored && self.is_moving() => {}
            (None, Some(_)) if SessionInfo::load().is_none() && self.problem.is_none() => {
                self.detach();
                self.notify("Disconnected from another window");
            }
            (None, Some(_)) => {
                let reason = manager::fatal_error(&paths::xray_log_file()).unwrap_or_default();
                let next = match self.monitored {
                    true => "The core stopped, starting it again.",
                    false => "The core stopped.",
                };
                let blocked = self.blocked.map_or(String::new(), |b| format!("{}. ", b));
                let message = format!("Connection lost. {} {}{}", next, blocked, reason);
                self.detach();
                self.error(message);
                self.spawn(|_| manager::cleanup_after_crash());
            }
            (None, None) => {}
        }
    }

    pub fn toggle_tun(&mut self) {
        if self.modify_config(|c| c.general.tun_mode = !c.general.tun_mode) {
            self.reconnect(match self.config.general.tun_mode {
                true => "TUN is on: every program uses the connection",
                false => "TUN is off",
            });
        }
    }

    /// What is really set while connected, what will be set otherwise.
    pub fn uses_system_proxy(&self) -> bool {
        match self.connection {
            Some(_) => system_proxy::is_active(),
            None => self.config.general.system_proxy_enabled,
        }
    }

    pub fn toggle_system_proxy(&mut self) {
        let wanted = !self.uses_system_proxy();
        if wanted && self.connection.is_none() {
            if self.modify_config(|c| c.general.system_proxy_enabled = true) {
                self.notify("Browsers will use the connection as soon as you connect");
            }
            return;
        }
        let ports = (
            self.config.inbound.socks_port,
            self.config.inbound.http_port,
        );
        self.info("Changing the system proxy...");
        self.spawn(move |tx| {
            let result = system_proxy::switch(wanted, ports.0, ports.1).map(|_| match wanted {
                true => "System proxy is on: browsers use the connection".to_string(),
                false => "System proxy is off".to_string(),
            });
            let _ = tx.send(Msg::Notice(result));
        });
    }

    pub fn set_routing_mode(&mut self, mode: RoutingMode) {
        if self.config.routing.routing_mode != mode
            && self.modify_config(|c| c.routing.routing_mode = mode)
        {
            self.reconnect(&self.route_text(&self.config));
        }
    }

    fn update_ruleset(&mut self, id: String) {
        self.info("Loading the rules...");
        self.spawn(move |tx| {
            let _ = tx.send(Msg::RulesetUpdated(block_on(routing::update(&id))));
        });
    }

    pub fn open_rulesets(&mut self) {
        let active = &self.config.routing.active_ruleset;
        let position = self.rulesets.iter().position(|r| r.id == *active);
        self.ruleset_cursor.selected = position.unwrap_or(0);
        self.mode = Mode::Rulesets;
    }

    pub fn choose_ruleset(&mut self) {
        self.mode = Mode::Normal;
        let chosen = self.rulesets.get(self.ruleset_cursor.selected).cloned();
        let result = chosen.map_or(Ok(()), |ruleset| self.use_ruleset(&ruleset));
        self.check(result);
    }

    fn use_ruleset(&mut self, ruleset: &RoutingRuleset) -> Result<()> {
        let (_, dns) = routing::activate(&ruleset.id)?;
        self.config = storage::load_config()?;
        let dns = dns.map_or(String::new(), |dns| format!(", direct DNS: {}", dns));
        self.reconnect(&format!("Route: {}{}", ruleset.remarks, dns));
        Ok(())
    }

    // --- Editing ---

    pub fn open_add_form(&mut self) {
        self.form = match self.tab {
            Tab::Servers => {
                let server = ProfileItem::new(ConfigType::VLESS, String::new(), 443);
                Some(Form::server(server, true))
            }
            Tab::Subscriptions => {
                let sub = SubItem::new(String::new(), String::new());
                Some(Form::subscription(sub, true))
            }
            _ => None,
        };
        self.enter_form();
    }

    pub fn open_edit_form(&mut self) {
        self.form = match self.tab {
            Tab::Servers | Tab::Subscriptions => match self.selected_server().cloned() {
                Some(mut server) => {
                    self.name_chain(&mut server.via, &mut server.exit);
                    Some(Form::server(server, false))
                }
                None if self.tab == Tab::Subscriptions => {
                    self.selected_sub().cloned().map(|mut sub| {
                        self.name_chain(&mut sub.via, &mut sub.exit);
                        Form::subscription(sub, false)
                    })
                }
                None => None,
            },
            _ => None,
        };
        self.enter_form();
    }

    /// Forms show the names of the chain servers instead of their ids.
    pub fn name_chain(&self, via: &mut Option<String>, exit: &mut Option<String>) {
        for id in [via, exit].into_iter().flatten() {
            if let Some(server) = self.server(id) {
                *id = server.label();
            }
        }
    }

    pub fn enter_form(&mut self) {
        if self.form.is_some() {
            self.mode = Mode::Form;
            self.status = None;
        }
    }

    pub fn close_form(&mut self) {
        let form = self.form.take();
        self.mode = form.map_or(Mode::Normal, |f| self.mode_after(&f.target));
        self.status = None;
    }

    fn mode_after(&mut self, target: &Target) -> Mode {
        match target {
            Target::Ruleset { .. } => Mode::Rulesets,
            Target::Rule { .. } => Mode::Rules,
            Target::Server(server) if server.config_type == ConfigType::Group => {
                self.mode_after_group(&server.id)
            }
            _ => Mode::Normal,
        }
    }

    pub fn save_form(&mut self) {
        let wanted = self.form.as_ref().and_then(Form::autostart);
        self.form_needs_terminal = wanted.is_some_and(|a| a != autostart::state());
        if !self.form_needs_terminal {
            self.write_form();
        }
    }

    fn write_form(&mut self) {
        let Some(form) = self.form.take() else {
            return;
        };
        let result = match &form.target {
            Target::Server(server) => self.save_server(&form, (**server).clone()),
            Target::Subscription(sub) => self.save_subscription(&form, (**sub).clone()),
            Target::Setting => self.save_setting(&form),
            Target::Ruleset { .. } => self.save_ruleset(&form),
            Target::Rule { .. } => self.save_rule(&form),
        };
        match result {
            Ok(()) if self.mode == Mode::Form && self.form.is_none() => {
                self.mode = self.mode_after(&form.target);
            }
            Ok(()) => {}
            Err(e) => {
                self.error(format!("{:#}", e));
                if self.mode == Mode::Form {
                    self.form = Some(form);
                }
            }
        }
    }

    fn save_server(&mut self, form: &Form, server: ProfileItem) -> Result<()> {
        let (via, exit) = chain_ids(form, &server.id)?;
        let change = |server: &mut ProfileItem| {
            form.apply(server)?;
            server.check()?;
            if server.config_type == ConfigType::Group {
                ensure!(!server.remarks.trim().is_empty(), "Type a name first");
                ensure!(
                    !self.is_group_name_taken(server),
                    "There is already a group '{}'",
                    server.label()
                );
            }
            server.via = via.or(server.via.take());
            server.exit = exit.or(server.exit.take());
            server.updated_at = chrono::Utc::now().timestamp();
            Ok(server.label())
        };
        let id = server.id.clone();
        let is_group = server.config_type == ConfigType::Group;
        let has_new_chain = form.changed("via").or(form.changed("exit")).is_some();
        let label = if form.is_new {
            let mut server = server;
            let label = change(&mut server)?;
            storage::add_servers(vec![server])?;
            label
        } else {
            storage::modify_server(&id, change)?
        };
        app_logger::info("server_saved", &label);
        if form.is_new && !is_group {
            self.show_group(None);
        }
        self.reload()?;
        let connected = self.connection.as_ref().and_then(|c| c.server_id.as_ref());
        if connected == Some(&id) && (!is_group || has_new_chain) {
            self.ask_to_reconnect();
        } else {
            self.notify(format!("Saved '{}'", label));
        }
        Ok(())
    }

    fn save_subscription(&mut self, form: &Form, mut sub: SubItem) -> Result<()> {
        let (via, exit) = chain_ids(form, &sub.id)?;
        let apply = |sub: &mut SubItem| {
            form.apply(sub)?;
            sub.via = via.clone().or(sub.via.take());
            sub.exit = exit.clone().or(sub.exit.take());
            sub.check()
        };
        apply(&mut sub)?;
        if sub.remarks.is_empty() {
            let url = url::Url::parse(&sub.url)?;
            sub.remarks = url.host_str().unwrap_or("Unnamed").to_string();
        }
        if form.is_new {
            storage::add_subscription(sub.clone())?;
        } else {
            let mut result = Ok(());
            storage::modify_subscription(&sub.id, |s| {
                result = apply(s);
                s.remarks = sub.remarks.clone();
            })?;
            result?;
        }
        if form.is_new {
            self.show_group(None);
        }
        self.reload()?;
        let connected = self.connection.as_ref().and_then(|c| c.server_id.as_ref());
        let connected = connected.and_then(|id| self.server(id));
        let is_ours = connected.is_some_and(|s| s.subscription_id.as_ref() == Some(&sub.id));
        if is_ours && form.changed("via").or(form.changed("exit")).is_some() {
            self.ask_to_reconnect();
        } else {
            self.notify(format!("Saved '{}'", sub.remarks));
        }
        if form.is_new {
            self.update_subs(vec![sub], Route::Direct);
        }
        Ok(())
    }

    pub fn ask_to_reconnect(&mut self) {
        self.ask(
            Question::Reconnect,
            "Saved. It is used after a reconnect. Reconnect now? y yes, any other key later",
        );
    }

    pub fn delete_selected(&mut self) {
        let servers = self.chosen_servers();
        let (question, what) = match servers.as_slice() {
            [] => match self
                .selected_sub()
                .filter(|_| self.tab == Tab::Subscriptions)
            {
                Some(sub) => {
                    let also = self.lost_places(|s| s.subscription_id.as_ref() == Some(&sub.id));
                    let also = also.map(|places| format!(", also {places}"));
                    let name = truncate(&sub.remarks, 30);
                    (
                        Question::DeleteSub(sub.id.clone()),
                        format!("'{name}' and its servers{}", also.unwrap_or_default()),
                    )
                }
                None => return,
            },
            [server] => {
                let place = self.lost_places(|s| s.id == server.id);
                let place = place.map(|place| format!(", {place}"));
                let name = truncate(&server.label(), 30);
                (
                    Question::DeleteServers(vec![server.id.clone()]),
                    format!("'{}'{}", name, place.unwrap_or_default()),
                )
            }
            servers => {
                let ids: Vec<String> = servers.iter().map(|s| s.id.clone()).collect();
                let also = self.lost_places(|s| ids.contains(&s.id));
                let also = also.map(|places| format!(", also {places}"));
                let what = format!("{} servers{}", ids.len(), also.unwrap_or_default());
                (Question::DeleteServers(ids), what)
            }
        };
        self.ask(
            question,
            format!("Delete {}? y yes, any other key cancels", what),
        );
    }

    pub fn is_in_use(&mut self, matches: impl Fn(&ProfileItem) -> bool) -> bool {
        let id = self.connection.as_ref().and_then(|c| c.server_id.as_ref());
        let in_use = id.and_then(|id| self.server(id)).is_some_and(matches);
        if in_use {
            self.error("It is in use. Disconnect first with d");
        }
        in_use
    }

    fn delete_servers(&mut self, ids: &[String]) {
        if self.is_in_use(|server| ids.contains(&server.id)) {
            return;
        }
        let result = storage::remove_servers(ids);
        if let Some(count) = self.check(result) {
            self.marked.clear();
            self.reload_or_report();
            self.notify(format!("Deleted {}", count_of(count, "server")));
        }
    }

    fn delete_sub(&mut self, id: &str) {
        if self.is_in_use(|server| server.subscription_id.as_deref() == Some(id)) {
            return;
        }
        let result = storage::remove_subscription(id);
        if self.check(result).is_some() {
            self.reload_or_report();
            self.notify("Deleted the subscription and its servers");
        }
    }

    pub fn delete_dead(&mut self) {
        let in_use = fallback::in_use(&self.config.general);
        let shown: HashSet<&str> = self
            .visible
            .iter()
            .map(|&i| self.servers[i].id.as_str())
            .collect();
        let mut dead =
            speed_test::dead_servers(&self.servers, &self.subscriptions, &self.rulesets, &in_use);
        dead.retain(|s| shown.contains(s.id.as_str()));
        if dead.is_empty() {
            self.notify("No shown server failed its last test. P tests them");
            return;
        }
        let ids: Vec<String> = dead.into_iter().map(|s| s.id.clone()).collect();
        let text = format!(
            "Delete {} that failed? y yes, any other key cancels",
            count_of(ids.len(), "server")
        );
        self.ask(Question::DeleteServers(ids), text);
    }

    pub fn remove_duplicates(&mut self) {
        let result = storage::dedupe_servers(&fallback::in_use(&self.config.general));
        if let Some(removed) = self.check(result) {
            self.reload_or_report();
            self.notify(format!("Removed {} duplicate(s)", removed.len()));
        }
    }

    pub fn cycle_core(&mut self) {
        let Some(id) = self.selected_server().map(|s| s.id.clone()) else {
            return;
        };
        let result = storage::modify_server(&id, |server| {
            server.core_override = match server.core_override {
                None => Some(CoreType::Xray),
                Some(core) => core.next(),
            };
            let core = server.core_override;
            Ok(core.map_or("automatic".to_string(), |c| c.to_string()))
        });
        if let Some(label) = self.check(result) {
            self.reload_or_report();
            self.notify(format!("Core: {}", label));
        }
    }

    /// Changes the place of the selected subscription in the list and in the group row.
    pub fn move_sub(&mut self, step: isize) {
        let Some(id) = self.selected_sub().map(|s| s.id.clone()) else {
            return;
        };
        let result = storage::modify_subscriptions(|subs| {
            let from = subs.iter().position(|s| s.id == id);
            let from = from.context("The subscription no longer exists")?;
            let to = from.saturating_add_signed(step).min(subs.len() - 1);
            subs.swap(from, to);
            Ok(())
        });
        if self.check(result).is_some() {
            self.reload_or_report();
            let is_moved = |row: &TreeRow| {
                row.server.is_none() && self.subscriptions.get(row.sub).is_some_and(|s| s.id == id)
            };
            self.sub_cursor.selected = self.sub_tree.iter().position(is_moved).unwrap_or(0);
        }
    }

    pub fn toggle_sub_enabled(&mut self) {
        let Some(sub) = self.selected_sub().cloned() else {
            return;
        };
        let enabled = !sub.enabled;
        let result = storage::modify_subscription(&sub.id, |s| s.enabled = enabled);
        if self.check(result).is_some() {
            self.reload_or_report();
            let state = if enabled { "enabled" } else { "disabled" };
            self.notify(format!("'{}' {}", sub.remarks, state));
        }
    }

    // --- Clipboard ---

    pub fn paste_clipboard(&mut self) {
        let text = arboard::Clipboard::new()
            .and_then(|mut clipboard| clipboard.get_text())
            .context("Failed to read the clipboard");
        if let Some(text) = self.check(text) {
            self.import(&text);
        }
    }

    pub fn import(&mut self, text: &str) {
        let is_url = ["http://", "https://"]
            .iter()
            .any(|scheme| text.trim().starts_with(scheme));
        let result = match self.tab {
            _ if self.mode == Mode::Rulesets => self.import_rulesets(text),
            _ if self.mode == Mode::Rules => self.import_rules(text),
            _ if text.contains("outboundTag") && !text.contains("\"outbounds\"") => {
                self.open_rulesets();
                self.import_rulesets(text)
            }
            Tab::Servers if !is_url => match dropped_file(text) {
                Some(path) => std::fs::read_to_string(&path)
                    .with_context(|| format!("Failed to read {}", path))
                    .and_then(|content| self.import_servers(&content, &path)),
                None => self.import_servers(text, ""),
            },
            Tab::Servers | Tab::Subscriptions => {
                let sub = SubItem::new(text.trim().to_string(), String::new());
                self.save_subscription(&Form::subscription(sub.clone(), true), sub)
            }
            _ => Ok(()),
        };
        self.check(result);
    }

    /// `path` is the file the text comes from, empty for the clipboard.
    fn import_servers(&mut self, text: &str, path: &str) -> Result<()> {
        if let Some((core, json)) = raw_config(text) {
            let server = self
                .selected_server()
                .context("Select the server this core config belongs to")?;
            let label = storage::modify_server(&server.id.clone(), |server| {
                match core {
                    CoreType::Singbox => server.raw_singbox = Some(json),
                    _ => server.raw_xray = Some(json),
                }
                Ok(server.label())
            })?;
            self.reload()?;
            self.notify(format!("Custom {} config set for '{}'", core, label));
            return Ok(());
        }

        let result = storage::modify_servers(|servers| {
            let result = config_parser::parse_file(text, path, servers);
            servers.extend(result.imported.iter().cloned());
            Ok(result)
        })?;
        if !result.imported.is_empty() {
            self.show_group(None);
        }
        self.reload()?;
        if result.imported.is_empty() && result.duplicates.is_empty() {
            bail!("{}", result.errors.join("; "));
        }
        let mut message = format!("Added {}", count_of(result.imported.len(), "server"));
        if !result.duplicates.is_empty() {
            message += &format!(", {} already there", result.duplicates.len());
        }
        if !result.errors.is_empty() {
            message += &format!(", {} invalid", result.errors.len());
        }
        self.notify(message);
        Ok(())
    }

    pub fn copy_links(&mut self) {
        let servers = self.chosen_servers();
        let links: Vec<String> = servers
            .iter()
            .filter_map(|s| share_link::to_link(s).ok())
            .collect();
        if links.is_empty() {
            self.error("Nothing to copy");
            return;
        }
        self.copy(links.join("\n"), &count_of(links.len(), "link"));
    }

    pub fn copy(&mut self, text: String, what: &str) {
        let result = arboard::Clipboard::new()
            .and_then(|mut clipboard| clipboard.set_text(text))
            .context("Failed to write to the clipboard");
        if self.check(result).is_some() {
            self.notify(format!("Copied {}", what));
        }
    }

    pub fn show_qr(&mut self) {
        let Some(server) = self.selected_server().cloned() else {
            return;
        };
        let qr = share_link::to_link(&server).and_then(|link| share_link::qr_text(&link));
        if let Some(qr) = self.check(qr) {
            self.mode = Mode::Qr(server.label(), qr);
        }
    }

    // --- Tests ---

    /// Tests the chosen servers, or all visible ones (on a subscription: its servers).
    pub fn test_servers(&mut self, all: bool, real: bool) {
        self.begin_test(all, real, None);
    }

    /// `fastest` is the start of the current connection if the fastest server replaces it.
    fn begin_test(&mut self, all: bool, real: bool, fastest: Option<Option<i64>>) {
        if self.is_test_running() {
            return;
        }
        let mut servers = match (all, self.tab) {
            (false, _) => self.chosen_servers(),
            (true, Tab::Subscriptions) => {
                let sub = self.selected_sub().map(|s| s.id.clone());
                let is_member = |s: &&ProfileItem| sub.is_some() && s.subscription_id == sub;
                self.servers.iter().filter(is_member).cloned().collect()
            }
            (true, _) => self
                .visible
                .iter()
                .map(|&i| self.servers[i].clone())
                .collect(),
        };
        servers.retain(|s| s.config_type != ConfigType::Group);
        if servers.is_empty() {
            self.notify("No servers to test");
            return;
        }
        self.test(servers, real, fastest);
    }

    /// Tests servers that were just chosen for something, unless another test runs.
    pub fn test_new(&mut self, servers: Vec<ProfileItem>) {
        if !self.is_testing() {
            self.test(servers, true, None);
        }
    }

    fn test(&mut self, servers: Vec<ProfileItem>, real: bool, fastest: Option<Option<i64>>) {
        let mut missing = Vec::new();
        if real {
            let absent = core_updater::absent_cores(&self.config);
            missing = core_updater::missing_cores(
                &absent,
                &servers,
                &self.servers,
                &self.subscriptions,
                &self.config,
            );
        }
        let servers = self.put_off(servers, missing, fastest);
        if !servers.is_empty() {
            self.run_test(servers, real, fastest);
        }
    }

    /// Lets the servers without a core wait for its download, and returns the others. The
    /// fastest server can only be found when all are ready.
    fn put_off(
        &mut self,
        mut servers: Vec<ProfileItem>,
        missing: Vec<Missing>,
        fastest: Option<Option<i64>>,
    ) -> Vec<ProfileItem> {
        if fastest.is_some() && !missing.is_empty() {
            self.waiting
                .retain(|w| !matches!(w.work, Work::Test(_, Some(_))));
            self.forget_choices();
            let ids = servers.iter().map(|s| s.id.clone()).collect();
            self.wait_for(&missing, Work::Test(ids, fastest));
            return Vec::new();
        }
        for core in missing {
            servers.retain(|s| !core.server_ids.contains(&s.id));
            let mut ids = core.server_ids.clone();
            ids.retain(|id| !self.is_waiting(id));
            match ids.is_empty() {
                true => self.status = None,
                false => self.wait_for(&[core], Work::Test(ids, None)),
            }
        }
        servers
    }

    /// Whether the test of this server waits for a download.
    fn is_waiting(&self, id: &String) -> bool {
        let mut work = self.waiting.iter().map(|w| &w.work);
        work.any(|w| matches!(w, Work::Test(ids, _) if ids.contains(id)))
    }

    fn wait_for(&mut self, missing: &[Missing], work: Work) {
        if let Work::Test(ids, _) = &work {
            for id in ids {
                self.test_notes.insert(id.clone(), "...".to_string());
            }
        }
        let components = missing
            .iter()
            .map(|m| (Component::of(m.core), m.reason.clone()));
        let components: Vec<(Component, String)> = components.collect();
        for (component, _) in &components {
            self.install(*component, false);
        }
        self.status = None;
        self.waiting.push(Waiting { components, work });
    }

    /// The download that a connection or a test waits for, and why it is needed.
    pub fn waiting_text(&self) -> Option<String> {
        let running = self.installs.front()?.0;
        let mut needed = self.waiting.iter().flat_map(|w| &w.components);
        let (component, reason) = needed
            .clone()
            .find(|c| c.0 == running)
            .or_else(|| needed.find(|c| self.is_installing(c.0)))?;
        let progress = self.components[*component as usize].progress.as_ref()?;
        let progress = match progress.rsplit(", ").next() {
            Some(percent) if percent.ends_with('%') => format!("Downloading, {}", percent),
            _ => progress.trim_end_matches('.').to_string(),
        };
        Some(format!("{}. {}", progress, reason))
    }

    /// Goes on with everything whose downloads are over.
    fn continue_waiting(&mut self) {
        while !self.is_testing() {
            let is_ready = |w: &Waiting| !w.components.iter().any(|c| self.is_installing(c.0));
            let Some(index) = self.waiting.iter().position(is_ready) else {
                return;
            };
            let waiting = self.waiting.remove(index);
            let absent = core_updater::absent_cores(&self.config);
            let failed = waiting.components.iter().filter_map(|c| c.0.core());
            let failed = failed.into_iter().any(|core| absent.contains(&core));
            match waiting.work {
                // The error of the download is on the screen
                Work::Connect(..) if failed => {
                    self.busy = None;
                    self.close_start();
                }
                Work::Connect(server, instead_of) => self.connect_now(server, instead_of),
                Work::Test(ids, fastest) => {
                    let servers = ids.iter().filter_map(|id| self.server(id).cloned());
                    let mut servers: Vec<ProfileItem> = servers.collect();
                    if fastest.is_none() && failed {
                        servers.clear();
                        self.test_notes.retain(|id, _| !ids.contains(id));
                    }
                    if !servers.is_empty() {
                        self.run_test(servers, true, fastest);
                    }
                }
            }
        }
    }

    fn run_test(&mut self, servers: Vec<ProfileItem>, real: bool, fastest: Option<Option<i64>>) {
        for server in &servers {
            self.test_notes.insert(server.id.clone(), "...".to_string());
        }
        self.connect_fastest = fastest;
        self.testing = Some(Vec::with_capacity(servers.len()));
        self.testing_total = servers.len();
        self.testing_real = real;
        self.status = None;
        let config = self.config.clone();
        let subs = self.subscriptions.clone();
        let quick = fastest.is_some();
        self.stop_test = Arc::default();
        let stop = self.stop_test.clone();
        let thread = self.spawn(move |tx| {
            let report = |index: usize, result| {
                let id = servers[index].id.clone();
                let _ = tx.send(Msg::Latency(id, result));
            };
            if real {
                let test = speed_test::real_delay_all(&servers, &config, quick, report);
                if let Err(e) = block_on(until_stopped(&stop, test)) {
                    let _ = tx.send(Msg::Notice(Err(e)));
                }
            } else {
                speed_test::tcp_ping_all(&servers, &subs, 3, 3000, report);
            }
            let _ = tx.send(Msg::LatencyDone);
        });
        self.test_thread = real.then_some(thread);
    }

    /// Leaves no test core behind.
    fn end_test(&mut self) {
        self.stop_test.notify_one();
        if let Some(thread) = self.test_thread.take() {
            let _ = thread.join();
        }
    }

    /// Finished and total number of the running test.
    pub fn test_progress(&self) -> Option<(usize, usize)> {
        Some((self.testing.as_ref()?.len(), self.testing_total))
    }

    fn is_testing(&self) -> bool {
        self.testing.is_some() || self.measuring
    }

    /// Whether a new test has to wait, which is then said.
    fn is_test_running(&mut self) -> bool {
        if self.measuring {
            self.notify("The download speed is being measured, b stops that");
        } else if let Some((done, total)) = self.test_progress() {
            self.notify(format!(
                "{} of {} servers are tested, wait for the rest",
                done, total
            ));
        }
        self.is_testing()
    }

    /// Measures the download speed of the chosen servers one by one, or ends that.
    pub fn measure_speed(&mut self) {
        if self.measuring {
            self.stop_test.notify_one();
            self.notify("Speed test stopped");
            return;
        }
        if self.is_test_running() {
            return;
        }
        let mut servers = self.chosen_servers();
        servers.retain(|s| s.config_type != ConfigType::Group);
        if servers.is_empty() {
            self.notify("Select or mark servers to measure");
            return;
        }
        self.measuring = true;
        self.stop_test = Arc::default();
        let stop = self.stop_test.clone();
        let config = self.config.clone();
        self.test_thread = Some(self.spawn(move |tx| {
            let work = async {
                for (number, server) in (1..).zip(&servers) {
                    let name = truncate(&server.label(), 40);
                    let _ = tx.send(Msg::Measuring(format!(
                        "Speed {}/{}, up to 25 MB each, b: stop. {}",
                        number,
                        servers.len(),
                        name
                    )));
                    let result = speed_test::server_speed(server, &config, None).await;
                    storage::save_speed(&server.id, result.as_ref().ok().copied())?;
                    let result = match result {
                        Ok(speed) => Ok(format!("{}: {:.2} MB/s", name, speed)),
                        Err(e) => Err(e.context(name)),
                    };
                    let _ = tx.send(Msg::Notice(result));
                }
                Ok(())
            };
            let _ = tx.send(Msg::MeasuringDone(block_on(until_stopped(&stop, work))));
        }));
    }

    fn handle_latency(&mut self, id: String, result: TestResult) {
        match &result {
            Ok(ms) => {
                self.test_notes.remove(&id);
                if !self.testing_real {
                    self.port_pings.insert(id.clone(), *ms);
                } else if let Some(&index) = self.server_index.get(&id) {
                    self.servers[index].latency = Some(*ms);
                }
            }
            Err(e) => {
                self.test_notes.insert(id.clone(), e.to_string());
            }
        }
        if let Some(results) = &mut self.testing {
            results.push((id, result));
        }
    }

    fn handle_latency_done(&mut self) {
        let results = self.testing.take().unwrap_or_default();
        let mut notes = std::mem::take(&mut self.test_notes);
        notes.retain(|id, note| note != "..." || self.is_waiting(id));
        self.test_notes = notes;
        let saved = storage::save_latencies(&results, self.testing_real);
        if self.check(saved).is_some() {
            self.reload_or_report();
        }
        let offline = !results.iter().any(|r| r.1.is_ok()) && monitor::is_offline();
        if let Some(before) = self.connect_fastest.take() {
            self.use_fastest(&results, before, offline);
            return;
        }
        if offline {
            self.error("This computer has no internet. No results were saved");
            return;
        }
        match results.as_slice() {
            [(id, result)] => {
                let name = self.server(id).map(ProfileItem::label).unwrap_or_default();
                let name = truncate(&name, 40);
                let name = match self.place_of(id) {
                    Some(place) => format!("Your {} server {}", ordinal(place), name),
                    None => name,
                };
                let text = match result {
                    Ok(ms) if !self.testing_real => {
                        format!("the port answers in {} ms. p tests the server", ms)
                    }
                    Ok(ms) => format!("works, {} ms", ms),
                    Err(e) => e.to_string(),
                };
                let hint = match (self.place_of(id), result) {
                    (Some(2), _) => self.third_hint(),
                    (_, Ok(_)) if self.testing_real => self.way_back(id),
                    _ => "",
                };
                self.notify(format!("{}: {}{}", name, text, hint));
            }
            _ => {
                let failed = results.iter().filter(|r| r.1.is_err());
                let failed: Vec<&str> = failed.map(|r| r.0.as_str()).collect();
                let (ok, count) = (results.len() - failed.len(), results.len());
                let one = match failed.as_slice() {
                    [id] => self.server(id).map(|s| truncate(&s.label(), 40)),
                    _ => None,
                };
                let one = one.map(|name| format!(", {name} did not"));
                self.notify(match self.testing_real {
                    true => format!(
                        "{ok} of {count} servers answered{}",
                        one.unwrap_or_default()
                    ),
                    false => format!("{ok} of {count} ports answered. P tests the servers"),
                });
            }
        }
    }

    fn use_fastest(
        &mut self,
        results: &[(String, TestResult)],
        before: Option<i64>,
        offline: bool,
    ) {
        let answered = results
            .iter()
            .filter_map(|(id, r)| Some((r.as_ref().ok()?, id)));
        let fastest = answered.min().and_then(|(_, id)| self.server(id).cloned());
        let Some(server) = fastest else {
            self.close_start();
            let not_tested = |r: &(String, TestResult)| matches!(&r.1, Err(e) if !e.is_no_answer());
            if offline {
                self.error("This computer has no internet. Nothing was changed");
            } else if !results.iter().all(not_tested) {
                self.error("No server answered. Nothing was changed");
            } else if !matches!(self.status, Some(Status::Error(_))) {
                let reason = results.iter().find_map(|(_, r)| r.as_ref().err());
                let reason = reason.map(ToString::to_string).unwrap_or_default();
                self.error(format!("The servers could not be tested. {}", reason));
            }
            return;
        };
        if self.started_at() != before {
            self.notify("Another window changed the connection meanwhile, so it was left alone");
        } else if self.is_connected_to(&server) && !self.is_outdated() {
            let name = truncate(&server.label(), 40);
            self.notify(format!("'{}' is the fastest already", name));
        } else {
            self.connect_to(server);
        }
    }

    /// The port of this connection for tests, or `None` while there is none.
    fn socks_port(&self) -> Option<u16> {
        let connection = self.connection.as_ref()?;
        match &connection.session {
            Some(session) => session.socks_port,
            None => Some(self.config.inbound.socks_port),
        }
    }

    pub fn http_ping(&mut self) {
        let session = self.connection.as_ref().and_then(|c| c.session.as_ref());
        let own = session.and_then(SessionInfo::check_port);
        let Some(port) = own.or_else(|| self.socks_port()) else {
            self.error("Connect to a server first");
            return;
        };
        let ping = self.config.ping.clone();
        self.info(format!("Requesting {}...", ping.effective_url()));
        self.spawn(move |tx| {
            let request =
                speed_test::http_ping(port, ping.effective_url(), ping.http_ping_timeout_secs);
            let result = block_on(request).map(|ms| format!("The connection works, {} ms", ms));
            let _ = tx.send(Msg::Notice(result.context("No traffic gets through")));
        });
    }

    pub fn check_ip(&mut self) {
        let proxy_port = self.socks_port();
        self.info("Asking which address sites see...");
        self.spawn(move |tx| {
            let result = block_on(ip_check::check_ip(proxy_port));
            let result = result.map(|info| format!("Sites see {}", info.display()));
            let _ = tx.send(Msg::Notice(
                result.context("The address could not be found out"),
            ));
        });
    }

    // --- Updates ---

    fn detect_all(&self) {
        for component in COMPONENTS {
            self.detect_installed(component);
        }
    }

    fn detect_installed(&self, component: Component) {
        let config = self.config.clone();
        self.spawn(move |tx| {
            let version = match component.core() {
                Some(core) => core_updater::get_installed_version(core, &config),
                None if component == Component::App => self_update::installed_version(),
                None => core_updater::get_geo_version(),
            };
            let _ = tx.send(Msg::Installed(component, version));
        });
    }

    pub fn check_updates(&mut self) {
        for component in COMPONENTS {
            let state = &mut self.components[component as usize];
            if state.progress.is_some() {
                continue;
            }
            match component.core() {
                Some(core) => {
                    state.available = Some(core_updater::recommended_version(core).to_string());
                }
                None => {
                    state.progress = Some("Checking...".to_string());
                    self.spawn(move |tx| {
                        let latest = match component {
                            Component::App => block_on(self_update::fetch_latest_version()),
                            _ => block_on(core_updater::fetch_latest_geo_version()),
                        };
                        let _ = tx.send(Msg::Available(component, latest));
                    });
                }
            }
        }
    }

    /// `newest` takes the latest upstream release instead of the tested one.
    pub fn install_selected(&mut self, newest: bool) {
        let component = COMPONENTS[self.component_cursor.selected.min(COMPONENTS.len() - 1)];
        if !self.install(component, newest) {
            self.notify(format!("{} is in the line already", component.name()));
        }
    }

    /// Puts an install in line. Returns false when it is there already.
    fn install(&mut self, component: Component, newest: bool) -> bool {
        if self.is_installing(component) {
            return false;
        }
        self.installs.push_back((component, newest));
        match self.installs.len() {
            1 => self.start_install(),
            _ => {
                let text = "Waiting for the running download".to_string();
                self.components[component as usize].progress = Some(text);
            }
        }
        true
    }

    fn is_installing(&self, component: Component) -> bool {
        self.installs.iter().any(|i| i.0 == component)
    }

    /// Starts the first install in line.
    fn start_install(&mut self) {
        let Some(&(component, newest)) = self.installs.front() else {
            return;
        };
        self.components[component as usize].progress = Some("Starting...".to_string());
        self.spawn(move |tx| {
            let progress = |message| {
                let _ = tx.send(Msg::Progress(component, message));
            };
            let tag = newest.then_some("latest");
            let result = match component.core() {
                Some(core) => block_on(core_updater::install(core, tag, progress)),
                None if component == Component::App => block_on(self_update::update(progress))
                    .map(|new| new.unwrap_or_else(|| RUNNING_VERSION.to_string())),
                None => block_on(core_updater::update_geo_files(progress)),
            };
            let _ = tx.send(Msg::InstallDone(component, result));
        });
    }

    fn end_install(&mut self, component: Component, result: Result<String>) {
        self.installs.retain(|i| i.0 != component);
        self.components[component as usize].progress = None;
        let result = result.with_context(|| format!("{} was not installed", component.name()));
        if let Some(tag) = self.check(result) {
            self.components[component as usize].available = Some(tag.clone());
            self.notify(match component {
                Component::App if tag == RUNNING_VERSION => {
                    format!("v2rayr {} is the newest version", tag)
                }
                Component::App => format!("Installed v2rayr {}, start it again to use it", tag),
                _ => format!("Installed {} {}", component.name(), tag),
            });
        }
    }

    pub fn update_selected_sub(&mut self, use_proxy: bool) {
        let route = match use_proxy {
            true => Route::Proxy,
            false => Route::Direct,
        };
        if let Some(sub) = self.selected_sub().cloned() {
            self.update_subs(vec![sub], route);
        }
    }

    pub fn update_all_subs(&mut self) {
        let enabled = |s: &&SubItem| s.enabled;
        let subs = self.subscriptions.iter().filter(enabled).cloned().collect();
        self.update_subs(subs, Route::Direct);
    }

    fn update_subs(&mut self, subs: Vec<SubItem>, route: Route) {
        if subs.is_empty() || self.updating_subs {
            return;
        }
        self.updating_subs = true;
        self.info(format!(
            "Updating {}...",
            count_of(subs.len(), "subscription")
        ));
        self.spawn(move |tx| {
            for sub in subs {
                let result = block_on(subscription::update_subscription(&sub, route));
                let _ = tx.send(Msg::SubUpdated(sub.remarks, result));
            }
            let _ = tx.send(Msg::SubsDone);
        });
    }

    /// Starts automatic updates that are due. While connected the monitor does it.
    fn update_due_subs(&mut self) {
        if self.updating_subs {
            return;
        }
        let due = subscription::take_due(&self.subscriptions, &mut self.sub_attempts);
        self.update_subs(due, Route::Automatic);
    }

    // --- Event loop ---

    fn tick(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            self.dirty |= !matches!(message, Msg::Alive(..) | Msg::Traffic(..));
            self.handle_message(message);
        }
        if self.status_expires.is_some_and(|t| Instant::now() >= t) {
            self.status = None;
            self.status_expires = None;
            self.dirty = true;
        }
        self.dirty |= self.motion.is_running();
        let interval = Duration::from_secs(1);
        let visible = self.mode == Mode::Log || self.show_log;
        if visible && self.last_log_read.is_none_or(|t| t.elapsed() >= interval) {
            self.last_log_read = Some(Instant::now());
            self.dirty |= self.log.refresh(&self.config.logging);
        }
    }

    fn handle_message(&mut self, message: Msg) {
        match message {
            Msg::Connected(server, Ok(session)) => {
                self.busy = None;
                self.remember(Alive::look());
                self.attach(Some(server.id.clone()), session.core, session.pid);
                if self.stood_in_for().is_none() {
                    let result = self.modify_config_or_fail(|c| {
                        fallback::make_first(&mut c.general, &storage::load_servers()?, &server.id);
                        Ok(())
                    });
                    self.check(result);
                }
                app_logger::info("connect", &format!("Using '{}'", server.label()));
                if session.warnings.is_empty() {
                    self.status = None;
                } else {
                    self.error(format!("Connected. {}", session.warnings.join(". ")));
                }
                if self.mode == Mode::Start {
                    self.mode = Mode::Normal;
                    self.select_active();
                    let general = &self.config.general;
                    if !general.system_proxy_enabled && !general.tun_mode {
                        self.ask(
                            Question::SystemProxy,
                            "Connected. Use it for browsers and most apps? y yes, any other key no",
                        );
                    }
                }
            }
            Msg::Connected(server, Err(e)) => {
                self.busy = None;
                // The old server is used on, with `persist_tunnel` maybe in a new process
                match self.remember(Alive::look()) {
                    None => self.detach(),
                    Some((core, pid)) => {
                        if self.connection.as_ref().is_none_or(|c| c.pid != pid) {
                            self.attach(self.config.general.active_server_id.clone(), core, pid);
                        }
                    }
                }
                self.close_start();
                self.error(format!("'{}': {:#}", truncate(&server.label(), 40), e));
            }
            Msg::Disconnected(result) => {
                self.busy = None;
                if self.remember(Alive::look()).is_none() {
                    self.detach();
                }
                self.status = None;
                if let Some((_, Some(warning))) = self.check(result) {
                    self.error(format!("Disconnected. {}", warning));
                }
            }
            Msg::Alive(now) => {
                self.handle_alive(now);
                self.load_usage();
                self.reload_changes();
                if !self.monitored {
                    self.update_due_subs();
                }
            }
            Msg::Traffic(generation, totals) => {
                if generation == self.traffic_generation.load(Ordering::Relaxed) {
                    let old = self.traffic.speed;
                    self.traffic.update(totals);
                    self.dirty |= self.traffic.speed != old;
                }
            }
            Msg::Latency(id, result) => self.handle_latency(id, result),
            Msg::LatencyDone => {
                self.handle_latency_done();
                self.continue_waiting();
            }
            Msg::Measuring(message) => self.info(message),
            Msg::MeasuringDone(result) => {
                self.measuring = false;
                self.turn_on(Column::Speed);
                self.check(result);
                self.reload_or_report();
                self.continue_waiting();
            }
            Msg::Installed(component, version) => {
                self.components[component as usize].installed = version;
            }
            Msg::Available(component, result) => {
                if !self.is_installing(component) {
                    self.components[component as usize].progress = None;
                }
                self.components[component as usize].available = self.check(result);
            }
            Msg::Progress(component, message) => {
                self.components[component as usize].progress = Some(message);
            }
            Msg::InstallDone(component, result) => {
                self.end_install(component, result);
                self.start_install();
                // Installing a core also fetches missing geo files
                self.detect_installed(component);
                self.detect_installed(Component::Geo);
                self.continue_waiting();
            }
            Msg::SubUpdated(name, Ok(update)) => {
                let text = format!("'{}': {}", name, count_of(update.servers, "server"));
                app_logger::info("sub_update", &text);
                match update.warning() {
                    Some(warning) => self.error(format!("{}. F chooses another one", warning)),
                    None => self.notify(text),
                }
            }
            Msg::SubUpdated(name, Err(e)) => self.error(format!("'{}': {:#}", name, e)),
            Msg::SubsDone => {
                self.updating_subs = false;
                self.reload_or_report();
                self.continue_start();
            }
            Msg::RulesetUpdated(result) => self.ruleset_updated(result),
            Msg::Notice(result) => {
                self.reload_changes();
                if let Some(message) = self.check(result) {
                    self.notify(message);
                }
            }
        }
    }
}

fn list_versions() -> [Option<SystemTime>; 4] {
    [
        paths::servers_file(),
        paths::subscriptions_file(),
        paths::config_file(),
        paths::routing_file(),
    ]
    .map(modified)
}

fn modified(path: std::path::PathBuf) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

pub fn count_of(count: usize, what: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{} {}{}", count, what, plural)
}

/// The path of an existing file, typed or dropped on the window. Terminals then paste its path,
/// in quotes or with a backslash before special characters.
fn dropped_file(text: &str) -> Option<String> {
    let text = text.trim();
    let quoted = ['\'', '"']
        .iter()
        .find_map(|q| text.strip_prefix(*q)?.strip_suffix(*q));
    let path = match quoted {
        Some(path) => path.to_string(),
        None if cfg!(windows) => text.to_string(),
        None => {
            let mut chars = text.chars();
            let mut next = || match chars.next() {
                Some('\\') => chars.next(),
                c => c,
            };
            std::iter::from_fn(&mut next).collect()
        }
    };
    let path = match (path.strip_prefix("~/"), std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest).to_string_lossy().into_owned(),
        _ => path,
    };
    std::path::Path::new(&path).is_file().then_some(path)
}

/// Recognizes a single core outbound, or a complete sing-box config. Xray outbounds with a
/// server address are imported as normal servers instead, which can then be edited.
fn raw_config(text: &str) -> Option<(CoreType, serde_json::Value)> {
    let json: serde_json::Value = serde_json::from_str(text.trim()).ok()?;
    let first = json["outbounds"].get(0).unwrap_or(&json);
    if first["type"].is_string() && json.get("address").is_none() {
        return Some((CoreType::Singbox, json));
    }
    let is_xray = json["protocol"].is_string() || json["outbounds"].is_array();
    (is_xray && config_parser::parse(text).is_err()).then_some((CoreType::Xray, json))
}

/// Ids of the servers that were typed into the chain fields of a form.
fn chain_ids(form: &Form, of: &str) -> Result<(Option<String>, Option<String>)> {
    let id = |path, label| {
        let query = form.changed(path).filter(|query| !query.is_empty());
        let id = query.map(|query| storage::find_chain_server(query, of));
        id.transpose().context(label)
    };
    Ok((id("via", "Connect through")?, id("exit", "Exit server")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_file_is_found_by_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("my wg.conf");
        std::fs::write(&file, "").unwrap();
        let path = file.to_str().unwrap();
        let mut forms = vec![format!("'{path}'"), format!("\"{path}\" ")];
        if cfg!(unix) {
            forms.push(format!("{} ", path.replace(' ', "\\ ")));
        }
        for text in forms {
            assert_eq!(dropped_file(&text).as_deref(), Some(path), "{text}");
        }
        assert_eq!(dropped_file("vless://id@h:1#x"), None);
        assert_eq!(dropped_file("[Interface]\n[Peer]"), None);
    }

    #[test]
    fn window_follows_the_cursor() {
        let mut cursor = Cursor::default();
        assert_eq!(cursor.window(3, 10), 0..3);
        cursor.step(-1, 10);
        assert_eq!(cursor.window(3, 10), 7..10);
        cursor.page(-100, 10);
        assert_eq!(cursor.window(3, 10), 0..3);
        assert_eq!(cursor.window(3, 0), 0..0);
        cursor.selected = 5;
        assert_eq!(cursor.window(3, 10), 3..6);
        assert_eq!(cursor.window(20, 10), 0..10);
    }

    #[test]
    fn speed_is_the_difference_per_second() {
        let mut traffic = Traffic::default();
        traffic.update((1000, 5000));
        assert_eq!(traffic.speed, (0, 0));
        traffic.totals = Some(((1000, 5000), Instant::now() - Duration::from_secs(2)));
        traffic.update((3000, 25000));
        assert!(
            (900..=1000).contains(&traffic.speed.0),
            "{:?}",
            traffic.speed
        );
        assert!((9000..=10000).contains(&traffic.speed.1));
        traffic.update((0, 0));
        assert_eq!(traffic.speed, (0, 0));
    }

    #[test]
    fn installs_wait_in_line() {
        let mut app = App::empty(AppConfig::default());
        app.installs.push_back((Component::Geo, false));
        assert!(app.install(Component::Xray, false));
        assert!(!app.install(Component::Xray, true));
        assert!(!app.install(Component::Geo, false));
        assert!(app.install(Component::Singbox, false));
        let progress = |app: &App| app.components[Component::Xray as usize].progress.clone();
        assert!(progress(&app).unwrap().starts_with("Waiting"));

        app.end_install(Component::Geo, Err(anyhow::anyhow!("no internet")));
        let line: Vec<Component> = app.installs.iter().map(|i| i.0).collect();
        assert_eq!(line, [Component::Xray, Component::Singbox]);
        assert!(matches!(&app.status, Some(Status::Error(e)) if e.contains("no internet")));
    }

    #[test]
    fn only_servers_without_a_core_wait_for_it() {
        let mut app = App::empty(AppConfig::default());
        app.installs.push_back((Component::Geo, false));
        app.components[Component::Geo as usize].progress = Some("Downloading".to_string());
        let servers = ["ready", "waits"].map(|name| {
            let mut server = ProfileItem::new(ConfigType::VLESS, "h".into(), 1);
            server.remarks = name.into();
            server
        });
        let missing = || {
            vec![Missing {
                core: CoreType::Singbox,
                reason: "'waits' needs sing-box".into(),
                server_ids: vec![servers[1].id.clone()],
            }]
        };
        let ready = app.put_off(servers.to_vec(), missing(), None);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].remarks, "ready");
        assert!(app.is_installing(Component::Singbox));
        assert!(!app.is_testing() && app.waiting_text().is_some());

        app.put_off(servers.to_vec(), missing(), None);
        assert_eq!(app.waiting.len(), 1);

        assert!(app.is_waiting(&servers[1].id) && !app.is_waiting(&servers[0].id));

        assert!(app
            .put_off(servers.to_vec(), missing(), Some(None))
            .is_empty());
        assert_eq!(app.installs.len(), 2);
        assert!(app.forget_choices());
        assert!(!app.forget_choices());
    }

    #[test]
    fn raw_configs_are_told_apart_from_servers() {
        let core = |text| raw_config(text).map(|r| r.0);
        assert_eq!(
            core(r#"{"type":"vless","server":"h"}"#),
            Some(CoreType::Singbox)
        );
        assert_eq!(
            core(r#"{"outbounds":[{"type":"direct"}]}"#),
            Some(CoreType::Singbox)
        );
        assert_eq!(core(r#"{"protocol":"freedom"}"#), Some(CoreType::Xray));
        let server = r#"{"protocol":"trojan","settings":{"address":"h","port":1,"password":"p"}}"#;
        assert_eq!(core(server), None);
        assert_eq!(core("vless://x"), None);
    }
}
