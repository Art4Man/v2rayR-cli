# Automation

Every command works without questions or a terminal, so scripts, schedulers and AI agents can use v2rayr.

## JSON output

Add `--output json` to any command:

```sh
v2rayr status --output json
```

- **Standard output** holds one JSON document. Progress and warnings go to standard error.
- A command that has nothing to return prints `{"ok": true}`.
- `logs --follow` and `status --watch` print one object per line until you stop them. `status --watch` adds `uploaded_bytes` and `downloaded_bytes` to the fields of `status`.
- A wrong command line (exit code 2) is reported as plain text on standard error.

Errors have the same form everywhere:

```json
{
  "error": {
    "code": "server_not_found",
    "hint": "v2rayr server list",
    "matches": null,
    "message": "Server not found: nowhere"
  }
}
```

| Field | Content |
|---|---|
| `code` | Stable name of the problem, see below |
| `message` | Explanation for people |
| `hint` | What to try next, often a command, or `null` |
| `matches` | For `ambiguous`: the `id` and `name` of everything that fits |

`--output plain` prints tab-separated lines for lists, handy with `cut` and `awk`.

## Exit codes

| Code | Meaning | `error.code` |
|---|---|---|
| 0 | Works | |
| 1 | Any other error | `error`, `fetch_failed`, `in_use` (disconnect before removing it), `already_exists` |
| 2 | Wrong command line | |
| 3 | Not connected | `not_connected`, `restarting` |
| 4 | No traffic gets through | `no_traffic`, `no_answer` |
| 5 | Not found, or the name fits several | `server_not_found`, `subscription_not_found`, `ambiguous`, `no_server` |
| 6 | This computer has no internet | `offline` |

## Check the connection

`v2rayr status` only looks and always succeeds. `v2rayr status --check` tests the connection and uses the exit code.

```sh
v2rayr status --check >/dev/null 2>&1
case $? in
  0) echo "works" ;;
  3) v2rayr connect --fastest ;;
  4) v2rayr connect --fastest ;;
  6) echo "no internet, nothing to do" ;;
esac
```

> [!NOTE]
> With `--output json`, `status --check` still prints the state document when the connection does not work. The problem is in `state` and in the exit code.

Important fields of `v2rayr status --output json`:

| Field | Content |
|---|---|
| `state` | `connected`, `no_traffic`, `offline`, `restarting` (it stopped, and v2rayr starts it again) or `disconnected` |
| `working` | `true`, `false`, or `null` when it was not tested |
| `delay_ms` | Delay of the last test |
| `server`, `server_id` | The server in use, or the one used by the next connect |
| `instead_of`, `instead_of_id` | Your 1st server, while a [fallback server](reliability.md#fallback-servers) is used in its place, otherwise `null` |
| `socks_port`, `http_port` | Where the proxy listens |
| `system_proxy`, `tun` | Who uses the connection |
| `kill_switch` | Programs are blocked when the connection drops, or right now because it did |
| `reconnect_needed` | Settings were changed after the connection was started |

## Recipes

Add servers from a file and connect to the best one:

```sh
v2rayr import - < links.txt
v2rayr connect --fastest --output json
```

Have two servers ready in case the first one fails:

```sh
v2rayr server select Frankfurt
v2rayr fallback set Amsterdam Paris
v2rayr connect
```

Get the ID of every VLESS server with [jq](https://jqlang.org):

```sh
v2rayr server list --output json | jq -r '.[] | select(.config_type == "vless") | .id'
```

Find sites that failed:

```sh
v2rayr logs -n 200 --output json | jq '.[] | select(.problem != null)'
```

Update subscriptions from cron, only those that are due:

```txt
*/30 * * * * v2rayr sub update --due
```

## Try things without risk

Use another folder for a script or an experiment, so that your real servers stay untouched:

```sh
export V2RAYR_CONFIG_DIR="$(mktemp -d)"
v2rayr server list
```

> [!IMPORTANT]
> This separates files, not the computer. The system proxy, TUN mode and autostart always change the whole system, and two connections need different ports.

## For AI agents

- Use `--output json` and decide by exit code and `error.code`, not by the text.
- Refer to servers by `id`. Names can appear twice.
- Pass `--yes` to `server prune`, which otherwise asks. `--dry-run` shows the result first: `dead` lists the servers, `removed` counts them.
- `connect` returns once the connection was tested. It does not have to run in the background. If the server does not answer and there are [fallback servers](reliability.md#fallback-servers), it waits up to a minute until one of them has taken over. `server` and `instead_of` then say which.
- TUN mode and `autostart boot` need administrator rights and may ask for a password.
