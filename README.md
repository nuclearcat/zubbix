<!--
  SPDX-License-Identifier: LGPL-2.1-or-later
  SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
  Author: Denys Fedoryshchenko <denys.f@collabora.com>
-->

# Zubbix

Zubbix is a Rust desktop client for monitoring active Zabbix trigger problems on Debian and Ubuntu. It runs in the system tray, sends desktop notifications and opens event details in your default browser. All Zabbix API requests are read-only.

## Install

The build targets Debian 12 or later and Ubuntu 24.04 or later with GTK 4.8+, libadwaita 1.2+ and a user D-Bus session. A local Debian package installs the executable, launcher, notification identity, D-Bus service, icon and manual page.

```sh
sudo apt install ./dist/zubbix_0.1.0_$(dpkg --print-architecture).deb
zubbix --demo
```

Use **Simulate Alert** to try a new incident with sample data. Demo mode has a separate application identity and does not request credentials, read the saved server, modify preferences, send system notifications or open live events. Quit the demo and launch **Zubbix** from Applications to connect.

### Build from source

Use a current stable Rust toolchain (Rust 1.88 or newer) with Cargo. On Debian or Ubuntu, install the native build dependencies first.

```sh
sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev \
    libglib2.0-dev-bin libdbus-1-dev ca-certificates python3 \
    desktop-file-utils dpkg-dev
make check
make deb
```

`make deb` builds for the local architecture and writes the package and a SHA-256 checksum to `dist/`. `make source` creates a source archive with the locked dependency versions. To verify the artifacts, run `(cd dist && sha256sum -c *.sha256)`. For a per-user installation, run `make install` and use `make uninstall` to remove that installation. The default prefix is `~/.local`. Both targets accept `PREFIX` and `DESTDIR`.

For development, `cargo run --locked -- --demo` previews the interface. Install the application to give GNOME its desktop file and D-Bus service for notification actions.

## Connect

1. Open **Zubbix**. Enter the address of the frontend, for example `https://monitor.example.com/zabbix`. A URL ending in `api_jsonrpc.php` also works. Keep any reverse proxy path.
2. In Zabbix, open the API tokens page in your user settings. Create a token with read access to the hosts you need. The account must be allowed to use `problem.get`. The client uses `trigger.get` to display host names. Without that permission you can still see problems and their trigger IDs.
3. Paste the token into **API Token**. Leave **Remember Token** enabled to use the desktop keyring, or turn it off for a session-only connection.
4. Choose **Connect**. The client checks the server and token before saving the connection. Current problems appear immediately. The first successful check is silent.
5. In **Preferences**, choose the check interval, alert threshold, acknowledgment and suppression rules, notification privacy and optional **Start at Login**.

The default check interval is one minute. New, unacknowledged and unsuppressed problems at Warning severity or higher generate alerts. The list includes all active trigger problems accessible to the token. The severity filter in the window only affects the list.

## Everyday use

- Activate the tray icon or choose **Show Problems**. Some panels always show a menu on primary click. Launching Zubbix again presents the running application.
- The tray menu previews up to three problems, ordered by highest severity and then newest first. Select a preview to open that event in your browser. **Show Problem Count** displays a count beside the icon on panels that support it.
- Search by problem, host, severity or event ID. Use `#1234` to match an exact event ID. Combine a severity and a state filter, then sort by severity, newest or oldest. Hover over a row to see the full text, start time and event ID.
- Activate a row to open the event in your browser. The browser uses your normal Zabbix login. The API token is never included in links.
- A desktop alert shows the severity, host and problem name. Selecting it opens the list at the new event. A separate action opens the browser. While Zubbix has focus, an in-app alert offers a **View** button. A burst of problems produces one summary with the highest severity first.
- Use the bell to pause alerts for 15 minutes, one hour or four hours. Checks continue while paused. Missed alerts are not replayed when notifications resume.
- Closing the window leaves monitoring active. Use **Quit Zubbix** to stop. The tray icon changes color with the highest active severity, shows pause bars when muted and displays an exclamation mark after a failed check.

| Shortcut | Action |
| --- | --- |
| Ctrl+F | Search |
| Ctrl+R or F5 | Check now |
| Ctrl+O | Open Zabbix problems in the browser |
| Ctrl+, | Preferences |
| Ctrl+? | Keyboard shortcuts |
| Escape or Alt+Left | Close search or go back |
| Ctrl+W | Hide the window |
| Ctrl+Q | Quit |

## Desktop integration

A panel must support StatusNotifierItem and DBusMenu. Ubuntu's default GNOME session usually includes AppIndicators. On GNOME without a tray, install and enable the AppIndicator and KStatusNotifierItem Support extension (Debian package `gnome-shell-extension-appindicator`) and log out and back in if necessary. Without a tray host you can still use notifications and reopen the running client from Applications.

Enable notifications for Zubbix in your desktop settings and choose **Send Test Notification** in Preferences to check delivery. Do Not Disturb and lock-screen privacy settings also apply. Turn off **Show Problem Details** to hide host and problem names in notifications and remove the tray previews. If the session bus itself is unavailable, keep the window open.

**Start at Login** requires a saved token and creates a user autostart entry with `--background`. A missing token or locked keyring brings up setup. **Forget Connection** removes the local server profile, deletes the saved credential and turns off automatic startup. It does not revoke the token on the Zabbix server.

## Data and reliability

- Settings live in `$XDG_CONFIG_HOME/zubbix/` (normally `~/.config/zubbix/`). Private, atomically replaced JSON files store the server URL, keyring preference and monitoring preferences. The optional login entry is `$XDG_CONFIG_HOME/autostart/org.zubbix.Zubbix.desktop`.
- Saved tokens use the Linux Secret Service, such as GNOME Keyring, under `org.zubbix.Zubbix` and the normalized server URL. If storage fails, the client warns you and continues with the in-memory token. There is no plaintext token file, command-line token or environment variable. The application stores no problem history on disk. Your desktop may keep notification history.
- Use HTTPS. System trust roots are used, including locally installed CAs. The client refuses redirects and never disables certificate verification. Remote plain HTTP requires an explicit warning acknowledgment and exposes the token to the network.
- Zabbix 6.0–6.2 uses the legacy JSON-RPC auth field. From 6.4 onward the client sends a bearer token. `apiinfo.version` runs without credentials. A failed check preserves the previous list, marks it stale and retries with backoff capped at 15 minutes. Three consecutive failures trigger one monitoring warning when alerts are enabled.
- Monitoring uses periodic snapshots of unresolved trigger problems. A problem that starts and clears between checks can be missed. Host labels come from a batched trigger lookup. The 16 MiB response limit prevents unbounded downloads. Invalid or oversized problem snapshots cannot clear the last successful list.

## Verification

`make check` runs unit tests, formatting, strict Clippy checks and desktop file validation. The tests use synthetic API responses, private temporary files and a D-Bus peer on local pipes. No live credentials are needed. For a GTK integration test on a development machine, install `xvfb xauth dbus-daemon` and run `make test-ui`.

The GTK layout is in `data/*.ui`. Rust owns application state, the monitoring worker, API validation, storage, notification actions and the tray protocol. The application uses GLib and GIO Rust bindings and a small, isolated GTK/libadwaita C ABI bridge in `src/native.rs`.

Protocol references include the Zabbix [API](https://www.zabbix.com/documentation/current/en/manual/api), [problem.get](https://www.zabbix.com/documentation/current/en/manual/api/reference/problem/get) and [trigger.get](https://www.zabbix.com/documentation/current/en/manual/api/reference/trigger/get) documentation, the [StatusNotifierItem specification](https://specifications.freedesktop.org/status-notifier-item/latest/) and the [GNOME notification guidelines](https://developer.gnome.org/hig/patterns/feedback/notifications.html).

## License

Copyright (C) 2026 Collabora Ltd.

Written by Denys Fedoryshchenko <denys.f@collabora.com>.

Zubbix is distributed under the [GNU Lesser General Public License, version 2.1 or later](https://spdx.org/licenses/LGPL-2.1-or-later.html). The full text of version 2.1 is in `LICENSE` in the source tree.
