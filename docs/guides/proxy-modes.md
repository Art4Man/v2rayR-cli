# System proxy, TUN and LAN

After you connect, the server is available on two local ports. These options decide who uses them.

| | Only the ports | System proxy | TUN mode |
|---|---|---|---|
| Used by | Programs you set up | Browsers and most apps | Every program |
| Administrator rights | No | No | On every connect, except with a [persistent tunnel](#switch-servers-without-a-gap) |
| Extra program | No | No | sing-box |
| Key | | `S` | `t` |

Start with the system proxy. Use TUN mode when a program ignores it.

## Only the ports

Enter `127.0.0.1` and the port in the program's proxy settings: 10808 for SOCKS5, 10809 for HTTP. For programs in the terminal:

```sh
export https_proxy=http://127.0.0.1:10809 http_proxy=http://127.0.0.1:10809
curl https://example.com
```

The ports are `inbound.socks_port` and `inbound.http_port`. For one connection, use `v2rayr connect --socks-port 1080`.

## System proxy

```sh
v2rayr connect --system-proxy
v2rayr proxy on
v2rayr proxy off
v2rayr proxy status
```

It works on macOS, Windows, GNOME and KDE. If it cannot be set, v2rayr says so and shows it as off. The choice is remembered: `v2rayr disconnect` clears the system proxy, and the next connect sets it again until you run `v2rayr proxy off`. If the core crashes and cannot be restarted, the monitor clears it, so that your browser does not stay without a connection. With the [kill switch](reliability.md#kill-switch) it stays set.

## TUN mode

TUN mode adds a virtual network card that catches the traffic of every program.

```sh
v2rayr core install-singbox
v2rayr config set general.tun_mode true
v2rayr reconnect
```

It uses sing-box, also when your server runs on Xray. Creating the network card needs administrator rights:

- **macOS and Linux** ask for your `sudo` password.
- **Windows** needs a terminal started with "Run as administrator".

IPv6 goes through the tunnel as well. On Linux systems with IPv6 turned off, the tunnel only has IPv4. It then blocks IPv6, because a network card that still has it would let traffic out past the tunnel. Other computers cannot connect to this one over IPv6 either, for example with SSH. If that concerns you, `v2rayr connect` warns you and shows the command that gives the tunnel IPv6.

> [!NOTE]
> [Autostart](reliability.md#start-with-the-computer) cannot start TUN mode, because nobody is there to enter the password.

If TUN mode stops, programs use the internet directly. The [kill switch](reliability.md#kill-switch) blocks them until it is back.

## Switch servers without a gap

When you connect to another server, v2rayr first ends the old connection, with the virtual network card and the system proxy. For about a second, your programs use the internet directly and sites see your own address. To prevent that:

```sh
v2rayr config set general.persist_tunnel true
```

Or turn on **Persist tunnel** in the Settings tab. v2rayr then replaces only the server and leaves the rest on:

- Nothing goes past the connection. Programs wait a moment, usually less than a second, and downloads that are running have to start again.
- TUN mode does not ask for your password again.
- If the new server does not start, v2rayr goes back to the old one.

The [kill switch](reliability.md#kill-switch) closes this gap too, and protects you when the connection stops by itself. You can use both.

v2rayr still makes a completely new connection when more than the server changes, for example after you changed the ports or turned TUN mode on or off. The same goes for connecting to the same server again, which helps when something hangs.

## Share with the local network

Let a phone, a TV or another computer use your connection:

```sh
v2rayr config set inbound.lan_password "<password>"
v2rayr config set inbound.allow_lan true
v2rayr reconnect
```

On the other device, enter as SOCKS or HTTP proxy:

| Field | Value |
|---|---|
| Server | The local address of this computer, such as `192.168.1.20` |
| Port | `10810` (`inbound.lan_port`) |
| Username | `v2rayr` (`inbound.lan_username`) |
| Password | The one you set |

> [!WARNING]
> Without a password, everyone in the network can use the SOCKS and HTTP ports, and v2rayr warns about it on every connect. SOCKS and HTTP proxies also do not encrypt the password on its way through the local network, so do not reuse an important one.
