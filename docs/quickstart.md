# Quickstart

Get from nothing to a working connection in a few minutes.

**You need** a share link (`vless://`, `vmess://`, `trojan://`, `ss://`, ...) or a subscription address (`https://...`) from your provider. v2rayr is a client and does not come with servers.

## 1. Install

macOS and Linux:

```sh
curl -LsSf https://github.com/Art4Man/v2rayR-cli/releases/latest/download/v2rayr-cli-installer.sh | sh
```

Windows:

```powershell
powershell -c "irm https://github.com/Art4Man/v2rayR-cli/releases/latest/download/v2rayr-cli-installer.ps1 | iex"
```

Open a new terminal and check it:

```sh
v2rayr --version
```

Homebrew, archives and offline installation are described in [Installation](installation.md).

## 2. Connect

Choose the interface you prefer. Both do the same and can be mixed.

### In the terminal interface

```sh
v2rayr
```

On the first start, paste your link or subscription address and press `Enter`. v2rayr adds the servers, downloads the core, tests the servers and connects to the fastest one. At the end it asks whether browsers and most apps should use the connection.

Press `q` to close the window. **The connection stays up.** `d` disconnects.

### With commands

```sh
# Add a single server
v2rayr import "vless://..."

# or a subscription, whose servers are fetched right away
v2rayr sub add https://example.com/sub

# Test all servers and connect to the fastest
v2rayr connect --fastest --system-proxy
```

> [!NOTE]
> The first connection downloads the core, the program that talks to the server. This happens once.

## 3. Check it

```sh
v2rayr status   # state, server and delay
v2rayr ip       # the address that sites see
```

`v2rayr ip --direct` shows your address without the proxy, to compare.

## 4. Choose your route

The default route sends Chinese sites directly and everything else through the server. If you are somewhere else, choose another one:

```sh
v2rayr routing list
v2rayr routing set default-bypass-iran
v2rayr reconnect
```

In the terminal interface, press `R`. You can also [make your own route](guides/routing.md#make-your-own-route).

## 5. Disconnect

```sh
v2rayr disconnect
```

This also clears the system proxy that v2rayr set.

## Next steps

- [Choose which programs use the connection](guides/proxy-modes.md)
- [Have a 2nd server ready in case the first one fails](guides/reliability.md#fallback-servers)
- [Start with the computer](guides/reliability.md#start-with-the-computer)
- [Write your own routing rules](guides/routing.md)
- [Fix a connection that does not work](troubleshooting.md)
