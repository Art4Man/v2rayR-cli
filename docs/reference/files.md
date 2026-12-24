# Files and environment

## Folder

`v2rayr config path` prints the folder in use.

| System | Default |
|---|---|
| Linux | `~/.config/v2rayr-cli` |
| macOS | `~/Library/Application Support/v2rayr-cli` |
| Windows | `%APPDATA%\v2rayr-cli` |

| File | Content |
|---|---|
| `servers.json` | Servers, with their credentials |
| `subscriptions.json` | Subscriptions |
| `routing_rulesets.json` | Rulesets |
| `config.json` | [Settings](settings.md) |
| `bin/` | Xray, sing-box, `geoip.dat` and `geosite.dat` |
| `logs/` | Logs of the cores and of v2rayr |

The other files describe the running connection and are managed by v2rayr.

> [!TIP]
> Use commands instead of editing the files. They lock the files and check the values, also while other v2rayr processes are running.

## Environment variables

| Variable | Effect |
|---|---|
| `V2RAYR_CONFIG_DIR` | Use this folder instead of the default |
| `V2RAYR_GITHUB_TOKEN` | Token for GitHub requests when cores are downloaded, for example in CI where the limit for anonymous requests is reached quickly |

## Logs

| Log | Shown by | Turn off |
|---|---|---|
| Sites you opened, and the way they went | `v2rayr logs` | `logging.network_log_enabled` |
| What v2rayr did | `v2rayr logs --app` | `logging.app_log` |

Logs stay on your computer. Remove site names you do not want to share before you send them to someone.

## What is sent over the network

v2rayr has no telemetry. Apart from your own traffic, it makes these requests:

| Request | When | Where |
|---|---|---|
| Test page | On connect, every 30 seconds while you use the connection, every 2 minutes while you do not, and in server tests | `ping.http_ping_url`, Google by default, through the server |
| Your address | `v2rayr ip`, or `i` | `api.ip.sb` |
| Subscriptions | On update | The address of the subscription |
| Cores, geo files, new versions | When you install or update them, or when automatic updates are on | GitHub |
| DNS | While connected | `dns.remote_dns`, `dns.direct_dns` and `dns.bootstrap_dns` |
| Download test | `v2rayr speed test`, or `b` | The test file, or `--url` |
