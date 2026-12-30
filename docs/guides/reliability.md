# Reliability

A connection keeps running after you close the terminal. A small background process, the monitor, watches it until you disconnect.

## What the monitor does

- Opens a test page through the server every 30 seconds while you use the connection or look at its state, and every 2 minutes otherwise. After a pause, the first site you open starts a test. So do waking up from sleep and changing the network.
- Tests again at once when a test fails. Reports a problem only when the server has not answered for 15 seconds, because a single test often fails.
- Tells your network and the server apart: when this computer is offline, nothing is changed.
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

## Switch away from a dead server

```sh
v2rayr config set general.auto_switch true
```

When the server stops answering, the monitor tests your other servers, those of the same subscription first, and moves the connection to the fastest one that works. Ports, system proxy and TUN mode stay as they are. [Persist tunnel](proxy-modes.md#switch-servers-without-a-gap) does the same when you switch by hand.

> [!NOTE]
> This is off by default, because the new server may be in another country.

A [group](servers.md#groups) is the alternative when you want to choose the servers yourself.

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
