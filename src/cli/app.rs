use crate::models::app_config::OutputFormat;
use crate::models::profile::SortMode;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

const FOR_SCRIPTS: &str = "\
For scripts and AI agents:
  --output json prints exactly one JSON document, also for errors:
  {\"error\": {\"code\", \"message\", \"hint\", \"matches\"}}. Progress goes to stderr.

  v2rayr import - < links.txt      add servers
  v2rayr connect --fastest         test all servers, use the best one
  v2rayr status --check            does it work? (exit code)
  v2rayr logs -n 50                sites, the way they went, failures
  v2rayr logs --app                what v2rayr itself did

  Exit codes: 0 works, 1 error, 2 wrong arguments, 3 not connected,
  4 connected but no traffic, 5 not found or ambiguous, 6 no internet";

#[derive(Parser)]
#[command(name = "v2rayr", about = "Terminal-based V2Ray/Xray client")]
#[command(version, propagate_version = true, after_help = FOR_SCRIPTS)]
pub struct Cli {
    /// Without a command, the interactive TUI opens
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Output format
    #[arg(long, global = true, default_value = "table")]
    pub output: OutputFormat,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Manage servers
    Server {
        #[command(subcommand)]
        command: ServerCommands,
    },

    /// Manage subscriptions
    Sub {
        #[command(subcommand)]
        command: SubCommands,
    },

    /// Connect to a server
    Connect {
        /// Server ID or name (uses active server if not specified)
        server: Option<String>,

        /// Test all servers first and use the fastest one
        #[arg(long, conflicts_with = "server")]
        fastest: bool,

        /// Only test the servers of this subscription
        #[arg(long, requires = "fastest")]
        sub: Option<String>,

        /// SOCKS proxy port
        #[arg(long)]
        socks_port: Option<u16>,

        /// HTTP proxy port
        #[arg(long)]
        http_port: Option<u16>,

        /// Share the proxy with the local network, see inbound.lan_password
        #[arg(long)]
        allow_lan: bool,

        /// Set system proxy
        #[arg(long)]
        system_proxy: bool,

        /// Stay in the terminal with live logs; Ctrl+C disconnects
        #[arg(long)]
        follow: bool,
    },

    /// Disconnect from current server
    Disconnect,

    /// Show connection status
    Status {
        /// Keep showing state, delay and traffic until Ctrl+C
        #[arg(long)]
        watch: bool,

        /// Exit with 0 only if the connection works, see `v2rayr --help`
        #[arg(long, conflicts_with = "watch")]
        check: bool,
    },

    /// Reconnect to current server
    Reconnect,

    /// Set or clear the system proxy
    Proxy {
        #[arg(value_enum, default_value = "status")]
        action: Toggle,
    },

    /// Update v2rayr itself
    Update {
        /// Do this automatically, once a day while connected
        #[arg(long, value_enum)]
        auto: Option<Toggle>,
    },

    /// Watch the connection in the background (started by `connect`)
    #[command(hide = true)]
    Monitor,

    /// Run TUN and block what goes past it, with administrator rights (started by `connect`)
    #[command(hide = true)]
    Guard {
        /// Only let everything out again
        #[arg(long)]
        lift: bool,

        #[arg(long, required_unless_present = "lift")]
        singbox: Option<PathBuf>,

        #[arg(long, required_unless_present = "lift")]
        config: Option<PathBuf>,

        /// Port of the SSH server on this computer, besides 22
        #[arg(long)]
        ssh_port: Option<u16>,

        /// Go on when TUN does not start at once
        #[arg(long)]
        stay: bool,
    },

    /// Connect automatically at boot or login
    Autostart {
        #[arg(value_enum, default_value = "status")]
        action: AutostartArg,
    },

    /// Switch to a different server
    Switch {
        /// Server ID or name
        server: String,
    },

    /// Choose servers that take over when the connected one stops answering
    ///
    /// The 1st server is the one you connect to. The 2nd, the 3rd and so on are used in this
    /// order. Without a subcommand they are only shown.
    Fallback {
        #[command(subcommand)]
        command: Option<FallbackCommands>,
    },

    /// Import share links and files
    Import {
        /// Share links (vmess, vless, ss, trojan, hy2, tuic, anytls, wireguard, socks), files such as
        /// WireGuard's .conf, or - for stdin
        uris: Vec<String>,

        /// Import from clipboard
        #[arg(long)]
        clipboard: bool,

        /// Import from file
        #[arg(long)]
        file: Option<String>,
    },

    /// Export share links
    Export {
        /// Server IDs or names
        servers: Vec<String>,

        /// Export all servers
        #[arg(long)]
        all: bool,

        /// Show QR codes for scanning with a phone
        #[arg(long)]
        qr: bool,
    },

    /// Manage the xray and sing-box cores
    Core {
        #[command(subcommand)]
        command: CoreCommands,
    },

    /// Manage app configuration
    Config {
        #[command(subcommand)]
        command: ConfigCommands,
    },

    /// Manage routing rules
    Routing {
        #[command(subcommand)]
        command: RoutingCommands,
    },

    /// Launch interactive TUI
    Tui,

    /// Test server speed
    Speed {
        #[command(subcommand)]
        command: SpeedCommands,
    },

    /// Show which sites were opened and which way they went, or what v2rayr did
    Logs {
        /// Messages of v2rayr itself: connects, errors, updates
        #[arg(long)]
        app: bool,

        /// Number of lines
        #[arg(short = 'n', long, default_value_t = 30)]
        lines: usize,

        /// Keep showing new lines until Ctrl+C
        #[arg(short, long)]
        follow: bool,
    },

    /// Check external IP address
    Ip {
        /// Check without proxy (show real IP)
        #[arg(long)]
        direct: bool,
    },
}

#[derive(Subcommand)]
pub enum ServerCommands {
    /// List all servers
    List {
        /// Filter by subscription ID/name or server ID
        #[arg(long)]
        sub: Option<String>,
    },

    /// Add a new server
    Add {
        /// Protocol type
        #[arg(value_enum)]
        protocol: ProtocolArg,

        /// Server address
        #[arg(long)]
        address: String,

        /// Server port
        #[arg(long)]
        port: u16,

        /// Password, VMess/VLESS UUID, or WireGuard private key
        #[arg(long, default_value = "")]
        password: String,

        /// User name (SOCKS and HTTP)
        #[arg(long)]
        username: Option<String>,

        /// TUIC UUID
        #[arg(long)]
        uuid: Option<String>,

        /// VLESS flow (e.g. xtls-rprx-vision)
        #[arg(long)]
        flow: Option<String>,

        /// WireGuard interface address (e.g. 10.0.0.2/32)
        #[arg(long)]
        wg_address: Option<String>,

        /// Skip certificate verification
        #[arg(long)]
        insecure: bool,

        /// Remarks/label
        #[arg(long)]
        remarks: Option<String>,

        /// Network type
        #[arg(long, default_value = "tcp", value_parser = [
            "tcp", "ws", "grpc", "h2", "httpupgrade", "xhttp", "kcp", "quic",
        ])]
        network: String,

        /// TLS mode
        #[arg(long, default_value = "none", value_parser = ["none", "tls", "reality"])]
        tls: String,

        /// SNI
        #[arg(long)]
        sni: Option<String>,

        /// Encryption method (for Shadowsocks)
        #[arg(long)]
        method: Option<String>,

        /// WebSocket/HTTP path or gRPC service name
        #[arg(long)]
        path: Option<String>,

        /// Host header
        #[arg(long)]
        host: Option<String>,

        /// ALPN
        #[arg(long)]
        alpn: Option<String>,

        /// TLS fingerprint
        #[arg(long)]
        fingerprint: Option<String>,

        /// Reality public key
        #[arg(long)]
        public_key: Option<String>,

        /// Reality short ID
        #[arg(long)]
        short_id: Option<String>,
    },

    /// Remove servers
    Rm {
        /// Server IDs or names
        #[arg(required = true)]
        servers: Vec<String>,
    },

    /// Change one field of a server, e.g. `server set DE remarks Berlin`
    #[command(after_help = "\
Common fields: remarks, address, port, password, network, stream_security, sni, host, path,
flow, allow_insecure, mux_enabled, core_override (xray or singbox), via (dial through
another server) and exit (a last server behind this one). For a group, via and exit count
for all its members. `server show --output json` lists all fields that are set. An empty value
clears a field.")]
    Set {
        /// Server ID or name
        server: String,
        /// Field name, see below
        field: String,
        /// New value, "" clears the field
        value: String,
    },

    /// Create a group that always uses its fastest server
    Group {
        /// Group name
        name: String,

        /// Member server IDs or names, comma-separated
        #[arg(long, value_delimiter = ',', required_unless_present = "sub")]
        members: Vec<String>,

        /// Use all servers of a subscription, also after updates
        #[arg(long)]
        sub: Option<String>,
    },

    /// Remove duplicate servers
    Dedupe,

    /// Sort the server list and store the new order
    Sort {
        #[arg(value_enum)]
        by: SortMode,
    },

    /// Test all servers and remove those that do not answer
    ///
    /// The active server, your fallback servers, groups, and servers that could not be tested
    /// are kept, and nothing is removed when no server answers at all.
    Prune {
        /// Remove them without asking
        #[arg(long, short)]
        yes: bool,

        /// Only show what would be removed
        #[arg(long)]
        dry_run: bool,
    },

    /// Show server details
    Show {
        /// Server ID or name
        server: String,
    },

    /// Print the core config generated for a server
    Config {
        /// Server ID or name
        server: String,

        /// Show the config of the TUN process instead
        #[arg(long)]
        tun: bool,
    },

    /// Set a server as active
    Select {
        /// Server ID or name
        server: String,
    },
}

#[derive(Subcommand)]
pub enum FallbackCommands {
    /// Show the servers in their order
    List,

    /// Let the chosen servers take over
    On,

    /// Stay with the 1st server, also while it does not answer. The list is kept
    Off,

    /// Choose the 2nd server, the 3rd and so on, instead of those chosen before
    Set {
        /// Server IDs or names in their order
        #[arg(required = true)]
        servers: Vec<String>,
    },

    /// Put servers at the end of the list
    Add {
        /// Server IDs or names in their order
        #[arg(required = true)]
        servers: Vec<String>,
    },

    /// Take servers out of the list
    Rm {
        /// Server IDs or names
        #[arg(required = true)]
        servers: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum SubCommands {
    /// List subscriptions
    List,

    /// Add a subscription
    Add {
        /// Subscription URL
        url: String,

        /// Remarks/label
        #[arg(long)]
        remarks: Option<String>,

        /// Filter regex for server names
        #[arg(long)]
        filter: Option<String>,

        /// Minutes between automatic updates
        #[arg(long)]
        interval: Option<u64>,

        /// User agent to send when updating
        #[arg(long)]
        user_agent: Option<String>,
    },

    /// Change one field of a subscription
    #[command(after_help = "\
Fields: remarks, url, enabled, filter, user_agent, auto_update_interval (minutes), note,
more_urls (further addresses, separated by commas), headers (JSON object with HTTP headers),
via (dial all its servers through another server) and exit (a last server behind them).
An empty value clears a field.")]
    Set {
        /// Subscription ID or name
        sub: String,
        /// Field name, see below
        field: String,
        /// New value, "" clears the field
        value: String,
    },

    /// Remove a subscription
    Rm {
        /// Subscription ID or name
        sub: String,
    },

    /// Update subscription(s)
    Update {
        /// Subscription ID or name (update all if not specified)
        sub: Option<String>,

        /// Update all subscriptions, including disabled ones
        #[arg(long)]
        all: bool,

        /// Only update subscriptions whose update interval has passed (for cron)
        #[arg(long, conflicts_with_all = ["sub", "all"])]
        due: bool,

        /// Only go through the local SOCKS proxy, never directly
        #[arg(long)]
        proxy: bool,
    },

    /// Show subscription details
    Show {
        /// Subscription ID or name
        sub: String,
    },
}

#[derive(Subcommand)]
pub enum CoreCommands {
    /// Show xray-core version
    Version,

    /// Install xray-core
    Install {
        /// Release tag, or 'latest' (default: the version tested with this release)
        #[arg(long)]
        tag: Option<String>,
    },

    /// Show xray-core binary path
    Path,

    /// Update geo data files (geoip.dat and geosite.dat)
    UpdateGeo,

    /// Show sing-box version
    SingboxVersion,

    /// Install sing-box
    InstallSingbox {
        /// Release tag, or 'latest' (default: the version tested with this release)
        #[arg(long)]
        tag: Option<String>,
    },

    /// Show sing-box binary path
    SingboxPath,
}

#[derive(Subcommand)]
pub enum ConfigCommands {
    /// Show current configuration
    Show,

    /// Set a configuration value
    Set {
        /// Config key (dot-notation, e.g. inbound.socks_port)
        key: String,
        /// Config value
        value: String,
    },

    /// Reset configuration to defaults
    Reset,

    /// Show config directory path
    Path,

    /// Backup all config to a JSON file
    Backup {
        /// Output file path
        path: String,
    },

    /// Restore all config from a backup JSON file
    Restore {
        /// Backup file path
        path: String,
    },
}

#[derive(Subcommand)]
pub enum RoutingCommands {
    /// Show a routing ruleset and its rules
    Show {
        /// Ruleset ID or name (default: the active one)
        ruleset: Option<String>,
    },

    /// Set active routing ruleset
    Set {
        /// Ruleset ID or name
        ruleset: String,
    },

    /// List all routing rulesets
    List,

    /// Create a ruleset
    Create {
        /// Name of the new ruleset
        name: String,

        /// Start with the rules of this ruleset (ID or name)
        #[arg(long)]
        copy_from: Option<String>,

        #[command(flatten)]
        fields: RulesetFields,
    },

    /// Change the settings of a ruleset
    Edit {
        /// Ruleset ID or name
        ruleset: String,

        #[command(flatten)]
        fields: RulesetFields,
    },

    /// Change the place of a ruleset in the list
    Move {
        /// Ruleset ID or name
        ruleset: String,
        to: Place,
    },

    /// Rename a ruleset
    Rename {
        /// Ruleset ID or name
        ruleset: String,
        /// New name
        name: String,
    },

    /// Delete a ruleset. A built-in one gets its original rules back instead
    Delete {
        /// Ruleset ID or name
        ruleset: String,
    },

    /// Import rulesets from JSON, also in v2rayN's format
    Import {
        /// File or URL
        #[arg(required_unless_present = "clipboard")]
        source: Option<String>,

        /// Import from clipboard
        #[arg(long, conflicts_with = "source")]
        clipboard: bool,

        /// Name for a list of rules that has none
        #[arg(long)]
        name: Option<String>,

        /// Replace the rules of this ruleset (ID or name) instead of making a new one
        #[arg(long, conflicts_with = "name")]
        into: Option<String>,

        /// Keep the rules that are there and put the new ones behind them
        #[arg(long, requires = "into")]
        append: bool,
    },

    /// Replace the rules of a ruleset with the current ones from its address
    Update {
        /// Ruleset ID or name (default: the active one)
        ruleset: Option<String>,
    },

    /// Export a ruleset as JSON
    Export {
        /// Ruleset ID or name (default: the active one)
        ruleset: Option<String>,

        /// Write to this file
        #[arg(long)]
        file: Option<String>,

        /// Copy to clipboard
        #[arg(long, conflicts_with = "file")]
        clipboard: bool,
    },

    /// Add a routing rule
    #[command(name = "rule-add")]
    RuleAdd {
        /// Where it goes: proxy, direct, block, or a server or group (name, number or ID)
        #[arg(long)]
        outbound: String,

        #[command(flatten)]
        fields: RuleFields,

        /// Index of the new rule (default: at the end). The first matching rule wins
        #[arg(long)]
        at: Option<usize>,

        /// Ruleset ID or name (default: the active one)
        #[arg(long)]
        ruleset: Option<String>,
    },

    /// Change parts of a routing rule, an empty value removes a condition
    #[command(name = "rule-edit")]
    RuleEdit {
        /// Rule index (0-based, as shown in 'routing show')
        index: usize,

        /// Where it goes: proxy, direct, block, or a server or group (name, number or ID)
        #[arg(long)]
        outbound: Option<String>,

        #[command(flatten)]
        fields: RuleFields,

        /// Ruleset ID or name (default: the active one)
        #[arg(long)]
        ruleset: Option<String>,
    },

    /// Move a routing rule to another position
    #[command(name = "rule-move")]
    RuleMove {
        /// Rule index (0-based, as shown in 'routing show')
        from: usize,
        /// Its new index
        to: usize,

        /// Ruleset ID or name (default: the active one)
        #[arg(long)]
        ruleset: Option<String>,
    },

    /// Turn a routing rule on
    #[command(name = "rule-enable")]
    RuleEnable {
        /// Rule index (0-based, as shown in 'routing show')
        index: usize,

        /// Ruleset ID or name (default: the active one)
        #[arg(long)]
        ruleset: Option<String>,
    },

    /// Turn a routing rule off without removing it
    #[command(name = "rule-disable")]
    RuleDisable {
        /// Rule index (0-based, as shown in 'routing show')
        index: usize,

        /// Ruleset ID or name (default: the active one)
        #[arg(long)]
        ruleset: Option<String>,
    },

    /// Remove a routing rule by index
    #[command(name = "rule-rm")]
    RuleRm {
        /// Rule index (0-based, as shown in 'routing show')
        index: usize,

        /// Ruleset ID or name (default: the active one)
        #[arg(long)]
        ruleset: Option<String>,
    },
}

#[derive(clap::Args)]
pub struct RulesetFields {
    /// Where traffic goes that no rule matches: proxy, direct, block, or a server or group
    #[arg(long = "final")]
    pub final_outbound: Option<String>,

    /// Domain strategy of this ruleset, an empty value uses the general setting
    #[arg(long)]
    pub domain_strategy: Option<String>,

    /// Address of the rules, for 'routing update'. An empty value removes it
    #[arg(long)]
    pub url: Option<String>,
}

#[derive(clap::Args)]
pub struct RuleFields {
    /// Name of the rule
    #[arg(long)]
    pub name: Option<String>,

    /// Domain patterns (comma-separated, e.g. "geosite:google,domain:example.com")
    #[arg(long)]
    pub domain: Option<String>,

    /// IP patterns (comma-separated, e.g. "geoip:us,0.0.0.0/8")
    #[arg(long)]
    pub ip: Option<String>,

    /// Port or port range (e.g. "80,443" or "1000-2000")
    #[arg(long)]
    pub port: Option<String>,

    /// Protocol filter (comma-separated, e.g. "http,bittorrent")
    #[arg(long)]
    pub protocol: Option<String>,

    /// Network filter (tcp, udp, tcp,udp)
    #[arg(long)]
    pub network: Option<String>,

    /// Programs (comma-separated): names, paths, or folders ending with a slash
    #[arg(long)]
    pub process: Option<String>,

    /// Ports the traffic comes in at (comma-separated): socks, http, lan
    #[arg(long)]
    pub inbound: Option<String>,

    /// Use the rule only for: routing, or dns (where its domains are looked up)
    #[arg(long)]
    pub use_for: Option<String>,
}

#[derive(Subcommand)]
pub enum SpeedCommands {
    /// Latency test (TCP ping, or a real request with --real)
    Ping {
        /// Server ID or name
        server: Option<String>,

        /// Test all servers
        #[arg(long)]
        all: bool,

        /// Send a real HTTP request through each server
        #[arg(long)]
        real: bool,

        /// Number of pings
        #[arg(long, default_value = "3")]
        count: u32,

        /// Timeout in milliseconds
        #[arg(long, default_value = "3000")]
        timeout: u64,
    },

    /// Download speed test of the current connection, or of the given servers
    ///
    /// Servers are measured one after another, for at most 10 seconds each and without
    /// touching the connection. Each one uses up to 25 MB of data.
    Test {
        /// Server IDs or names
        servers: Vec<String>,

        /// All servers, except those that failed their last test
        #[arg(long, conflicts_with = "servers")]
        all: bool,

        /// Custom test URL
        #[arg(long)]
        url: Option<String>,

        /// SOCKS port to test through (defaults to config value)
        #[arg(long, conflicts_with_all = ["servers", "all"])]
        socks_port: Option<u16>,
    },
}

#[derive(Clone, clap::ValueEnum)]
pub enum Place {
    Up,
    Down,
    Top,
    Bottom,
}

#[derive(Clone, clap::ValueEnum)]
pub enum Toggle {
    On,
    Off,
    Status,
}

#[derive(Clone, clap::ValueEnum)]
pub enum AutostartArg {
    /// At boot, or at login without administrator rights
    On,
    Off,
    /// When you log in
    Login,
    /// Before anyone logs in, needs administrator rights once
    Boot,
    Status,
}

#[derive(Clone, clap::ValueEnum)]
pub enum ProtocolArg {
    Vmess,
    Vless,
    Ss,
    Trojan,
    Socks,
    Http,
    Hysteria2,
    Tuic,
    Anytls,
    Wireguard,
}
