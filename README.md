# Rusty Downloader

A fast, cross-platform download manager written in Rust — a port of
[Xtreme Download Manager](https://github.com/subhra74/xdm) with a macOS-style interface.

<p align="center">
  <img src="docs/screenshot-light.png" width="49%" alt="Rusty Downloader, light appearance"/>
  <img src="docs/screenshot-dark.png" width="49%" alt="Rusty Downloader, dark appearance"/>
</p>

## Features

- **Segmented downloads**: up to 32 connections per file. Like XDM, a download starts on one
  connection and keeps splitting the largest remaining piece into free connection slots, so every
  connection stays busy until the end.
- **Pause and resume**, across restarts and crashes; `If-Range` makes sure a changed file is not
  resumed into a corrupt one.
- **HLS video streams** (`.m3u8`): picks the best variant, AES-128 decryption, separate audio tracks;
  with [ffmpeg](https://ffmpeg.org) installed, streams are muxed and saved as MP4.
- **Queue** with a limit on simultaneous downloads, a global **speed limit**, retries with backoff,
  and adaptation to servers that limit connections.
- **Categories** that pick the folder by file type, file name or site.
- **Browser extension** for Chrome, Edge, Brave and Firefox ([`browser-extension/`](browser-extension)):
  takes over downloads with the browser's cookies and headers, lists the videos a page plays,
  and sends all file links on a page. The app's endpoint (`127.0.0.1:8597`) also speaks the XDM
  extension's protocol.
- HTTP, HTTPS and SOCKS5 **proxies**.
- Light and dark appearance that follows the system.

## Install

Download the latest build from the [Releases](../../releases) page:

| Platform | File |
|---|---|
| macOS 11+ (Apple silicon and Intel) | `…-macos-universal.dmg` — drag the app to Applications. It is not notarized: the first time, right-click it and choose **Open**. |
| Windows 10/11 | `…-windows-x86_64.zip` — unzip and run `rusty-downloader.exe`. |
| Linux x86_64 | `…-linux-x86_64.tar.gz` — unpack and run `./install.sh`, or run the binary directly. |
| Browser extension | `rusty-downloader-chrome-….zip` and `rusty-downloader-firefox-….xpi` — see [browser-extension/README.md](browser-extension/README.md#install). |

## Command line

```sh
rusty-downloader                          # open the window
rusty-downloader https://example.com/a.iso   # open the window and add a link
rusty-downloader get https://example.com/a.iso -o ~/Downloads -n 16   # download in the terminal
rusty-downloader get https://example.com/video/master.m3u8 -O "My video"   # HLS stream
rusty-downloader daemon                   # queue + browser integration, no window
```

`get` resumes when run again with the same link and folder. See `rusty-downloader --help`.

## Build from source

Needs a recent stable Rust toolchain.

```sh
cargo build --release
./target/release/rusty-downloader
```

`cargo build --release --no-default-features` builds a terminal-only binary without the GUI.

## Project layout

| Crate | What it does |
|---|---|
| `rdm-core` | The engine: segment planner, HTTP workers and coordinator, HLS parser and downloader, speed limiter. No UI. |
| `rdm-manager` | The download list, queue, categories and settings, persisted as JSON. |
| `rdm-integration` | The local HTTP endpoint for the browser extension. |
| `rusty-downloader` | The app: CLI, daemon and the egui GUI. |
| `browser-extension/` | The Chrome and Firefox extension (one source tree, Manifest V3). |

Compared with XDM, the splitting rules live in a pure, unit-tested `SegmentPlan` instead of inside
the downloader class; the manager is observed through snapshots and events instead of UI callbacks;
and the browser endpoint hands captures to the app over a channel instead of calling into it.

## Releases

Pushing a tag such as `v0.1.0` (or "Run workflow" on the Release workflow with a version) runs `.github/workflows/release.yml`, which builds the macOS `.dmg`
(universal), the Windows `.zip` and the Linux `.tar.gz`, and publishes them as a GitHub release.

## License

GPL-3.0-or-later, like XDM. Icons are from [MingCute](https://github.com/Richard9394/MingCute)
(Apache-2.0); see `crates/rusty-downloader/assets/icons/mingcute/NOTICE`.
