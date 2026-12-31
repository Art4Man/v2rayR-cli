# Reliability

A connection keeps running after you close the terminal. A small background process, the monitor, watches it until you disconnect.

## What the monitor does

- Opens a test page through the server every 30 seconds while you use the connection or look at its state, and every 2 minutes otherwise. After a pause, the first site you open starts a test. So do waking up from sleep and changing the network.
- Tests again at once when a test fails. Reports a problem only when the server has not answered for 15 seconds, because a single test often fails.
- Tells your network and the server apart: when this computer is offline, nothing is changed.
- Restarts the core when it crashes. If that fails, it clears the system proxy and tells you. With the [kill switch](#kill-switch) it goes on trying instead.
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

## Kill switch

When a connection stops, your programs normally go on without it. They use the internet directly, and sites see your own address. The kill switch blocks them instead, and v2rayr brings the connection back:

```sh
v2rayr config set general.kill_switch true
v2rayr reconnect
```

Or turn on **Kill switch** in the Settings tab and connect again. It is off by default. What it blocks depends on how your programs use the connection:

| | While the connection is down |
|---|---|
| [TUN mode](proxy-modes.md#tun-mode) | Every program is blocked by the firewall of the system |
| [System proxy](proxy-modes.md#system-proxy) | It stays set, so browsers and most apps load nothing. Programs that ignore the system proxy are not blocked |

Use TUN mode when nothing at all may get out.

- v2rayr tries again until the connection works, at first at once and later every 10 seconds.
- Connecting to another server opens no gap. If the new one does not work, everything stays blocked: choose another server or disconnect.
- `v2rayr disconnect`, or `d`, ends the protection. Your programs then use the internet directly. In TUN mode, a restart of the computer does the same.
- A first connection that fails blocks nothing.
- Sites that your [route](routing.md) sends directly still go directly while the connection works.

In TUN mode you still reach your local network, such as a printer. Logins to this computer over SSH and Windows' Remote Desktop go on as well.

**Limits**

- Linux needs the package `nftables`. Most distributions have it already.
- Programs that choose their own way, such as another VPN, are blocked in TUN mode, also while the connection works.
- On Windows, the block ends when somebody ends the process `v2rayr guard`. The monitor starts it again within a few seconds. WSL and virtual machines are not blocked.
- On macOS, a router in your local network still gets the names of the sites you open if it looks them up for you. While the connection is down it does not.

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
