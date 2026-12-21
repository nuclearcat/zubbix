<!--
  SPDX-License-Identifier: LGPL-2.1-or-later
  SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
  Author: Denys Fedoryshchenko <denys.f@collabora.com>
-->

<p align="center">
  <img src="data/org.zubbix.Zubbix.svg" width="80" height="80" alt="">
</p>

<h1 align="center">Zubbix</h1>

<p align="center">
  <strong>Zabbix alerts in your Linux system tray</strong><br>
  Review active problems, get desktop alerts and open events in your browser.
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#try-the-demo">Demo</a> ·
  <a href="#connect-to-zabbix">Connect</a> ·
  <a href="#alert-settings">Alerts</a> ·
  <a href="#shortcuts">Shortcuts</a>
</p>

<p align="center">
  <picture>
    <source media="(max-width: 520px) and (prefers-color-scheme: dark)" srcset="docs/screenshots/compact-dark.png">
    <source media="(max-width: 520px)" srcset="docs/screenshots/compact-light.png">
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/overview-dark.png">
    <img src="docs/screenshots/overview-light.png" width="560" alt="Seven sample problems sorted by severity. The newest alert reports an unreachable monitoring agent on node-03.">
  </picture>
  <br>
  <em>All hosts, server addresses and incidents shown here are fictional.</em>
</p>

Zubbix is a native client for **Debian and Ubuntu** built with Rust, GTK 4 and libadwaita. It uses the Zabbix 6.0+ API for read-only monitoring. You can acknowledge problems, leave comments and take other actions in the Zabbix web interface.

## From the tray

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/tray-dark.png">
  <img align="right" width="380" src="docs/screenshots/tray-light.png" alt="Tray menu with three problem previews, refresh, a one-hour pause and preferences.">
</picture>

The **tray icon** reflects the highest active severity. Supported panels show a problem count beside it. To exclude Information and Not classified from that number, open **Preferences → Background** and set **Count at or Above** to **Warning**. The tray menu and problem list still show the full total. Notification settings stay unchanged.

Pause bars mean alerts are muted. An exclamation mark means the last check failed.

The menu previews up to three problems, highest severity first. Click the icon or choose **Show Problems** for the full list. Search by host, problem, severity or event ID, then filter by state or sort by age. Select a row or a tray preview to open the event in your browser.

**Closing the window keeps monitoring active.** Reopen Zubbix from the tray or your application launcher. Choose **Quit** to stop.

<br clear="right">

## Install

Download the **[latest release](https://github.com/nuclearcat/zubbix/releases/latest)** for Debian 12+ or Ubuntu 24.04+. Choose the `.deb` and its matching `.deb.sha256` file for your architecture. Use `amd64` for 64-bit Intel or AMD machines and `arm64` for 64-bit ARM.

From the folder containing both files, verify the download and install it with APT.

```sh
deb="zubbix_0.1.2_$(dpkg --print-architecture).deb"
sha256sum -c "$deb.sha256" && sudo apt install "./$deb"
```

You can also verify the build with `gh attestation verify "$deb" --repo nuclearcat/zubbix`. Launch **Zubbix** from Applications to [connect your server](#connect-to-zabbix), or [try the demo](#try-the-demo) first.

> **No tray icon on GNOME?** Enable [AppIndicator and KStatusNotifierItem Support](https://extensions.gnome.org/extension/615/appindicator-support/). On Debian, the package is `gnome-shell-extension-appindicator`. You can still receive notifications and reopen Zubbix from Applications without a tray host.

## Try the demo

Run `zubbix --demo` to explore the client without a server or API token. If you're [building from source](#build-from-source), use `make demo` instead.

1. Press **Ctrl+F** and search for `#4609` to find the database problem on `db-primary-01`.
2. Select **Simulate Alert**. You'll see an alert for `node-03` even though the search hides the new row.
3. Choose **View** to clear the filter and highlight the new event.

Demo mode uses local sample data and temporary preferences. It leaves saved connections untouched, keeps alerts inside the app and opens no external links. Press **Ctrl+Q** to exit.

## Build from source

Install [Rust 1.88 or newer](https://www.rust-lang.org/tools/install) with Cargo. The packaging script uses Python 3.11 or newer, included in the supported distributions.

```sh
sudo apt install git build-essential pkg-config libgtk-4-dev libadwaita-1-dev \
    libglib2.0-dev-bin libdbus-1-dev ca-certificates python3 desktop-file-utils dpkg-dev
git clone https://github.com/nuclearcat/zubbix.git
cd zubbix
make deb
sudo apt install ./dist/zubbix_*_$(dpkg --print-architecture).deb
```

The package installs the launcher, notification actions, D-Bus service, icon and manual page. For a per-user installation, use `make install` and launch `~/.local/bin/zubbix`. Remove that installation with `make uninstall`. Both targets accept `PREFIX` and `DESTDIR`.

## Connect to Zabbix

1. Launch **Zubbix** and enter your frontend URL, such as `https://monitor.example.test/zabbix/`. Keep any reverse proxy path. An address ending in `api_jsonrpc.php` also works.
2. In Zabbix, create an API token for an account with read access to the hosts you monitor. Allow [`problem.get`](https://www.zabbix.com/documentation/current/en/manual/api/reference/problem/get) to list problems and [`trigger.get`](https://www.zabbix.com/documentation/current/en/manual/api/reference/trigger/get) to check monitoring status and display host names. If Zabbix denies access to `trigger.get`, Zubbix shows trigger IDs and may include problems from disabled hosts.
3. Paste the token into **API Token**. Leave **Remember Token** on to use your desktop keyring, or turn it off for a session-only connection.
4. Select **Connect**. Zubbix verifies the connection before saving it. The first successful check fills the list silently.
5. Open **Preferences** and choose **Send Test Notification**. Enable **Start at Login** if you want Zubbix to start hidden with a saved token.

<p align="center">
  <img src="docs/screenshots/setup.png" width="385" alt="Connection form with a fictional server URL, an empty API token field and instructions for creating a token.">
  <img src="docs/screenshots/preferences.png" width="385" alt="Preferences showing separate notification and tray thresholds. Five of six problems count at Warning or above.">
</p>

## Alert settings

By default, Zubbix checks **every minute** and alerts you to new **Warning or higher** problems that are neither acknowledged nor suppressed. Zubbix excludes problems involving disabled hosts, triggers or items from the list, tray and alerts. Filtering the list leaves your alert settings unchanged.

| In Preferences | What you can change |
| --- | --- |
| Check for Problems | Choose an interval from 15 seconds to 10 minutes. |
| Minimum Severity | Select the lowest severity that should interrupt you. |
| Include Acknowledged / Suppressed | Include either group in new alerts independently. |
| Show Problem Details | Turn off host and problem names in notifications and remove tray previews. |
| Show Problem Count | Show a count beside the tray icon on supported panels. |
| Count at or Above | Choose the lowest severity to include in the tray count. The default is **All severities**. A live preview shows how many match. |

Select a desktop notification to reveal the problem, or use **Open in Zabbix** to go straight to the event. When several problems arrive together, Zubbix groups them and shows the highest severity first. While the window has focus, you get a single in-app alert with a **View** button.

Use the bell to pause notifications for **15 minutes**, **1 hour** or **4 hours**. Checks continue, and paused alerts are never replayed.

## Shortcuts

| Shortcut | Action |
| --- | --- |
| <kbd>Ctrl</kbd> + <kbd>F</kbd> | Search. Use `#1234` for an exact event ID. |
| <kbd>Ctrl</kbd> + <kbd>R</kbd> or <kbd>F5</kbd> | Check now |
| <kbd>Ctrl</kbd> + <kbd>O</kbd> | Open the Zabbix problems page in your browser |
| <kbd>Ctrl</kbd> + <kbd>,</kbd> | Open Preferences |
| <kbd>Ctrl</kbd> + <kbd>?</kbd> | Show keyboard shortcuts |
| <kbd>Esc</kbd> or <kbd>Alt</kbd> + <kbd>←</kbd> | Close search or go back |
| <kbd>Ctrl</kbd> + <kbd>W</kbd> | Hide the window |
| <kbd>Ctrl</kbd> + <kbd>Q</kbd> | Quit Zubbix |

## Privacy and reliability

<details>
<summary><strong>Where do my token and settings go?</strong></summary>

- Saved tokens go to the Linux Secret Service under `org.zubbix.Zubbix`, keyed by the normalized server URL. If the keyring cannot save the token, Zubbix warns you and keeps the connection in memory for this session.
- The browser uses your normal Zabbix login. Links never include the API token. Use HTTPS with a certificate trusted by your system. Zubbix refuses redirects and requires explicit consent for unencrypted remote HTTP.
- Private JSON files under `$XDG_CONFIG_HOME/zubbix/` (normally `~/.config/zubbix/`) store the URL and preferences. Zubbix stores no problem history on disk. Your desktop may retain past notifications.
- **Forget Connection** removes the local profile, saved credential and optional `$XDG_CONFIG_HOME/autostart/org.zubbix.Zubbix.desktop` entry. Revoke the token in Zabbix if you want to invalidate it on the server.

</details>

<details>
<summary><strong>What happens if a check fails or an alert is missing?</strong></summary>

- Zubbix keeps the last successful list visible, marks it stale and retries with increasing delays up to 15 minutes. Three consecutive failures trigger one monitoring warning when notifications are enabled.
- Checks read snapshots of unresolved trigger problems. An incident that starts and clears between checks can be missed. Shorten the interval if brief incidents matter.
- Check your desktop notification permissions, Do Not Disturb and lock-screen privacy settings. If no session bus is available, keep the window open.
- Zubbix supports Zabbix 6.0 and later. It checks `apiinfo.version` without credentials, then uses JSON-RPC authentication for 6.0–6.2 or a bearer token from 6.4 onward. Responses are limited to 16 MiB. Invalid or oversized snapshots cannot clear a valid list.

</details>

## Development

The client targets GTK 4.8+ and libadwaita 1.2+. GTK layouts live in `data/*.ui`. Rust handles monitoring, API validation, storage, notification actions and the tray protocol. The GTK and libadwaita C bindings are isolated in `src/native.rs`.

| Command | Purpose |
| --- | --- |
| `make check` | Run tests, Rust formatting checks, Clippy and desktop file validation. |
| `make test-ui` | Test the GTK workflow in a private session. Requires `xvfb xauth dbus-daemon`. |
| `make source` | Write a source archive with the lockfile, license and screenshots to `dist/`. |

Tests use synthetic API responses, temporary settings and a local D-Bus peer. No live credentials are needed.

### Publishing a release

The [Debian packages workflow](https://github.com/nuclearcat/zubbix/actions/workflows/debs.yml) builds native packages for both architectures on pushes to `main`, pull requests and manual runs. It tests installation on Debian 12 and 13 and Ubuntu 24.04 and 26.04.

To publish, update the version in `Cargo.toml`, `Cargo.lock`, `data/changelog` and the installation example above. Once the checks pass, push an annotated tag named `v<version>` with the release notes in its message. The tag build repeats the checks, attests both packages and the source archive, and publishes them with SHA-256 checksums.

See the [Zabbix API](https://www.zabbix.com/documentation/current/en/manual/api), [StatusNotifierItem specification](https://specifications.freedesktop.org/status-notifier-item/latest/) and [GNOME notification guidelines](https://developer.gnome.org/hig/patterns/feedback/notifications.html).

## License

Zubbix is available under the [GNU Lesser General Public License, version 2.1 or later](https://spdx.org/licenses/LGPL-2.1-or-later.html). The full text is in `LICENSE`.

Copyright (C) 2026 Collabora Ltd. Written by Denys Fedoryshchenko <denys.f@collabora.com>.
