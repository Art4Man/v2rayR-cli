# v2rayR-cli

A terminal-based V2Ray/Xray client for macOS, Linux, and Windows, inspired by [v2rayN](https://github.com/2dust/v2rayN). Manage proxy servers, subscriptions, and connections from a CLI or an interactive TUI, no GUI required.

## Features

- **Interactive TUI**: the state of the connection is always on top, `?` lists and searches everything you can do
- **Full CLI**: every operation is scriptable, with `table`, `json` and `plain` output
- **Two cores**: [Xray-core](https://github.com/XTLS/Xray-core) and [sing-box](https://github.com/SagerNet/sing-box), chosen automatically, globally or per server
- **Protocols**: VMess, VLESS (Reality, xtls-rprx-vision), Shadowsocks, Trojan, SOCKS, HTTP, Hysteria2, TUIC, WireGuard, AnyTLS
- **Transports**: TCP, WebSocket, gRPC, HTTP/2, HTTPUpgrade, XHTTP, mKCP, QUIC
- **Import and export**: share links, QR codes, SIP008, v2rayN and Xray JSON, clipboard paste
- **Subscriptions**: automatic updates, regex filter, own user agent, direct or through the proxy, quota and expiry date
- **Server groups and chains**: a group always uses its fastest server; a server can dial through another one
- **Routing**: rule/global/direct modes, presets (bypass China/Iran/Russia, global proxy), own rulesets, import from v2rayN
- **TUN mode**: system-wide proxying on macOS, Linux and Windows, provided by sing-box
- **Connection monitor**: desktop notifications when the connection drops or returns, restarts a crashed core, and can switch to another server when one dies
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

### Prebuilt binaries

Download archives for your platform from the [releases page](https://github.com/Art4Man/v2rayR-cli/releases). The Linux binaries are static and run on every distribution.

### Offline archive

Where GitHub is blocked, get the archive with `offline` in its name from someone who can reach the releases page. It contains v2rayr, Xray and the geo files, so nothing has to be downloaded. Unpack it and run `v2rayr` from that folder. sing-box is not included: TUN mode and servers that need sing-box still download it.

### From source

```sh
git clone https://github.com/Art4Man/v2rayR-cli.git
cd v2rayR-cli
cargo install --path .
```

## Quick start

```sh
# Import a server from a share link
v2rayr import "vless://..."

# Or add a subscription, its servers are fetched right away
v2rayr sub add https://example.com/sub

# List servers and connect. The first time, this downloads the core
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
v2rayr
```

## Knowing whether you are connected

`v2rayr connect` keeps running in the background, also after you close the terminal. It tests the server with a real request and prints whether traffic gets through. From then on a small background monitor:

- shows a desktop notification when you are connected, when the server stops answering, and when it is back
- restarts the core if it crashes, and clears the system proxy if that fails

It can also replace a server that stops answering: turn on "Switch if a server dies" in the Settings tab, or run `v2rayr config set general.auto_switch true`. The monitor then tests your other servers, those of the same subscription first, and moves the connection to the fastest one that works. Ports, system proxy and TUN mode stay as they are. It is off by default because the new server may be in another country.

It ends with `v2rayr disconnect`. On Linux, notifications need `notify-send` (package `libnotify`). Turn them off with `v2rayr config set general.notifications false`.

```sh
v2rayr status            # state, delay, time connected
v2rayr status --watch    # one live line with delay and traffic
v2rayr connect 1 --follow  # stay in the terminal with live logs, Ctrl+C disconnects
```

The monitor requests the test URL (`ping.http_ping_url`) through the proxy every 30 seconds.

## TUI keybindings

| Key | Action |
|---|---|
| `?` | Everything you can do here, with search, and the same as a shell command |
| `F1` | Help tab: first steps, explanations, all commands and setting names |
| `Tab` / `Shift+Tab` | Switch tabs |
| `j`/`k`, arrows, `PgUp`/`PgDn`, `g`/`G` | Move |
| `Enter` / `d` | Connect / disconnect |
| `f` | Test the marked or all shown servers and connect to the fastest |
| `a` / `e` / `x` | Add / edit / delete, `y` confirms |
| `Space` / `A` | Mark a server / all shown servers |
| `n` | Group the marked servers |
| `Ctrl+V` / `y` / `Q` | Paste / copy share link / show QR code |
| `/` / `s` / `O` | Search / change the order / keep this order |
| `D` / `X` | Delete duplicate servers / servers that failed their last test |
| `p` / `P` | Test by opening a page: selected / all |
| `Ctrl+R` / `Ctrl+T` | Test only whether the port answers: selected / all |
| `b` | Download speed of the selected or marked servers, `b` again stops |
| `Ctrl+P` / `i` | Test this connection / which address sites see |
| `1` `2` `3` / `R` | Rule, global, direct / choose and edit rulesets |
| `C` | Core used for this server |
| `t` / `S` | TUN mode / system proxy |
| `u` / `Ctrl+U` / `U` | Update subscription / through the proxy / all |
| `l` / `L` | Log under the list / on the whole screen |
| `q` | Quit, the connection stays up |

## CLI commands

```
v2rayr server      list, add, rm, set, group, dedupe, prune, sort, show, config, select
v2rayr sub         list, add, set, rm, update, show
v2rayr connect     Connect to a server (number, name or ID) or --fastest, --follow for live logs
v2rayr disconnect  Disconnect
v2rayr reconnect   Reconnect with the current settings
v2rayr switch      Switch to a different server
v2rayr status      Show connection status, --watch to keep it on screen
v2rayr proxy       System proxy: on, off, status
v2rayr autostart   Connect automatically: on, off, boot, login, status
v2rayr import      Import share links, a file (--file) or the clipboard (--clipboard)
v2rayr export      Export share links, or QR codes with --qr
v2rayr core        install, install-singbox, update-geo, version, path
v2rayr config      show, set, reset, path, backup, restore
v2rayr routing     show, set, list, create, rename, delete, import, export,
                   rule-add, rule-edit, rule-move, rule-enable, rule-disable, rule-rm
v2rayr speed       ping (--real for a request through the server), test (connection, servers or --all)
v2rayr logs        Sites that were opened and which way they went, --app for v2rayr itself, --follow
v2rayr ip          Check external IP address
v2rayr update      Update v2rayr, --auto on|off|status for automatic updates
v2rayr tui         Launch interactive TUI (also: v2rayr without a command)
```

### For scripts and AI agents

Add `--output json` to any command: stdout then holds one JSON document, also for errors, as `{"error": {"code", "message", "hint"}}`. Progress goes to stderr. `v2rayr status --check` tests the connection. Exit codes:

| Code | Meaning |
|---|---|
| 0 | Works |
| 1 | Any other error |
| 2 | Wrong usage |
| 3 | Not connected |
| 4 | No traffic gets through |
| 5 | Not found, or the name fits several |
| 6 | This computer has no internet |

## Configuration

`v2rayr config path` prints the directory in use:

| OS | Directory |
|----|-----------|
| Linux | `~/.config/v2rayr-cli` |
| macOS | `~/Library/Application Support/v2rayr-cli` |
| Windows | `%APPDATA%\v2rayr-cli` |

Set `V2RAYR_CONFIG_DIR` to use another one. It contains:

| File | Purpose |
|------|---------|
| `servers.json` | Server profiles |
| `subscriptions.json` | Subscription list |
| `routing_rulesets.json` | Routing rulesets |
| `config.json` | App settings (ports, DNS, core selection, ...) |
| `bin/` | Cores and geo files |
| `logs/` | Core and app logs |

Change settings in the Settings tab or with `v2rayr config set`, for example `v2rayr config set inbound.socks_port 1080`.

The log lists every site you open and stays on your computer: `l` or `L` in the TUI, or `v2rayr logs`. Turn it off with `v2rayr config set logging.network_log_enabled false`. What v2rayr itself did is in `v2rayr logs --app`, or `L` and then `Tab`.

### Sharing with the local network

```sh
v2rayr config set inbound.lan_password <password>
v2rayr config set inbound.allow_lan true
v2rayr reconnect
```

Other devices then use port 10810 of this computer (`inbound.lan_port`) as SOCKS or HTTP proxy, with the username `v2rayr` (`inbound.lan_username`) and your password. The normal ports stay reachable from this computer only. Without a password, everyone in the network can use the SOCKS and HTTP ports, and v2rayr warns about it on every connect. SOCKS and HTTP proxies do not encrypt the password on its way through the local network.

## Long server lists

```sh
v2rayr connect --fastest              # test all servers, connect to the fastest
v2rayr connect --fastest --sub <sub>  # only those of one subscription
v2rayr server sort latency            # or name, speed, protocol; stores the order
v2rayr speed test 1 2 5               # download speed of these servers, or --all
v2rayr server prune      # test all servers and remove the ones that do not answer
```

`prune` shows the dead servers and asks before it removes them (`--yes` for scripts, `--dry-run` to only look). The active server, groups, and servers that could not be tested are kept. Nothing is removed when no server answers, because then this computer is probably offline. Servers of a subscription come back with its next update if it still offers them; `v2rayr sub set <sub> filter <regex>` keeps them out for good.

In the TUI, `f` connects to the fastest of the shown servers. To remove dead ones, test with `P`, then press `X`.

The speed test measures one server after another, for at most 10 seconds each. **It uses up to 25 MB of data per server.** Use `--url` for a smaller file. `--all` leaves out servers that failed their last test. In the TUI, press `m` to measure the selected or marked servers.

Sorting in the TUI with `s` only changes the view until you press `O`. Subscription updates keep a stored order.

## Routing rulesets

A ruleset is a list of rules, and the first one that matches decides whether traffic goes to `proxy`, `direct` or `block`. What matches no rule goes through the proxy. All conditions of a rule have to match.

```sh
v2rayr routing create Work --copy-from default-bypass-iran
v2rayr routing rule-add --ruleset Work --outbound direct --domain domain:example.com --at 0
v2rayr routing rule-edit 0 --ruleset Work --domain domain:example.org
v2rayr routing set Work
v2rayr reconnect
```

Without `--ruleset` a command changes the active ruleset. In the TUI, press `R` and then `e` to open a ruleset. Changes to the active one are applied when you leave it.

`v2rayr routing import` reads a file, a URL or the clipboard, `routing export` writes a ruleset. Rule lists from v2rayN work too: export the rules there to the clipboard, then press `R` and `Ctrl+V` here. Rules that need something v2rayr does not have, such as a process name or a certain server as outbound, are imported but turned off, and listed.

The built-in rulesets can be changed. Deleting one brings its original rules back.

### Direct DNS

Sites that a rule sends directly are resolved by `dns.direct_dns`. Choosing a regional ruleset sets it, unless you entered another server before:

| Ruleset for | Direct DNS |
|-------------|------------|
| China | `223.5.5.5` (AliDNS) |
| Iran | `localhost`, the DNS server of this computer, usually from your provider. Requests to foreign servers are tampered with, and a server inside the country also works while Iran is cut off from the internet |
| Russia | `77.88.8.8` (Yandex). Requests to `8.8.8.8` and `1.1.1.1` are redirected in some networks |

If you picked your ruleset with an older version, run `v2rayr routing set <ruleset>` once.

## Subscription updates

Set an interval in minutes with `v2rayr sub add <url> --interval 720`, `v2rayr sub set <sub> auto_update_interval 720`, or in the TUI. Subscriptions are then updated in the background while you are connected, through the proxy first, and otherwise while the TUI is open. A running connection is not touched. A failed update is tried again after 15 minutes.

An update you start yourself goes directly to the subscription server. If that fails while you are connected, it is tried again through the proxy. With `v2rayr sub update --proxy`, or `Ctrl+U` in the TUI, it only goes through the proxy and is never tried directly.

When an update removes the server you used last, `connect` without a server, `reconnect` and autostart use the fastest known server of the same subscription and tell you which one.

If the provider sends them, the used quota and the expiry date are shown in `v2rayr sub list`, `v2rayr sub show` and the Subscriptions tab. While connected, a notification tells you once when 90% of the quota is used and once when the subscription ends within three days. The numbers are those of the last update.

## Updates

```sh
v2rayr update             # install the newest version now
v2rayr update --auto on   # check once a day while connected, off by default
```

The switch is also in the Settings tab as "Update v2rayr by itself". Every download is checked against its SHA-256. A new version is used from the next start on; a running connection is not interrupted. Homebrew installations are updated with `brew upgrade v2rayr-cli`.

The geo files behind routing rules like `geosite:cn` are updated with `v2rayr core update-geo`. To do this once a week while connected, turn on "Update geo files by itself" in the Settings tab or run `v2rayr config set general.auto_update_geo true`. New files are used from the next connect on.

## Autostart

```sh
v2rayr autostart boot    # before anyone logs in, asks for administrator rights once
v2rayr autostart login   # when you log in, needs no administrator rights
v2rayr autostart off
```

`on` means `boot`, or `login` if the administrator rights are refused. The same choice is in the Settings tab. It connects to the server used last, always as your user and never as root. If the network is not up yet, the connection starts to work once it is.

- **Linux**: a systemd user service. `boot` also turns on lingering for your user, `off` turns it off again unless it was on before.
- **macOS**: a launchd agent, or a daemon in `/Library/LaunchDaemons` for `boot`. With FileVault the disk stays locked until someone enters a password at startup, so `boot` cannot connect before that. Notifications are not shown for a connection made at boot.
- **Windows**: a registry entry, or a scheduled task for `boot`. For `boot`, and to leave it again, start the terminal with "Run as administrator". Notifications are not shown for a connection made at boot.

TUN mode needs a password and cannot be started by autostart, turn it off to use it.

## TUN mode

TUN mode sends all system traffic through the proxy. Press `t` in the TUI, or run `v2rayr config set general.tun_mode true` and `v2rayr reconnect`. It needs sing-box (`v2rayr core install-singbox`), also when the server itself runs on Xray.

Creating the network interface needs administrator rights: macOS and Linux ask for your `sudo` password, on Windows start the terminal with "Run as administrator".

## Unencrypted servers

Xray refuses VLESS and Trojan without TLS or Reality to public addresses. v2rayr uses sing-box for those servers when their transport allows it.

## Pinned certificates

Some links carry the hash of the server's certificate (`pinSHA256` or `pcs`). Only Xray can check it, so those servers run on Xray, including Hysteria2. Where only sing-box could be used, such as TUIC and AnyTLS, v2rayr refuses to connect and does not skip the check.

## Building

```sh
cargo build            # debug build
cargo build --release  # release build
cargo test             # run tests
cargo clippy           # lint
```

Tests that run the real cores are ignored by default, see `tests/cores.rs`.

## License

[GPL-3.0](https://www.gnu.org/licenses/gpl-3.0.html)
