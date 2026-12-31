# Changelog

## Unreleased

### Added

- Fallback servers: choose a 2nd and a 3rd server that take over, in your order, when the connected one stops answering. Off until you turn them on: press `F` on a server in the list, or use "Fallback servers" in the Settings tab. The order then stands above the list and in front of the names.
- `v2rayr fallback set Amsterdam Paris` does the same in the shell. `status` says when a server stands in for the 1st one (`instead_of` in JSON) and which ones are next. `connect` waits for the next server when the chosen one does not answer.
- WireGuard files: `v2rayr import office.conf`, or copy the text and press `Ctrl+V`, or drop the file on the window. The server is called like the file.
- `v2rayr import` takes files next to links, also several: `v2rayr import *.conf`.
- WireGuard servers can have a keepalive (`wg_keepalive`).
- "Persist tunnel" in the Settings tab, or `v2rayr config set general.persist_tunnel true`: switching servers leaves TUN mode and the system proxy on. Programs that use the connection cannot get past it meanwhile, no password is needed, and when the new server does not start, the old one is used again. It is off by default.
- "Kill switch" in the Settings tab, or `v2rayr config set general.kill_switch true`: when the connection drops, programs are blocked instead of using the internet directly, and v2rayr brings it back by itself. With TUN mode the firewall of the system blocks every program, which needs sing-box 1.14 or newer. Otherwise the system proxy stays set. With fallback servers, the next one takes over meanwhile. Disconnecting ends the protection. It is off by default, and works on Linux, macOS and Windows.

### Changed

- "Switch if a server dies" in the Settings tab is called "Switch to any working server" now, to tell it apart from fallback servers. These are tried first.
- The connection test no longer follows the route, it always asks the server. A route that blocks the rest showed "No traffic" although the server worked, and one that opens the rest directly never told that the server was down. The test uses a local port of its own, 10811 or the next free one, and no longer appears in the log of opened sites.

### Fixed

- After a crashed core was started again, the terminal app says so instead of "Connected from another window". It no longer says "Connection lost" for a moment when v2rayr changes the server.
- TUN mode with a server over UDP, such as Hysteria2, TUIC or WireGuard: sometimes no traffic got through after connecting, until the next connect.
- TUN mode on Windows: connecting to another server sometimes failed with "The object already exists". The network card of the old connection was still there. v2rayr now waits until Windows has removed it.
- TUN mode starts on Linux systems with IPv6 turned off. It failed with "operation not supported" or "permission denied". The tunnel only has IPv4 there, and blocks IPv6 instead of letting it past. `connect` warns you when another network card still has IPv6.
- Closing the window during a server test in the terminal app left a core process and a file with server data behind. On Windows, tests in the shell did too.
- `v2rayr speed ping --all --real | head -1` could leave them behind as well.
- Files of tests that were ended by force are deleted at the next start.
- Closing the window while the terminal app connects no longer leaves half a connection behind. It finishes connecting first.
- Ctrl+C or a closed window during `v2rayr connect` no longer leaves half a connection behind either. It cancels the new connection, or finishes changing the server.

## 0.5.2 - 2026-12-25

### Changed

- `S` for the system proxy and `t` for TUN stand under the top bar, on every tab. Windows with less than 28 lines have no room for them and show the small top bar.

### Fixed

- `v2rayr update` says that v2rayr is up to date when Homebrew installed the newest version, instead of asking to upgrade it.

## 0.5.1 - 2026-12-25

### Added

- The Updates tab also shows v2rayr itself: `u` looks for a new version and `i` installs it. Start v2rayr again to use it.

### Fixed

- `server prune` says which servers it could not test the second time, and why. They are kept.

## 0.5.0 - 2026-12-25

### Added

- A rule can send its traffic through a certain server or group instead of the connected one, and so can the last word of a route: "Through this server" in the form, or `--outbound "My server"`. The log names the server. Imports from v2rayN keep such rules.
- A rule can be only for DNS, to choose where its sites are looked up, or only for routing: "Routing or DNS" in the form, or `--use-for dns`. Imports from v2rayN keep that too.
- A route remembers the address its rules came from. `u` in the list of routes or `routing update` loads them again, and `--url` or "Update address" in its settings sets the address.
- Rules can be imported into a route you have: `Ctrl+V` in its rules, or `routing import --into <name>`, with `--append` to keep its own rules.
- The list of routes can be put in order: `J` and `K`, or `routing move`.
- A chain for a whole subscription or group: `via` is a server before all of its servers, `exit` one behind them. Single servers can have an `exit` too.
- Subscriptions can have several addresses, HTTP headers of their own, and a note.
- `J` and `K` move a subscription in the terminal app.

### Changed

- DNS follows the order of the rules, and a route that sends everything else directly also looks it up directly. With Xray, requests to the direct DNS server never go through the proxy, and those to the remote one always do.
- Importing a route that ends with a rule for everything makes that rule the last word of the route.

### Fixed

- sing-box: rules with `!` in front of an address work, and the domain strategy `IPIfNonMatch` only looks up a site when no other rule matches it, as with Xray.
- `server prune` tests servers that failed a second time before it removes them, so that one lost connection does not cost a working server. Servers that a route uses are kept too, also by `X` in the terminal app.
- Linux: rules for programs are no longer missed now and then. Such routes use sing-box, because Xray sometimes cannot tell which program a connection belongs to. Servers that need Xray get a warning.

## 0.4.2 - 2026-12-24

### Added

- Your own routes are easy to find: `R` has a line "New route", and `+` starts one right away. After the name you go on to its rules.
- A route says where everything without a rule goes (server, direct or blocked) and can have its own domain strategy. In the shell: `routing create` and `routing edit` with `--final` and `--domain-strategy`.
- Rules can match programs (`--process`) and the port the traffic comes in at (`--inbound`). Rules for programs also work in TUN mode.
- These parts are now taken over when you import rules from v2rayN.

### Changed

- The terminal app says "route" everywhere, not "ruleset" in some places.

### Fixed

- Updates tab: `i` during a download puts the next one in line, and it installs by itself. One that fails does not stop the rest.
- Testing a server while a core is downloaded no longer says "A test is already running". Servers whose core is there are tested at once, the others when the download is over.
- A download of a core says which server needs it and why, in the terminal app and in `connect`. Testing no longer downloads sing-box only because TUN mode is on, or for unencrypted servers with a local name such as `nas.lan`.
- Updates tab: the installed versions are right after every download, also one started by a test, a connection or another window.

## 0.4.1 - 2026-12-24

### Fixed

- Two server tests that run at the same time, for example in two windows, no longer mix up their results.

## 0.4.0 - 2026-12-24

### Added

- New look for the terminal app: one bar at the top with the connection, port, route, delay and speed, more room for the list, and a layout for small windows.
- Groups in the terminal app: a row above the list, `g` shows the next group, `n` puts servers in or takes them out. `f` in a group always uses its fastest server.
- `v` chooses the columns of the server list: address, type, subscription, core, delay, speed, and traffic.
- The traffic of every server is kept, for today and in total. `server show` prints it too.
- `server set <group> members <servers>` changes the members of a group.

### Changed

- `g` goes to the next group. `Home` still goes to the top.
- Groups are no longer rows of the server list in the terminal app.

## 0.3.1 - 2026-12-24

### Fixed

- Pasting several links at once in the terminal app adds every server, not one broken one.
- The system proxy is shown as it really is. If it cannot be set, the header, `status` and `connect` no longer say it is on, and a failed `proxy on` is not remembered.
- `disconnect` succeeds with a warning when only the system proxy could not be cleared. The terminal app shows that reason instead of "Disconnected from another window".
- `d` cancels connecting to the fastest server.
- A server that stops answering while it is used is shown as failed in the list.
- A port test (`speed ping`, `Ctrl+R`, `Ctrl+T`) no longer replaces the real delay of a server.
- The connected server and its subscription cannot be removed from the command line. Disconnect first.
- Names of servers can no longer send control codes to the terminal.

### Changed

- Servers without an ID, password, host or port are refused, also in subscriptions. The same subscription address or group name cannot be added twice.
- `status --watch --output json` prints one JSON object per second.
- `server prune` and `server dedupe` tell in JSON what they found and removed.

## 0.3.0 - 2026-12-24

### Faster with dead servers

Measured on a Mac with simulated servers, most of them dead:

| | 0.2.0 | 0.3.0 |
|---|---|---|
| Connect to the fastest of 100 servers | 25 s | 3 s |
| Test 1,000 servers | 5 min | about 1 min |
| Server stops answering: noticed | 46 s | 35 s |
| Server stops answering: replaced, with `general.auto_switch` | 67 s | 40 s |

### Lighter

- The connection is tested every 2 minutes while nothing uses it, instead of every 30 seconds. That is about 7 MB of data a day instead of 30 MB. The first site after a pause, waking up from sleep and a new network start a test at once.
- macOS and Windows: checking whether the core still runs no longer starts another program every 3 seconds.
- The download is about a quarter smaller.

### Fixed

- Stopping a server test with Ctrl+C could leave a core process and a file with server data behind.
- A server test could start before the core was ready, so a working server looked dead.
- Servers that use mKCP or QUIC are no longer pinged over TCP, which made working ones look dead.
- The SOCKS, HTTP and LAN ports can no longer be set to the port of the traffic counter.
- A short outage right after waking up is no longer reported as a dead server.
- Security fix in the library `lru`.

### Changed

- The setting `core.enable_stats_api` is gone. It had no effect, traffic is always counted.
