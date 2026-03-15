use crate::models::app_config::OutputFormat;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "v2rayr", about = "Terminal-based V2Ray/Xray client")]
#[command(version, propagate_version = true)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,

    /// Output format
    #[arg(long, global = true, default_value = "table")]
    pub output: OutputFormat,

    /// Verbose output
    #[arg(short, long, global = true)]
    pub verbose: bool,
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

        /// SOCKS proxy port
        #[arg(long)]
        socks_port: Option<u16>,

        /// HTTP proxy port
        #[arg(long)]
        http_port: Option<u16>,

        /// Allow LAN connections
        #[arg(long)]
        allow_lan: bool,

        /// Set system proxy
        #[arg(long)]
        system_proxy: bool,
    },

    /// Disconnect from current server
    Disconnect,

    /// Show connection status
    Status,

    /// Reconnect to current server
    Reconnect,

    /// Switch to a different server
    Switch {
        /// Server ID or name
        server: String,
    },

    /// Import share links
    Import {
        /// Share link URIs (vmess://, vless://, ss://, trojan://)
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
    },

    /// Manage xray-core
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

        /// Password/UUID
        #[arg(long)]
        password: String,

        /// Remarks/label
        #[arg(long)]
        remarks: Option<String>,

        /// Network type
        #[arg(long, default_value = "tcp")]
        network: Option<String>,

        /// TLS mode
        #[arg(long, default_value = "none")]
        tls: Option<String>,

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

    /// Remove a server
    Rm {
        /// Server ID or name
        server: String,
    },

    /// Show server details
    Show {
        /// Server ID or name
        server: String,
    },

    /// Set a server as active
    Select {
        /// Server ID or name
        server: String,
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

        /// Update all subscriptions
        #[arg(long)]
        all: bool,

        /// Route request through local SOCKS proxy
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
        /// Specific version tag (e.g., v1.8.0)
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
        /// Specific version tag (e.g., v1.8.0)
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
    /// Show active routing ruleset and its rules
    Show,

    /// Set active routing ruleset
    Set {
        /// Ruleset ID or name
        ruleset: String,
    },

    /// List all routing rulesets
    List,

    /// Add a routing rule to the active ruleset
    #[command(name = "rule-add")]
    RuleAdd {
        /// Outbound tag: proxy, direct, or block
        #[arg(long)]
        outbound: String,

        /// Domain patterns (comma-separated, e.g. "geosite:google,domain:example.com")
        #[arg(long)]
        domain: Option<String>,

        /// IP patterns (comma-separated, e.g. "geoip:us,0.0.0.0/8")
        #[arg(long)]
        ip: Option<String>,

        /// Port or port range (e.g. "80,443" or "1000-2000")
        #[arg(long)]
        port: Option<String>,

        /// Protocol filter (comma-separated, e.g. "http,bittorrent")
        #[arg(long)]
        protocol: Option<String>,

        /// Network filter (tcp, udp, tcp,udp)
        #[arg(long)]
        network: Option<String>,
    },

    /// Remove a routing rule by index from the active ruleset
    #[command(name = "rule-rm")]
    RuleRm {
        /// Rule index (0-based, as shown in 'routing show')
        index: usize,
    },
}

#[derive(Subcommand)]
pub enum SpeedCommands {
    /// TCP ping (latency test)
    Ping {
        /// Server ID or name
        server: Option<String>,

        /// Test all servers
        #[arg(long)]
        all: bool,

        /// Number of pings
        #[arg(long, default_value = "3")]
        count: u32,

        /// Timeout in milliseconds
        #[arg(long, default_value = "3000")]
        timeout: u64,
    },

    /// Download speed test (requires active connection)
    Test {
        /// Custom test URL
        #[arg(long)]
        url: Option<String>,

        /// SOCKS port to test through (defaults to config value)
        #[arg(long)]
        socks_port: Option<u16>,
    },
}

#[derive(Clone, clap::ValueEnum)]
pub enum ProtocolArg {
    Vmess,
    Vless,
    Ss,
    Trojan,
    Socks,
    Http,
}
