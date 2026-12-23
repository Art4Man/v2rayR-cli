# Terminal interface

Start it with `v2rayr`. The state of the connection is always at the top, the tabs are below it: **Servers**, **Subscriptions**, **Settings**, **Updates** and **Help**.

You do not have to learn the keys. `?` lists everything you can do on the current tab together with the shell command that does the same. Type to search the list, `Enter` runs the selected action.

## Read the first lines

| You see | It means |
|---|---|
| `NOT CONNECTED` | Your internet works as usual, without the server |
| `CONNECTED` | The last test request came through. The second line says which programs use the connection |
| `NO TRAFFIC` | The core runs, but the server does not answer |
| `NO INTERNET` | This computer has no network, the server is not the reason |

## Keys

### Everywhere

| Key | Action |
|---|---|
| `?` | Search and run every action |
| `F1` | Help tab |
| `Tab` / `Shift+Tab` | Next / previous tab |
| `j` `k`, arrows, `PgUp` `PgDn`, `g` `G` | Move |
| `/` | Search |
| `q` | Close, the connection stays up |

### Connection

| Key | Action |
|---|---|
| `Enter` / `d` | Connect to the selected server / disconnect |
| `f` | Test the marked servers, or all shown ones, and connect to the fastest |
| `S` / `t` | System proxy / TUN mode |
| `1` `2` `3` | Route: by rules, everything through the server, everything direct |
| `R` | Choose and edit rulesets |
| `Ctrl+P` / `i` | Test this connection / show the address that sites see |
| `l` / `L` | Log below the list / on the whole screen |

### Servers

| Key | Action |
|---|---|
| `Ctrl+V` | Paste links, a subscription address, a configuration or v2rayN rules |
| `a` / `e` / `x` | Add / edit / delete. Only `y` confirms a deletion |
| `y` / `Q` | Copy the share link / show it as QR code |
| `Space` / `A` / `Esc` | Mark / mark all shown / clear the marks |
| `n` | Make a group of the marked servers |
| `p` / `P` | Open a page through the selected server / through all |
| `Ctrl+R` / `Ctrl+T` | Test only whether the port answers: selected / all |
| `b` | Measure the download speed, `b` again stops |
| `s` / `O` | Change the order / keep this order |
| `D` / `X` | Delete duplicates / servers that failed their last test |
| `C` | Core for this server |

> [!TIP]
> Trust `p` more than `Ctrl+R`. A port can answer although the server does not pass on any traffic.

### Subscriptions

| Key | Action |
|---|---|
| `u` / `U` | Update this one / all |
| `Ctrl+U` | Update only through the connection |
| `Space` | Turn on or off |

## Follow the log

`l` shows the latest sites below the server list, `L` opens the full log. Each line has the time, the site and the way it went: through the server, direct or blocked. Failed ones also show the reason.

In the full log, `Tab` switches to the messages of v2rayr itself, `/` searches, `y` copies the selected line and `End` returns to the newest one.

The same in the shell:

```sh
v2rayr logs --follow
v2rayr logs --app
```
