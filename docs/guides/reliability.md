# Reliability

A connection keeps running after you close the terminal. A small background process, the monitor, watches it until you disconnect.

## What the monitor does

- Opens a test page through the server every 30 seconds while you use the connection or look at its state, and every 2 minutes otherwise. After a pause, the first site you open starts a test. So do waking up from sleep and changing the network.
- Tests again at once when a test fails. Reports a problem only when the server has not answered for 15 seconds, because a single test often fails.
- Tells your network and the server apart: when this computer is offline, nothing is changed.
- Moves to another server when the connected one stops answering, if you [want that](#when-a-server-stops-answering).
- Restarts the core when it crashes. If that fails, it clears the system proxy and tells you.
- Runs the automatic updates you turned on.

You get a desktop notification when the connection works, when it stops, and when it is back. On Linux this needs `notify-send` (package `libnotify`). To turn them off:

```sh
v2rayr config set general.notifications false
```

## See the state

```sh
v2rayr status            # once
v2rayr status --watch    # one live line with delay and traffic
v2rayr connect --follow  # stay in the terminal with live logs, Ctrl+C disconnects
```

## When a server stops answering

By default, v2rayr stays with your server and tells you. Choose what it should do instead:

| You want | Use |
|---|---|
| Certain servers, one after the other in your order | [Fallback servers](#fallback-servers) |
| Any server, as long as one works | [Switching to any working server](#any-working-server) |
| Always the fastest of a few servers, also while all work | A [group](servers.md#groups) |

### Fallback servers

The server you connect to is your 1st server. You choose the 2nd, the 3rd and so on, and they take over in this order.

In the terminal interface:

1. Select your 2nd server in the list and press `F`. The first time, `y` turns fallback servers on.
2. Press `Enter`. The server is tested at once, so that you know it works.
3. Do the same with your 3rd server.

![Choosing the 3rd server under the list](../public/screenshots/tui-fallback.png)

The line above the list shows the order, and so do the numbers in front of the names. More about the panel: [Terminal interface](tui.md#fallback-servers).

The same in the shell:

```sh
v2rayr fallback set Amsterdam Paris   # your 2nd and 3rd server
v2rayr fallback                       # show the order
v2rayr fallback off                   # turn it off, keep the order
```

Write a name in full, in quotes when it contains spaces, or use the number from `v2rayr server list`: `v2rayr fallback set "Amsterdam 2" 5`.

What happens when the 1st server stops answering:

- The monitor notices it within a minute while you use the connection, and tests your other servers all at once. The first one in your order that works takes over a few seconds later, even if one behind it is faster.
- Ports, system proxy and TUN mode stay as they are, so your programs just go on. Only downloads that were running break off.
- You get a notification. The top bar and `v2rayr status` name the server in use, and `status` also the one it stands in for.
- v2rayr stays there while this server works, because every change breaks running downloads. If it stops answering as well, your 1st server is asked first again.
- If none of them answers, all are tried again: at first after 10 seconds, later once a minute.

To go back yourself, press `p` on your 1st server to test whether it works again, then `Enter`. In the shell, `v2rayr status` shows the commands for both. `v2rayr reconnect` stays with the server in use.

Good to know:

- Connecting to your 2nd or 3rd server by hand makes it the 1st one, and the old 1st gets its place.
- There is room for eight servers behind the 1st. A [group](servers.md#groups) can be one of them: `v2rayr fallback add Europe`. It works as long as one of its servers does.
- They also help when the core keeps stopping with one server. If it does so with each of them, v2rayr disconnects.
- When a subscription no longer offers one of them, v2rayr tells you.
- In TUN mode, v2rayr may ask to reconnect after you choose a server, because TUN has to know its address before.
- A complete custom configuration cannot take over, because nothing can test it. For the same reason, no other server takes over from it.

### Any working server

```sh
v2rayr config set general.auto_switch true
```

The monitor tests all other servers, those of the same subscription first, and moves to the fastest one that works. With fallback servers, this only happens when none of them answers.

> [!NOTE]
> This is off by default, because the new server may be in another country.

## Start with the computer

```sh
v2rayr autostart login    # when you log in
v2rayr autostart boot     # before anyone logs in, asks for administrator rights once
v2rayr autostart status
v2rayr autostart off
```

`on` means `boot`, or `login` if the administrator rights are refused. Autostart connects to the server used last, always as your user and never as root. If the network is not up yet, the connection starts to work once it is.

| System | `login` | `boot` |
|---|---|---|
| Linux | systemd user service | The same, with lingering turned on for your user |
| macOS | launchd agent | Daemon in `/Library/LaunchDaemons` |
| Windows | Registry entry | Scheduled task. Run the command in a terminal started with "Run as administrator" |

**Limits**

- TUN mode needs a password and cannot be started this way. Turn it off to use autostart.
- With FileVault on macOS, the disk is locked until someone enters a password, so `boot` cannot connect before that.
- On macOS and Windows, a connection made at boot shows no notifications.
