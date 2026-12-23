# Subscriptions

A subscription is an address where your provider publishes your servers. Updating it brings in new servers and removes those that are gone.

## Add one

```sh
v2rayr sub add https://example.com/sub --remarks "My provider" --interval 720
```

The servers are fetched right away. If that fails, the subscription is still stored, and `v2rayr sub update` tries again.

## Update

```sh
v2rayr sub update               # all that are turned on
v2rayr sub update "My provider" # only this one
v2rayr sub update --all         # also those that are turned off
v2rayr sub update --proxy       # only through the connection
```

| Update | Goes |
|---|---|
| Started by you | Directly. If that fails while you are connected, through the proxy |
| With `--proxy`, or `Ctrl+U` | Only through the proxy, never directly |
| Automatic | Through the proxy first |

> [!TIP]
> Use `--proxy` when the address of your provider should not be visible in your network.

### Update automatically

The interval is given in minutes. An empty value turns it off.

```sh
v2rayr sub set "My provider" auto_update_interval 720
```

Updates run in the background while you are connected, and otherwise while the terminal interface is open. A running connection is not touched. A failed update is tried again after 15 minutes.

For a scheduler such as cron, `v2rayr sub update --due` updates only the subscriptions whose interval has passed.

## Filter servers

Only servers whose name matches a regular expression are kept:

```sh
v2rayr sub set "My provider" filter "Germany|Netherlands"
v2rayr sub update "My provider"
```

## Quota and expiry

If the provider sends them, `v2rayr sub list`, `v2rayr sub show` and the Subscriptions tab show the used data and the end date, as of the last update.

While connected, you get one notification when 90% of the quota is used, and one when the subscription ends within three days.

## When your server disappears

If an update removes the server you used last, `connect` without a server, `reconnect` and autostart use the fastest known server of the same subscription, and tell you which one.

## Other fields

```sh
v2rayr sub set "My provider" user_agent "v2rayN/7.0"   # some providers answer by client
v2rayr sub set "My provider" enabled false
```
