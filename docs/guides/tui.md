# Terminal interface

Start it with `v2rayr`. The state of the connection is always at the top, the tabs are below it: **Servers**, **Subscriptions**, **Settings**, **Updates** and **Help**.

![The server list with groups, connected to a demo server](../public/screenshots/tui-servers.png)

You do not have to learn the keys. `?` lists everything you can do on the current tab together with the shell command that does the same. Type to search the list, `Enter` runs the selected action.

## Read the top bar

| You see | It means |
|---|---|
| `Not connected` | Your internet works as usual, without the server |
| `Connected` | The last test request came through |
| `No traffic` | The core runs, but the server does not answer |
| `No internet` | This computer has no network, the server is not the reason |
| `Restarting` | The core or TUN mode stopped, and v2rayr starts it again |
| `internet blocked` | The [kill switch](reliability.md#kill-switch) blocks your programs. `d` turns it off |
| `Custom port 10808` | Only programs that you set to this port use the connection |
| `System port 10808` | Browsers and most apps use it too. `S` changes this |
| `TUN on` | Every program uses the connection. `t` changes this |
| `route China` | The route in use. `R` lists all, says what they do, and makes new ones |

## Keys

### Everywhere

| Key | Action |
|---|---|
| `?` | Search and run every action |
| `F1` | Help tab |
| `Tab` / `Shift+Tab` | Next / previous tab |
| `j` `k`, arrows, `PgUp` `PgDn`, `Home` `End` | Move |
| `/` | Search |
| `q` | Close, the connection stays up |

### Connection

| Key | Action |
|---|---|
| `Enter` / `d` | Connect to the selected server / disconnect |
| `f` | Test the marked servers, or all shown ones, and connect to the fastest. In a group of your own: always use its fastest server |
| `S` / `t` | System proxy / TUN mode |
| `1` `2` `3` | Route: by rules, everything through the server, everything direct |
| `R` / `+` | Choose and edit routes / make [your own route](routing.md#make-your-own-route) |
| `Ctrl+P` / `i` | Test this connection / show the address that sites see |
| `l` / `L` | Log below the list / on the whole screen |

### Servers

| Key | Action |
|---|---|
| `Ctrl+V` | Paste links, a WireGuard file, a subscription address, a configuration or v2rayN rules |
| `a` / `e` / `x` | Add / edit / delete. Only `y` confirms a deletion |
| `y` / `Q` | Copy the share link / show it as QR code |
| `Space` / `A` / `Esc` | Mark / mark all shown / clear the marks |
| `g`, `←` `→` | Next / previous group |
| `n` | Groups of the selected server, or of the marked ones |
| `v` | Choose the columns |
| `p` / `P` | Open a page through the selected server / through all |
| `Ctrl+R` / `Ctrl+T` | Test only whether the port answers: selected / all |
| `b` | Measure the download speed, `b` again stops |
| `s` / `O` | Change the order / keep this order |
| `D` / `X` | Delete duplicates / servers that failed their last test |
| `C` | Core for this server |

> [!TIP]
> Trust `p` more than `Ctrl+R`. A port can answer although the server does not pass on any traffic.

If a server needs a core that is not installed yet, `p` downloads it first. Other servers can be tested meanwhile.

### Subscriptions

`g`, `n`, `v` and the keys for a server work here as well.

| Key | Action |
|---|---|
| `u` / `U` | Update this one / all |
| `Ctrl+U` | Update only through the connection |
| `Space` | Turn on or off |
| `J` / `K` | Move down / up, also in the row of groups |

### Updates

Shows v2rayr itself, the cores and the geo files, each with its installed version. After an update of v2rayr, close it and start it again. If you installed it with Homebrew, use `brew upgrade v2rayr-cli` instead of `i`.

| Key | Action |
|---|---|
| `u` | Look for new versions |
| `i` | Install the version v2rayr is tested with. During another download it waits in line and then starts by itself |
| `I` | Install the newest version |

## Groups

The row above the list shows `All`, your own groups and your subscriptions, each with its number of servers. `g` goes to the next one, and the list then shows only its servers. The row appears with the first group or subscription.

![Choosing the groups of a server](../public/screenshots/tui-groups.png)

`n` opens the groups of the selected server. To add several servers at once, mark them with `Space` first.

| Key | Action |
|---|---|
| `Space` | Put the servers in the group, or take them out |
| `a` | Make a new group with them |
| `e` | Change its name and its [chain](servers.md#chains) |
| `x` | Delete the group. Its servers stay |

A server can be in several groups. In a group of your own, `f` connects to its fastest server, tests them regularly and changes when another one gets faster.

## Choose the columns

`v` opens the columns: address, type, subscription, core, delay, speed, and the traffic of today and in total, received and sent. `Space` turns one on or off, `r` goes back to the usual ones. Your choice is kept. It is in the Settings tab as well.

What a small window has no room for stands in the line below the list, for the selected server. `Speed` turns on by itself after a speed test with `b`.

## Follow the log

`l` shows the latest sites below the server list, `L` opens the full log. Each line has the time, the site and the way it went: through the server, direct or blocked. Failed ones also show the reason.

In the full log, `Tab` switches to the messages of v2rayr itself, `/` searches, `y` copies the selected line and `End` returns to the newest one.

The same in the shell:

```sh
v2rayr logs --follow
v2rayr logs --app
```
