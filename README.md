# Culprit

**Find out if it's your Wi-Fi, your router or your provider.**

Culprit sits quietly in your tray, checks each part of your connection every few seconds, and tells you in plain English where it broke. When your provider says "it all looks fine our end", hit **Export complaint pack** and send them a timeline of every drop.

Free, open source, private (everything stays on your computer), and uses roughly 10 MB a day to monitor.

> Culprit's logs support a complaint. They don't replace your provider's own line or speed tests.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/overview-dark.png">
    <img src="docs/images/overview-light.png" alt="Culprit's overview: the path from this computer to the internet, a day of drops for each part of the connection, network usage and speed tests" width="860">
  </picture>
</p>

## What it looks like

**When your connection drops**, the path shows exactly where it broke and the banner says whose side it's on:

<p align="center"><img src="docs/images/live-drop.png" alt="The connection to BT drops: the path breaks between the router and BT, and the banner turns red" width="860"></p>

**Hover over anything** for a plain-English explanation, open a problem to see what Culprit saw at the time, and export the lot for your provider:

<p align="center"><img src="docs/images/tour.png" alt="Clicking through the Overview, Timeline, Speed and Usage views, then opening the complaint pack export" width="860"></p>

| Timeline | Speed |
|---|---|
| <img src="docs/images/timeline.png" alt="Timeline view with every problem listed and one opened up"> | <img src="docs/images/speed.png" alt="Speed view with every test against the promised speed"> |
| **Usage** | **Complaint pack** |
| <img src="docs/images/usage.png" alt="Usage view with the network usage chart and what Culprit itself sends"> | <img src="docs/images/export.png" alt="The Export complaint pack window"> |

<sub>Screenshots use the built-in demo data.</sub>

## Download

Get the latest version from [Releases](../../releases): a `-setup.exe` for Windows, a `.dmg` for macOS, and an `.AppImage`, `.deb` or `.rpm` for Linux.

Culprit isn't code-signed yet, so your system might warn you the first time you open it:

- **Windows:** if SmartScreen says it "protected your PC", click **More info**, then **Run anyway**.
- **macOS:** if it says the app can't be opened, right-click it and choose **Open**.
- **Linux:** an `.AppImage` may need making executable first (`chmod +x`).

The macOS and Linux versions haven't been tested yet. If something doesn't work, please open an issue.

Every release is built by GitHub Actions from the code in this repo. To check your download is the same file, compare its SHA-256 with the one listed on the release page (also in `SHA256SUMS.txt`):

```powershell
Get-FileHash .\Culprit_0.1.1_x64-setup.exe -Algorithm SHA256
```

On macOS or Linux, use `shasum -a 256 <file>`. Each release also links a VirusTotal scan of every file.

## How it decides who's to blame

Every 5 seconds (you can set 2–30), Culprit checks each link in the chain separately:

| Layer | How it's checked |
|---|---|
| **Wi-Fi / local link** | Is the interface connected? Wi-Fi signal strength (dBm) from the OS. |
| **Router** | A ping to your default gateway. |
| **Provider** | A ping to the first hop past your router that belongs to your provider (found with a short traceroute; CGNAT `100.64.0.0/10` counts as the provider's). |
| **Internet** | Pings to `1.1.1.1`, `8.8.8.8` and `9.9.9.9`. Counted as down only if **all** of them fail. |
| **DNS** | A timed name lookup every 30 seconds. |

A layer is **down** after 3 checks in a row get no reply, and **slow** at more than 2% loss in a minute or 3× its usual latency. The first matching rule wins:

| If… | Blame |
|---|---|
| Your Wi-Fi is disconnected | Your Wi-Fi |
| Wi-Fi signal is below −75 dBm and the router is losing packets | Your Wi-Fi (weak signal) |
| Your router stops answering | Your router |
| Router fine, provider hop and internet both down | **Provider** |
| Router and provider hop fine, internet down | **Provider / upstream** |
| Everything answers but name lookups fail | DNS |
| Internet slow | Slow, blamed on the first slow layer |

Drops of the same kind less than 30 s apart count as one. Sleep is recorded as "not monitoring", never as a drop. The rules live in [`verdict.rs`](crates/culprit-core/src/verdict.rs) and are tested in [`verdict_tests.rs`](crates/culprit-core/src/verdict_tests.rs).

## Will it eat my data?

| Activity | Default | Data per day |
|---|---|---|
| Pings to router, provider hop and 3 internet anchors every 5 s | on | ~5–10 MB |
| DNS check every 30 s | on | < 1 MB |
| Update check, at start-up and once a day | on | < 1 MB |
| Speed tests, **Standard**: 4 a day, capped at ~100 MB each | home broadband | ~400 MB |
| Speed tests, **Light**: 2 a day, capped at ~25 MB each | your choice | ~50 MB |
| Speed tests **Off** | your choice | 0 |

Speed tests pause on metered connections and wait while you're busy. Culprit shows exactly how much it has used itself, under **Usage**.

## Building

You need [Rust](https://rustup.rs) (stable). On Linux, also: `libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev`. There's no JavaScript build step: the UI in `ui/` is plain HTML, CSS and ES modules.

```sh
cargo run -p culprit              # the desktop app
cargo run -p culprit -- --demo    # with demo data (separate database, no probes)
cargo test -p culprit-core        # verdict engine, storage, PDF tests
cargo run -p culprit-core --bin culprit-cli             # headless monitor in a terminal
cargo run -p culprit-core --bin culprit-cli -- demo out # write a demo complaint pack to ./out
```

Installers: `cargo install tauri-cli --version "^2"` then `cargo tauri build`. Tagging `v*` builds Windows, macOS (universal) and Linux packages via GitHub Actions.

To work on the UI without building, serve `ui/` (`python -m http.server -d ui`); outside the app it uses mock data from `ui/dev/mock.js`.

## Layout

```
crates/culprit-core   Rust core: probes, verdict engine, SQLite storage, speed tests, PDF/CSV export, CLI
src-tauri               Tauri 2 shell: window, tray icon + popover, autostart, notifications, IPC
ui                      The interface (no framework, no build step)
docs                    Design mockup and README screenshots
```

## Updates

Culprit checks GitHub for a newer release when it starts and once a day after that. If there is one, it asks before doing anything: **Update now**, **Not now** or **Skip this version**, or turn the checks off altogether (also in Settings). Updates are signed, and Culprit won't install one that wasn't signed by this project. On Linux, only the AppImage can update itself; `.deb` and `.rpm` installs link to the release page instead.

## Privacy

No accounts, no telemetry. The only network traffic is what's listed above (also shown in the app under **Usage → About this app's network activity**). Personal details for the complaint pack are optional, stored locally, and only written into exports.

## Licence

MIT
