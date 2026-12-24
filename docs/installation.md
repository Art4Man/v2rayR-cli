# Installation

## Supported systems

| System | Processors | Notes |
|---|---|---|
| macOS | Apple silicon, Intel | |
| Linux | x86-64, ARM64 | Static binaries that run on every distribution |
| Windows | x86-64 | |

## Install

### Homebrew (macOS and Linux)

```sh
brew install Art4Man/tap/v2rayr-cli
```

### Installer script

macOS and Linux:

```sh
curl -LsSf https://github.com/Art4Man/v2rayR-cli/releases/latest/download/v2rayr-cli-installer.sh | sh
```

Windows:

```powershell
powershell -c "irm https://github.com/Art4Man/v2rayR-cli/releases/latest/download/v2rayr-cli-installer.ps1 | iex"
```

The script puts `v2rayr` in Cargo's `bin` folder, `~/.cargo/bin` unless `CARGO_HOME` is set, and adds the folder to your `PATH`. Rust is not needed.

### Archive

Download the archive for your system from the [releases page](https://github.com/Art4Man/v2rayR-cli/releases), unpack it and put `v2rayr` in a folder of your `PATH`.

### Offline archive

For networks where GitHub is blocked. Get the archive with `offline` in its name from someone who can reach the releases page:

| System | Archive |
|---|---|
| macOS, Apple silicon | `v2rayr-offline-macos-arm64.tar.gz` |
| macOS, Intel | `v2rayr-offline-macos-x64.tar.gz` |
| Linux, x86-64 | `v2rayr-offline-linux-x64.tar.gz` |
| Linux, ARM64 | `v2rayr-offline-linux-arm64.tar.gz` |
| Windows | `v2rayr-offline-windows-x64.zip` |

It contains v2rayr, Xray, the geo files and this documentation. Unpack it and run `v2rayr` from that folder: the files in `cores/` are installed at the first start.

> [!IMPORTANT]
> sing-box is not included. [TUN mode](guides/proxy-modes.md#tun-mode) and [servers that need sing-box](how-it-works.md#cores) still have to download it.

### From source

Needs a current stable [Rust toolchain](https://rustup.rs).

```sh
git clone https://github.com/Art4Man/v2rayR-cli.git
cd v2rayR-cli
cargo install --path .
```

## Cores

v2rayr downloads the core it needs on the first connection, in the version it was tested with, and checks its SHA-256. It says which server needs the core and why. You can also do it in advance:

```sh
v2rayr core install            # Xray and the geo files
v2rayr core install-singbox    # sing-box
```

Most servers run on Xray. sing-box is needed for:

- TUN mode
- TUIC, AnyTLS and Hysteria2 servers, Shadowsocks plugins, and the transports `h2` and `quic`
- VLESS and Trojan servers without encryption, and servers whose certificate is not checked. Xray refuses both, except for unencrypted servers in a local network
- Servers you set to it with `C`

`--tag latest` installs the newest version instead of the tested one. To use a core that is already on your computer, set its path:

```sh
v2rayr config set core.xray_path /usr/local/bin/xray
```

## Update

```sh
v2rayr update             # install the newest version now
v2rayr update --auto on   # check once a day while connected, off by default
```

Every download is checked against its SHA-256. The new version is used from the next start on, and a running connection is not interrupted. Update a Homebrew installation with `brew upgrade v2rayr-cli`.

The geo files behind rules like `geosite:cn` have their own update:

```sh
v2rayr core update-geo
v2rayr config set general.auto_update_geo true   # once a week while connected
```

## Uninstall

First stop everything that v2rayr runs, and note where it keeps its files:

```sh
v2rayr disconnect
v2rayr autostart off
v2rayr config path
```

Then remove the program with `brew uninstall v2rayr-cli`, or delete the `v2rayr` file.

> [!CAUTION]
> The folder printed by `v2rayr config path` holds your servers. Delete it only if you do not need them any more. `v2rayr config backup <file>` saves them first.
