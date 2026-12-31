# How it works

v2rayr does not speak the proxy protocols itself. It turns your server, settings and rules into the configuration of a **core** ([Xray](https://github.com/XTLS/Xray-core) or [sing-box](https://github.com/SagerNet/sing-box)), starts it in the background and watches it.

```mermaid
flowchart LR
    A[Browser and apps] -->|system proxy| P[SOCKS 10808<br>HTTP 10809]
    T[All programs] -->|TUN mode| S[sing-box<br>virtual network card] --> P
    P --> C{Core<br>routing rules}
    C -->|proxy| V[Your server] --> I[Internet]
    C -->|direct| I
    C -->|block| X[Refused]
```

## Processes

| Process | Runs | Purpose |
|---|---|---|
| `v2rayr` | While you use it | Interface and commands. Closing it does not end the connection |
| Core (`xray` or `sing-box`) | While connected | Accepts local connections, applies the rules, talks to the server |
| `v2rayr monitor` | While connected | Checks the connection, restarts a crashed core, moves to a fallback server, sends notifications, does the updates you turned on |
| Second `sing-box` | While TUN mode is on | Catches the traffic of all programs and hands it to the core's SOCKS port |
| `v2rayr guard` | While TUN mode is on with the [kill switch](guides/reliability.md#kill-switch) | Has the system block what goes past the tunnel, and starts the second `sing-box` again when it stops |

`v2rayr disconnect` ends all of them. They need no administrator rights, except the two for TUN mode.

The guard blocks with what the system has for that: nftables on Linux (table `inet v2rayr`), pf on macOS (anchor `com.apple/v2rayr`) and the Windows Filtering Platform. Your own firewall rules stay as they are.

## Ports

| Port | Setting | Open to |
|---|---|---|
| 10808 | `inbound.socks_port` | This computer: SOCKS5 |
| 10809 | `inbound.http_port` | This computer: HTTP |
| 10810 | `inbound.lan_port` | The local network, with a password, only when [sharing](guides/proxy-modes.md#share-with-the-local-network) is on |
| 10811, or the next free one | none | This computer: v2rayr itself, to test the server past the rules of the route |

> [!WARNING]
> When sharing is on without a password, the first two ports are open to the whole local network.

## Cores

Most servers work with both cores, and `core.default_core` decides (Xray at first). Some need a certain one, which v2rayr then chooses by itself:

| Server uses | Core |
|---|---|
| Hysteria2, TUIC, AnyTLS | sing-box |
| Transport HTTP/2 or QUIC | sing-box |
| Shadowsocks plugin | sing-box |
| Certificate check turned off (`allow_insecure`) | sing-box |
| VLESS or Trojan without TLS or Reality, to a public address | sing-box |
| Transport XHTTP or mKCP | Xray |
| VLESS encryption or post-quantum verification (ML-DSA-65) | Xray |
| Pinned certificate (`pinSHA256`, `pcs`), also with Hysteria2 | Xray |

Set the core of one server with `C` in the terminal interface, or:

```sh
v2rayr server set <server> core_override singbox
```

> [!NOTE]
> Only Xray can check a pinned certificate. Where only sing-box could be used, such as TUIC and AnyTLS, v2rayr refuses to connect instead of skipping the check.

To see exactly what a core gets, print its configuration:

```sh
v2rayr server config <server>
v2rayr server config <server> --tun
```

The second one shows the TUN process and needs the installed core.

## What happens when you connect

1. The server, your settings and the active ruleset are turned into a core configuration.
2. A missing core is downloaded and its SHA-256 is checked.
3. The TUN process starts if it is on, then the core, then the system proxy if it is on. With a [persistent tunnel](guides/proxy-modes.md#switch-servers-without-a-gap), another server replaces only the core.
4. A real request goes through the server. v2rayr reports the delay, or that no traffic gets through.
5. The monitor takes over, see [Reliability](guides/reliability.md).

A running connection keeps the settings it was started with. After a change, `v2rayr status` tells you when a reconnect is needed.
