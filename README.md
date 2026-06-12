# v2rayR-cli

A terminal-based V2Ray/Xray client for macOS, Linux, and Windows, inspired by [v2rayN](https://github.com/2dust/v2rayN). Manage proxy servers, subscriptions, and connections from a full-featured CLI or an interactive TUI — no GUI required.

## Features

- **Interactive TUI** — ratatui-powered interface with Servers, Subscriptions, Settings, Update, and Logs tabs
- **Full CLI** — every operation scriptable, with `table`, `json`, and `plain` output formats
- **Multi-core** — runs [Xray-core](https://github.com/XTLS/Xray-core) or [sing-box](https://github.com/SagerNet/sing-box) as the proxy engine, selectable globally or per-server
- **Protocols** — VMess, VLESS (incl. Reality / xtls-rprx-vision), Shadowsocks, Trojan, SOCKS, Hysteria2, TUIC
- **Share links** — import/export `vmess://`, `vless://`, `ss://` (SIP002), `trojan://`, `hy2://`, `tuic://`; clipboard paste with auto-detection
- **Subscriptions** — add, update (optionally through the proxy itself), filter with regex, auto-import servers
- **Routing** — rule/global/direct modes, ruleset presets (bypass China/Iran/Russia, global proxy), custom rules
- **TUN mode** — transparent system-wide proxying (macOS `pf`, Linux `iptables`)
- **System proxy** — one-key toggle (macOS `networksetup`, Linux `gsettings`)
- **Speed test** — TCP ping and download speed through the SOCKS proxy, single server or batch
- **Core auto-installer** — downloads xray-core / sing-box and geo data files from GitHub releases

## Installation

### Homebrew (macOS / Linux)

```sh
brew install Art4Man/tap/v2rayr-cli
```

### Shell installer (macOS / Linux)

```sh
curl -LsSf https://github.com/Art4Man/v2rayR-cli/releases/latest/download/v2rayr-cli-installer.sh | sh
```

### PowerShell installer (Windows)

```powershell
powershell -c "irm https://github.com/Art4Man/v2rayR-cli/releases/latest/download/v2rayr-cli-installer.ps1 | iex"
```

### Prebuilt binaries

Download archives for your platform from the [releases page](https://github.com/Art4Man/v2rayR-cli/releases).

### From source

```sh
git clone https://github.com/Art4Man/v2rayR-cli.git
cd v2rayR-cli
cargo install --path .
```

## Quick start

```sh
# Install the proxy core (downloads xray-core + geo data)
v2rayr core install

# Import a server from a share link
v2rayr import "vless://..."

# Or add a subscription and fetch its servers
v2rayr sub add https://example.com/sub --remarks mysub
v2rayr sub update

# List servers and connect
v2rayr server list
v2rayr connect 1

# Check status and your external IP
v2rayr status
v2rayr ip

# Disconnect
v2rayr disconnect
```

Or just launch the TUI and do everything interactively:

```sh
v2rayr tui
```

## TUI keybindings

| Key | Action |
|-----|--------|
| `Tab` | Switch tabs |
| `j`/`k`, `↑`/`↓` | Navigate |
| `c` / `d` | Connect / disconnect |
| `a` / `e` / `x` | Add / edit / delete |
| `Ctrl+V` | Paste share links, v2rayN JSON, or raw configs from clipboard |
| `Ctrl+R` / `Ctrl+T` | Latency test (selected / all servers) |
| `/` | Search servers |
| `s` | Cycle sort (name / latency / protocol) |
| `1` `2` `3` | Routing mode: rule / global / direct |
| `R` | Routing ruleset picker |
| `C` | Cycle proxy core (xray / sing-box) |
| `t` | Toggle TUN mode |
| `u` / `U` | Update subscription (selected / all) |
| `Space` | Enable/disable subscription |
| `q` | Quit |

## CLI commands

```
v2rayr server      Manage servers (list, add, rm, show, select)
v2rayr sub         Manage subscriptions (list, add, rm, update, show)
v2rayr connect     Connect to a server
v2rayr disconnect  Disconnect
v2rayr status      Show connection status
v2rayr switch      Switch to a different server
v2rayr import      Import share links
v2rayr export      Export share links
v2rayr core        Manage proxy cores (install, version, path, update-geo, install-singbox)
v2rayr config      Manage app configuration
v2rayr routing     Manage routing rules
v2rayr speed       Test server speed
v2rayr ip          Check external IP address
v2rayr tui         Launch interactive TUI
```

Add `--output json` to any command for machine-readable output.

## Configuration

Everything lives in `~/.config/v2rayr-cli/`:

| File | Purpose |
|------|---------|
| `servers.json` | Server profiles |
| `subscriptions.json` | Subscription list |
| `config.json` | App settings (ports, routing, DNS, core selection) |
| `xray.pid` | PID of the background proxy process |

## TUN mode

TUN mode routes all system traffic through the proxy transparently. Press `t` in the TUI while connected to toggle it. Requires root privileges; currently supported on macOS (`pf`) and Linux (`iptables`).

## Building

```sh
cargo build            # debug build
cargo build --release  # release build
cargo test             # run tests
cargo clippy           # lint
```

## License

[GPL-3.0](https://www.gnu.org/licenses/gpl-3.0.html)
