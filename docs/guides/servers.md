# Servers

Commands take a server by its number in `v2rayr server list`, its name, or its ID (at least the first four characters).

## Add servers

```sh
v2rayr import "vless://..." "trojan://..."   # share links
v2rayr import --clipboard                    # whatever you copied
v2rayr import office.conf home.conf          # WireGuard files
v2rayr import --file servers.txt             # a file
v2rayr import - < links.txt                  # standard input
```

> [!IMPORTANT]
> Put links in quotes. They contain `&`, which the shell would otherwise interpret.

| Kind | Supported |
|---|---|
| Protocols | VMess, VLESS, Shadowsocks, Trojan, SOCKS, HTTP, Hysteria2, TUIC, WireGuard, AnyTLS |
| Security | TLS, Reality, pinned certificates |
| Transports | TCP, WebSocket, gRPC, HTTP/2, HTTPUpgrade, XHTTP, mKCP, QUIC |
| Formats | Share links, WireGuard files (`.conf`), SIP008, v2rayN and Xray JSON |

Servers you already have are skipped. Without a link, enter the values yourself:

```sh
v2rayr server add trojan --address nl.example.com --port 443 \
  --password secret --tls tls --sni nl.example.com --remarks Amsterdam
```

## WireGuard files

```sh
v2rayr import office.conf
v2rayr connect office
```

The server is called like the file. In the terminal interface, copy the text of the file and press `Ctrl+V`, or drop the file on the window.

The file works like any other server: apps reach it through the system proxy or the SOCKS and HTTP ports, and every program does with [TUN](proxy-modes.md). You need neither the WireGuard app nor administrator rights, except for TUN. A few entries of the file have no effect:

| Entry | Instead |
|---|---|
| `AllowedIPs` | Everything goes through the server unless your [route](routing.md) says otherwise. See below for a company network |
| `DNS` | The DNS servers in the [settings](../reference/settings.md) |
| `PostUp`, `PreUp`, `PostDown`, `PreDown` | Never run |
| `Table`, `ListenPort`, `FwMark` | Not needed |

For a file that only leads to a company network, make a route that sends just its addresses through the server:

```sh
v2rayr routing create Office --final direct
v2rayr routing set Office
v2rayr routing rule-add --outbound proxy --ip 10.20.0.0/16
```

This works through the system proxy and the SOCKS and HTTP ports. TUN always leaves private addresses (`10.x`, `172.16.x` to `172.31.x`, `192.168.x`) out of the connection, whatever the route says.

A file with several peers becomes one server for each peer that has an `Endpoint`. AmneziaWG files are refused, because the cores only speak normal WireGuard.

## Change a server

```sh
v2rayr server set Amsterdam remarks "Amsterdam 2"
v2rayr server set Amsterdam sni www.example.com
```

`v2rayr server show <server> --output json` lists the fields that are set. An empty value (`""`) clears a field.

## Find the best server

```sh
v2rayr connect --fastest                   # test all, connect to the fastest
v2rayr connect --fastest --sub <sub>       # only the servers of one subscription
v2rayr speed ping --all --real             # only test, do not connect
```

| Test | Command | What it tells you |
|---|---|---|
| Real delay | `speed ping --real` | A page opened through the server. The one that counts |
| TCP ping | `speed ping` | The port answers. The server may still not work, so the time is shown but not kept |
| Download | `speed test <server>` | Speed in MB/s |

> [!WARNING]
> The download test uses up to **25 MB for each server**. It measures one server after another, for at most 10 seconds each. `--url` sets a smaller file.

## Keep a long list tidy

```sh
v2rayr server sort latency      # or name, speed, protocol
v2rayr server dedupe            # remove duplicates
v2rayr server prune --dry-run   # show the servers that do not answer
v2rayr server prune             # ask, then remove them
```

`prune` tests the servers that failed a second time and only removes those that fail again. It keeps the active server, your [fallback servers](reliability.md#fallback-servers), groups, servers that a chain or a route uses, and servers that could not be tested. It removes nothing when no server answers at all, because then your computer is probably offline.

Servers of a subscription return with its next update if the provider still offers them. Keep them out with a [filter](subscriptions.md#filter-servers).

## Groups

A group tests its members regularly and always uses the fastest one.

```sh
v2rayr server group Europe --members Berlin,Amsterdam
v2rayr server group "My provider" --sub <sub>
v2rayr connect Europe
```

`server set` changes the members, and `server rm` deletes the group but not its servers:

```sh
v2rayr server set Europe members Berlin,Amsterdam,Paris
v2rayr server rm Europe
```

In the terminal interface, `n` [changes the groups](tui.md#groups) of a server and `g` shows one group after another.

With `--sub`, the group follows the subscription, also after updates. All members of a group run on one core; members that the core cannot use are skipped.

## Chains

A server can be reached through another one, for example when only the first is reachable from your network:

```sh
v2rayr server set Amsterdam via Berlin
v2rayr connect Amsterdam
```

Your traffic goes to Berlin, from there to Amsterdam, and then to the site. `v2rayr server set Amsterdam via ""` removes the chain. A group cannot be used as the first server.

`exit` does it the other way round. The traffic leaves through that server, so sites see its address:

```sh
v2rayr server set Berlin exit Amsterdam
```

Both can be set for a whole group. They count when you connect to the group:

```sh
v2rayr server set Europe via Berlin
v2rayr server set Europe exit Amsterdam
```

A [subscription](subscriptions.md#one-chain-for-all-servers) can have them too. The setting of a server goes before that of its group, and that before the one of its subscription. A chain has at most three servers, and all of them need a core they have in common. If a server of the chain is deleted, connecting fails until you choose another one; v2rayr never leaves it out quietly. Complete custom configurations are used as they are, without a chain.

## Share and back up

```sh
v2rayr export Berlin              # share link
v2rayr export Berlin --qr         # QR code for a phone
v2rayr config backup backup.json  # servers, subscriptions, rulesets and settings
v2rayr config restore backup.json
```

> [!CAUTION]
> Links, QR codes and backups contain the credentials of your servers. Share them only with people who may use them.
