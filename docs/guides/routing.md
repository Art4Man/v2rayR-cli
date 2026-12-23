# Routing

Routing decides for every connection whether it goes through the server, directly, or nowhere.

## Modes

| Mode | Key | Effect |
|---|---|---|
| `rule` | `1` | The active ruleset decides |
| `global` | `2` | Everything goes through the server |
| `direct` | `3` | Nothing goes through the server |

```sh
v2rayr config set routing.routing_mode global
v2rayr reconnect
```

## Rulesets

A ruleset is a list of rules, checked from top to bottom.

- **The first rule that matches decides.** Its outbound is `proxy`, `direct` or `block`.
- **All conditions of a rule must match.** Within one condition, one value is enough.
- **What matches no rule goes through the server.**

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

## Write your own rules

This example starts with the rules for Iran, sends a company's sites directly and blocks BitTorrent:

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

In the terminal interface, press `R`, select a ruleset and press `e`. Changes to the active ruleset are applied when you leave it.

### Conditions

| Option | Values | Example |
|---|---|---|
| `--domain` | Patterns, see below | `geosite:google,domain:example.com` |
| `--ip` | Address, range or `geoip:<name>`. `!` in front means "not" | `10.0.0.0/8,geoip:ir` |
| `--port` | Ports and ranges | `80,443,1000-2000` |
| `--protocol` | Protocols found by sniffing | `http,tls,quic,bittorrent` |
| `--network` | `tcp`, `udp` | `udp` |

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

Programs usually ask for a site by its name. `routing.domain_strategy` decides whether rules with addresses (`--ip`) then apply too:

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

- Rules that need something v2rayr does not have, such as a process name or a certain server as outbound, are imported but turned off, and listed.
- Up to version 8.0.4, v2rayN applies a rule with both sites and addresses when *either* matches. Such a rule becomes two rules, so that it keeps its effect.

`routing import` also reads a file or an address. `routing export` writes a ruleset as JSON.

## DNS

Names of sites that go directly are looked up by `dns.direct_dns`, all others by `dns.remote_dns`. Choosing a regional ruleset also sets the direct DNS server, unless you entered your own before:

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
