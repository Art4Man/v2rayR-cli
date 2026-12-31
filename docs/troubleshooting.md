# Troubleshooting

Start with these two commands. They show the state and the last problems:

```sh
v2rayr status --check
v2rayr logs --app
```

## `No traffic`: connected, but nothing gets through

The core runs, but the server does not answer.

1. Try the other servers: `v2rayr connect --fastest`, or press `f`.
2. If none works, get new ones: `v2rayr sub update`.
3. If the update fails as well, the address of your provider may be blocked. Ask the provider for a new one.

To have this handled automatically, choose a [2nd and a 3rd server](guides/reliability.md#fallback-servers) that take over, or let v2rayr use [any working server](guides/reliability.md#any-working-server).

## `No internet`

This computer has no network, so the server is not the reason. The connection continues by itself when the network is back.

## Connected, but sites are still blocked

The program probably does not use the connection. Compare the two addresses:

```sh
v2rayr ip
v2rayr ip --direct
```

If they differ, the connection works. Turn on the [system proxy or TUN mode](guides/proxy-modes.md) so that your programs use it.

If only certain sites are blocked, look which way they went with `v2rayr logs`. A site marked as direct or blocked needs a [rule](guides/routing.md), or `v2rayr config set routing.routing_mode global`.

## The delay is shown, but pages do not open

A TCP ping (`Ctrl+R`, `speed ping`) only shows that the port answers. Test with a real request: `p`, or `v2rayr speed ping --real`.

## The core cannot be downloaded

GitHub may be blocked in your network.

- Use the [offline archive](installation.md#offline-archive).
- Or connect with another client first and pass its proxy: `https_proxy=http://127.0.0.1:<port> v2rayr core install`.
- Or set the path of a core you already have: `v2rayr config set core.xray_path <path>`.

## sing-box is downloaded although I use Xray

The server you connect to or test cannot run on Xray. The line below the list, or `connect`, says which server it is and why. The [reasons](installation.md#cores) are for example no encryption or a certificate that is not checked. The other servers stay on Xray.

## The port is already in use

Another proxy client probably uses the same ports. Stop it, or choose others:

```sh
v2rayr config set inbound.socks_port 20808
v2rayr config set inbound.http_port 20809
v2rayr connect
```

## No internet after a crash

If the system proxy still points to v2rayr although nothing is running, clear it:

```sh
v2rayr proxy off
```

## The kill switch blocks the internet

That is what the [kill switch](guides/reliability.md#kill-switch) is for: the connection stopped, and nothing may go past it until it is back. `v2rayr status` shows what stopped. Connect to another server, or end the protection:

```sh
v2rayr disconnect
```

In TUN mode, a restart of the computer ends it as well. The system proxy stays set over a restart, until v2rayr runs again.

## TUN mode does not start

- **It needs sing-box:** `v2rayr core install-singbox`.
- **It needs administrator rights:** on Windows, start the terminal with "Run as administrator". On macOS and Linux, `sudo` must work for your user.
- **Another VPN is active:** disconnect it, because both change the routes of the computer.
- **It says `nft`:** the [kill switch](guides/reliability.md#kill-switch) needs the package `nftables` on Linux.

## A setting has no effect

A running connection keeps its old settings. Run `v2rayr reconnect`.

## No notifications on Linux

Install `notify-send` (package `libnotify`, on Debian and Ubuntu `libnotify-bin`).

## Report a problem

[Open an issue](https://github.com/Art4Man/v2rayR-cli/issues) with:

- your system and the output of `v2rayr --version`
- the output of `v2rayr status`
- the matching lines of `v2rayr logs --app`

> [!CAUTION]
> Never post share links, subscription addresses, or the files `servers.json` and `subscriptions.json`. They contain your credentials.
