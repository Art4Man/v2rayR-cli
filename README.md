# v2rayr

A terminal-based V2Ray/Xray client for macOS, Linux, and Windows, inspired by [v2rayN](https://github.com/2dust/v2rayN). Manage proxy servers, subscriptions, and connections from a CLI or an interactive TUI, no GUI required.

**[Website and documentation](https://art4man.github.io/v2rayR-cli/)**

<img src="docs/public/screenshots/tui-servers.png" width="800" alt="The v2rayr terminal interface, connected to a demo server: connection state and speed on top, the server list below">

## Features

- **Interactive TUI**: the state of the connection is always on top, `?` lists and searches everything you can do
- **Full CLI**: every operation is scriptable, with `table`, `json` and `plain` output
- **Two cores**: [Xray-core](https://github.com/XTLS/Xray-core) and [sing-box](https://github.com/SagerNet/sing-box), chosen automatically, globally or per server
- **Protocols**: VMess, VLESS (Reality, xtls-rprx-vision), Shadowsocks, Trojan, SOCKS, HTTP, Hysteria2, TUIC, WireGuard, AnyTLS
- **Transports**: TCP, WebSocket, gRPC, HTTP/2, HTTPUpgrade, XHTTP, mKCP, QUIC
- **Import and export**: share links, WireGuard files, QR codes, SIP008, v2rayN and Xray JSON, clipboard paste
- **Subscriptions**: automatic updates, regex filter, own user agent, direct or through the proxy, quota and expiry date
- **Server groups and chains**: a group always uses its fastest server; a server can dial through another one
- **Routing**: rule/global/direct modes, presets (bypass China/Iran/Russia, global proxy), own routes with rules for sites, addresses, ports and programs, import from v2rayN
- **TUN mode**: system-wide proxying on macOS, Linux and Windows, provided by sing-box. It can stay on while you switch servers
- **Fallback servers**: choose a 2nd and a 3rd server that take over when the first one stops answering, or let v2rayr use any that works
- **Kill switch**: if the connection drops, programs are blocked until it is back instead of using the internet directly
- **Connection monitor**: desktop notifications when the connection drops or returns, restarts a crashed core
- **System proxy**: macOS, Windows, GNOME and KDE
- **Tests**: TCP ping, real delay through the server, download speed of the connection or of many servers
- **Autostart**: connect when the computer boots or when you log in, `v2rayr autostart on` or in the Settings tab
- **Core installer**: downloads the tested core versions on the first connect and checks their SHA-256
- **Self-update**: `v2rayr update`, or automatically once a day if you turn it on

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

Archives, the offline archive for networks where GitHub is blocked, and building from source are described in [Installation](docs/installation.md).

## Quick start

```sh
v2rayr
```

Paste a share link or a subscription address and press `Enter`. v2rayr downloads the core, tests the servers and connects to the fastest one. `?` lists everything you can do, `F1` opens the help, and `q` closes the window while the connection stays up.

The same with commands:

```sh
v2rayr sub add https://example.com/sub   # or: v2rayr import "vless://..."
v2rayr connect --fastest --system-proxy
v2rayr status
v2rayr disconnect
```

## Screenshots

A 2nd and a 3rd server take over when the connected one stops answering (`F`):

<img src="docs/public/screenshots/tui-fallback.png" width="800" alt="Choosing the 3rd server: the order stands above the server list, the places below it">

The log shows which sites were opened and which way they went (`l`):

<img src="docs/public/screenshots/tui-log.png" width="800" alt="The log view: visited sites, each marked as through the server or direct">

Every action in one searchable list (`?`):

<img src="docs/public/screenshots/tui-actions.png" width="800" alt="The list of all actions with their keys, for the selected server and for all servers">

The same from the command line:

<img src="docs/public/screenshots/cli.png" width="800" alt="Output of v2rayr status and v2rayr server list in a terminal">

## Benchmark

v2rayr 0.2.0 and v2rayN 7.25.6 on Linux, with the same Xray core:

| | v2rayN | v2rayr |
|---|---|---|
| Start | 1.9 s | 0.01 s |
| Memory, connected, app open | 242 to 336 MB | 7.5 MB |
| Memory, connected, in the background | 243 MB | 5.6 MB |
| Download speed | the same | the same |

Memory is without the core, which needs another 16 to 35 MB with either app. All numbers, the method, and where v2rayN is better: [Benchmark](docs/benchmark.md).

## Documentation

| | |
|---|---|
| **Get started** | [Quickstart](docs/quickstart.md) · [Installation](docs/installation.md) · [How it works](docs/how-it-works.md) |
| **Guides** | [Terminal interface](docs/guides/tui.md) · [Servers](docs/guides/servers.md) · [Subscriptions](docs/guides/subscriptions.md) · [Routing](docs/guides/routing.md) · [System proxy, TUN and LAN](docs/guides/proxy-modes.md) · [Reliability](docs/guides/reliability.md) · [Automation](docs/guides/automation.md) |
| **Reference** | [Commands](docs/reference/commands.md) · [Settings](docs/reference/settings.md) · [Files and environment](docs/reference/files.md) · [Benchmark](docs/benchmark.md) |
| **Help** | [Troubleshooting](docs/troubleshooting.md) |

## Building

```sh
cargo build            # debug build
cargo build --release  # release build
cargo test             # run tests
cargo clippy           # lint
```

Tests that run the real cores are ignored by default, see `tests/cores.rs`. After changing a command or a setting, update the reference pages with `V2RAYR_WRITE_DOCS=1 cargo test docs`.

## License

[GPL-3.0](https://www.gnu.org/licenses/gpl-3.0.html)
