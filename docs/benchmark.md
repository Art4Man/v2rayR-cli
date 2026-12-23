# Benchmark

v2rayr 0.2.0 compared with [v2rayN](https://github.com/2dust/v2rayN) 7.25.6, both on Linux with the same Xray core, the same server and the same geo files. Measured on December 23 and 24, 2026.

v2rayN is a full desktop app and v2rayr runs in a terminal, so less memory is expected. What the difference buys you is a client that also fits on a small server or an old laptop.

## Results

Each number is the median. The range is in brackets.

| | v2rayN | v2rayr |
|---|---|---|
| Start until usable | 1.9 s (1.4 to 12.5) | 0.01 s (0.003 to 0.07) |
| Memory, connected, app open | 324 MB (319 to 336) | 7.5 MB (7.5 to 7.5) |
| Memory, connected, in the background | 243 MB (240 to 268) | 5.6 MB (5.6 to 5.9) |
| Memory, app open, 1,000 servers | 325 MB (316 to 346) | 9.0 MB (9.0 to 9.0) |
| Paste 1,000 servers until saved | 0.13 s (0.12 to 0.15) | 0.04 s (0.03 to 0.07) |
| Download through the proxy | 1.07 GB/s (0.68 to 1.32) | 1.21 GB/s (0.56 to 1.47) |
| Size of the download | 134 MB, with cores | 5 MB, the core is downloaded on the first connect |

Memory is without Xray, which needs another 16 to 35 MB with either app.

The download speed counts as equal: both use the same core, and the ranges overlap.

## Processor

Share of one processor core, without Xray:

| | v2rayN | v2rayr |
|---|---|---|
| Background, no traffic | 0.4 % (0.2 to 0.7) | 0.1 % (0.1 to 0.3) |
| Background, download at 10 MB/s | 0.6 % (0.5 to 0.7) | 0.2 % (0.1 to 0.4) |
| App open, no traffic | 0.3 % (0.2 to 0.7) | 0.6 % (0.3 to 1.2) |
| App open, download at 10 MB/s | 0.4 % (0.3 to 1.1) | 0.6 % (0.3 to 1.1) |

Both are so low that you will not notice them.

## Where v2rayN is better

- With the app open, v2rayN used a little less processor time than v2rayr.
- Xray itself worked more with v2rayr: 0.44 s of processor time per GB, against 0.34 s with v2rayN. The reason is that v2rayr counts the traffic from the start. With the speed display of v2rayN turned on, it was 0.48 s.
- The download of v2rayN already contains the cores. v2rayr has an [offline archive](installation.md#offline-archive) for that.

## How it was measured

- **Machine:** an Ubuntu 24.04 container (arm64) on an Apple M1, with 8 processor cores and 4 GB of memory.
- **Programs:** the released files of both apps, with their default settings, except for the address of the connection test. Both used Xray 26.12.22.
- **Server:** a VLESS server and a web server inside the same container, so the internet connection plays no role.
- **Start:** until the v2rayN window is visible, or until v2rayr has drawn its server list. 20 starts each.
- **Memory:** proportional set size (PSS) of all processes of the app. 3 runs each.
- **Processor:** over 40 seconds, at least 85 seconds after v2rayN started and 18 seconds after v2rayr started. 3 runs each, 2 for v2rayr with 1,000 servers.
- **Background:** the v2rayN window is minimized. v2rayr is closed with `q`, and its monitor keeps running.
- **Speed:** 30 downloads of 1 GB each.

## Limits

- v2rayN ran on a virtual screen without a graphics card. On a normal desktop its numbers can differ.
- Other programs were running on the same computer, which explains the wide ranges for start, speed and processor. In an earlier test on a quieter computer, v2rayN started in 1.1 s. The memory numbers hardly changed between runs.
- Nothing was measured on macOS or Windows.
