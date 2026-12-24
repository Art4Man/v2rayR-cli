# Routing

Routing decides for every connection whether it goes through the server, directly, or nowhere.

## Modes

| Mode | Key | Effect |
|---|---|---|
| `rule` | `1` | The active route decides |
| `global` | `2` | Everything goes through the server |
| `direct` | `3` | Nothing goes through the server |

```sh
v2rayr config set routing.routing_mode global
v2rayr reconnect
```

## Routes

A route is a list of rules, checked from top to bottom. The commands call it a ruleset.

- **The first rule that matches decides.** Its outbound is `proxy`, `direct`, `block`, or a [certain server](#send-traffic-through-a-certain-server).
- **All conditions of a rule must match.** Within one condition, one value is enough.
- **What matches no rule goes through the server**, unless the route says something else.

These come with v2rayr:

| ID | Direct | Blocked |
|---|---|---|
| `default-bypass-cn` (active at first) | Sites and addresses in China, local addresses | Ads |
| `default-bypass-iran` | Sites and addresses in Iran, local addresses | Ads |
| `default-bypass-russia` | Sites and addresses in Russia, local addresses | Ads |
| `default-global` | Local addresses | |

```sh
v2rayr routing set default-bypass-iran
v2rayr reconnect
```

You can change the built-in ones. Deleting one brings its original rules back.

## Make your own route

In the terminal interface:

1. Press `+`, or `R` and choose **New route**.
2. Type a name. Choose where everything without a rule goes: through the server (`proxy`), `direct` or `block`. `F2` saves.
3. The rules of the new route open. Press `a` for each one. Fill in one or more conditions and choose where matching traffic goes.
4. `Esc` goes back to the routes, `Enter` uses the new one.

Later, `R` and `e` opens the rules again, and `n` the name and settings. `c` copies a route, also a built-in one, and `J` and `K` move it in the list (`routing move`). Changes to the active route are applied when you leave it.

In the shell, this example starts with the rules for Iran, sends a company's sites directly and blocks BitTorrent:

```sh
v2rayr routing create Work --copy-from default-bypass-iran
v2rayr routing rule-add --ruleset Work --outbound direct --domain domain:example.com --at 0
v2rayr routing rule-add --ruleset Work --outbound block --protocol bittorrent --at 1
v2rayr routing show Work
v2rayr routing set Work
v2rayr reconnect
```

`--at 0` puts the rule at the top, so that it wins over the others. Without `--ruleset`, a command changes the active ruleset.

Change rules by the index that `routing show` prints:

```sh
v2rayr routing rule-edit 0 --ruleset Work --domain domain:example.org
v2rayr routing rule-move 1 0 --ruleset Work
v2rayr routing rule-disable 0 --ruleset Work
v2rayr routing rule-rm 0 --ruleset Work
```

This one opens everything directly, except one site and one program:

```sh
v2rayr routing create "Only some" --final direct
v2rayr routing rule-add --ruleset "Only some" --outbound proxy --domain domain:example.com
v2rayr routing rule-add --ruleset "Only some" --outbound proxy --process firefox
v2rayr routing edit "Only some" --domain-strategy IPIfNonMatch
```

The connection test of v2rayr follows the route as well. If a route blocks everything else, the top bar shows `No traffic` until a rule lets the test address through: `--outbound proxy --domain full:www.google.com`, or the one you set in `ping.http_ping_url`. If it sends the rest directly, the test says nothing about the server.

### Send traffic through a certain server

`proxy` is the server you are connected to. A rule can name another server, or a group, whose fastest member is then used:

```sh
v2rayr routing rule-add --ruleset Work --outbound "Germany 1" --domain geosite:netflix
v2rayr routing edit Work --final "Germany 1"
```

In the terminal interface, leave **Send to** on `proxy` and type the name into **Through this server**.

- All servers of a connection run in one core. v2rayr picks the core that suits most of them.
- If a server was deleted or needs the other core, its traffic goes through the connected server, and `connect` warns about it.
- The connection test and the switch to another server when one fails only look after the connected server.
- With sing-box, the traffic of all servers is counted for the connected one.

### Conditions

| Option | Values | Example |
|---|---|---|
| `--domain` | Patterns, see below | `geosite:google,domain:example.com` |
| `--ip` | Address, range or `geoip:<name>`. `!` in front means "not" | `10.0.0.0/8,geoip:ir` |
| `--port` | Ports and ranges | `80,443,1000-2000` |
| `--protocol` | Protocols found by sniffing | `http,tls,quic,bittorrent` |
| `--network` | `tcp`, `udp` | `udp` |
| `--process` | Programs on this computer: name, full path, or a folder with `/` at the end. Upper and lower case count | `curl,/usr/bin/ssh` |
| `--use-for` | `dns` or `routing`, if the rule is not for both. See [DNS](#dns) | `dns` |
| `--inbound` | The port the traffic comes in at: `socks`, `http`, or `lan` for other devices that log in | `lan` |

> [!NOTE]
> In TUN mode, the tunnel applies the rules to the programs you name, because only it sees which program sends what. Addresses in your own network always stay direct there, and what a program sends directly, or is blocked from sending, does not show up in `v2rayr logs`.
>
> On Linux, routes with such rules use sing-box where the server allows it, because Xray misses a program now and then. If the server needs Xray, `connect` warns about it. TUN mode does not have this problem.

### Domain patterns

| Pattern | Matches |
|---|---|
| `domain:example.com` | `example.com` and everything below it |
| `full:www.example.com` | Only this name |
| `keyword:example` | Names that contain the word. The same as `example` without a prefix |
| `regexp:^ads\d+\.` | Names that fit the regular expression |
| `geosite:google` | A maintained list of sites from the geo files |

> [!NOTE]
> `*.example.com` does not work and is refused. Use `domain:example.com`.

### Sites, addresses and the domain strategy

Programs usually ask for a site by its name. `routing.domain_strategy` decides whether rules with addresses (`--ip`) then apply too. A route can have its own value:

| Value | Effect |
|---|---|
| `AsIs` (default) | Names are only compared with domain rules |
| `IPIfNonMatch` | If no rule matches the name, its address is looked up and the rules are tried again |
| `IPOnDemand` | The address is looked up as soon as a rule with addresses is reached |

## Import from v2rayN

In v2rayN, export the rules of a ruleset to the clipboard. In v2rayr, press `R` and then `Ctrl+V`, or run:

```sh
v2rayr routing import --clipboard --name "From v2rayN"
```

- Name, domain strategy, the outbound for everything else, and all conditions are taken over.
- Rules that need something v2rayr does not have are imported but turned off, and listed. That is inbounds other than `socks`, for example.
- A server as outbound is found by its name, so import your servers first.
- Left out are the separate domain strategy for sing-box, a rule file for sing-box, and the icon.
- Up to version 8.0.4, v2rayN applies a rule with both sites and addresses when *either* matches. Such a rule becomes two rules, so that it keeps its effect.

- A rule without conditions decides for everything. It becomes what the route does with the rest, and rules after it are left out, because they were never used.

`routing import` also reads a file or an address. `routing export` writes a ruleset as JSON.

To load rules into a ruleset you have, in place of its own, or behind them with `--append`:

```sh
v2rayr routing import rules.json --into Work --append
```

In the terminal app, open the rules with `e` and press `Ctrl+V` to add rules from the clipboard.

## Rules from an address

A ruleset imported from an address remembers it. You can also enter one yourself, in the settings of the route (`R`, then `n`) or here:

```sh
v2rayr routing edit Work --url https://example.com/rules.json
v2rayr routing update Work
```

`routing update`, or `u` in the list of routes, replaces all rules with the current ones from the address. The name stays, and so do the old rules when the download fails. It never happens by itself: whoever controls the address decides where your traffic goes.

## DNS

Names of sites that go directly are looked up by `dns.direct_dns`, all others by `dns.remote_dns`. What no rule matches follows the last word of the route.

A rule only for DNS changes the lookup and not the way of the connection. It has domains and no other condition:

```sh
v2rayr routing rule-add --ruleset Work --outbound direct --domain domain:example.com --use-for dns
```

A rule with `--use-for routing` does the opposite: the names of its sites are looked up as if it did not exist.

Choosing a regional ruleset also sets the direct DNS server, unless you entered your own before:

| Ruleset | Direct DNS | Reason |
|---|---|---|
| China | `223.5.5.5` (AliDNS) | |
| Iran | `localhost`, the DNS server of this computer | Requests to foreign servers are tampered with, and a server in the country also works while it is cut off from the internet |
| Russia | `77.88.8.8` (Yandex) | Some networks redirect requests to `8.8.8.8` and `1.1.1.1` |

## Check a rule

Open the site, then look which way it went:

```sh
v2rayr logs -n 20
```
