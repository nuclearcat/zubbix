// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

use crate::{
    actions::{self, Action, Message},
    api::{self, Secret, Server},
    demo,
    model::{Feed, INTERVALS, ListView, Preferences, Severity, now},
    native::{self, Builder},
    notifications::Alerts,
    storage::{Profile, Store},
    tray::{self, Tray},
    view::{List, local_time},
    worker::{self, Reply, Request, Snapshot},
};
use async_channel::{Receiver, Sender};
use gio::{Application, prelude::*};
use glib::MainContext;
use std::sync::mpsc;

mod editor;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Loading,
    Setup,
    Home,
    Settings,
    RuleEditor,
    Shortcuts,
}

#[derive(Clone, Copy, PartialEq)]
enum Busy {
    Idle,
    Reading,
    Testing,
    Refreshing,
    Forgetting,
}

#[derive(Clone, Copy, PartialEq)]
enum Integration {
    NoBus,
    Waiting,
    NoTray,
    NoTrayDismissed,
    Ready,
}

struct Controller {
    app: Application,
    ui: Builder,
    page: Page,
    rule_return: Page,
    groups_pending: bool,
    busy: Busy,
    list: List,
    events: Sender<Message>,
    worker: Option<mpsc::Sender<Request>>,
    timer: Option<glib::JoinHandle<()>>,
    tray: Option<Tray>,
    integration: Integration,
    store: Store,
    server: Option<Server>,
    remembered: bool,
    prefs: Preferences,
    feed: Feed,
    alerts: Alerts,
    pending: Option<Action>,
    warning: Option<&'static str>,
    demo: bool,
}

fn forward<T: 'static>(rx: Receiver<T>, tx: Sender<Message>, wrap: fn(T) -> Message) {
    MainContext::default().spawn_local(async move {
        while let Ok(value) = rx.recv().await {
            if tx.try_send(wrap(value)).is_err() {
                break;
            }
        }
    });
}

pub fn start(app: &Application, demo: bool, tx: Sender<Message>, rx: Receiver<Message>) {
    let store = Store::new();
    let (tray_tx, tray_rx) = async_channel::bounded(32);
    let tray = app
        .dbus_connection()
        .and_then(|bus| Tray::register(bus, tray_tx).ok());
    forward(tray_rx, tx.clone(), Message::Desktop);
    let worker = if demo {
        None
    } else {
        let (requests, replies) = worker::start(store.clone());
        forward(replies, tx.clone(), Message::Api);
        Some(requests)
    };
    let mut controller = Controller::new(app, demo, store, tx.clone(), worker);
    controller.tray = tray;
    if controller.tray.is_none() && controller.integration != Integration::NoBus {
        controller.integration = Integration::NoTray;
    }
    if demo {
        let profile = Profile {
            url: "https://monitor.example.com/".into(),
            remembered: false,
        };
        controller.reply(Reply::Connected(profile, Ok(demo::snapshot()), None));
    } else {
        controller.request(Request::Restore, Busy::Reading);
    }
    glib::timeout_add_seconds_local(30, move || {
        actions::send(&tx, Action::Tick);
        glib::ControlFlow::Continue
    });
    MainContext::default().spawn_local(async move {
        while let Ok(message) = rx.recv().await {
            match message {
                Message::User(action) => controller.action(action),
                Message::Desktop(event) => controller.desktop(event),
                Message::Api(reply) => controller.reply(reply),
            }
        }
    });
}

impl Controller {
    fn new(
        app: &Application,
        demo: bool,
        store: Store,
        tx: Sender<Message>,
        worker: Option<mpsc::Sender<Request>>,
    ) -> Self {
        native::install_css(include_str!("../data/style.css"));
        let ui = Builder::new(include_str!("../data/window.ui"));
        let prefs = if demo {
            Ok(Preferences::default())
        } else {
            store.preferences()
        };
        let warning = prefs
            .is_err()
            .then_some("Could not read preferences. Using the defaults.");
        let prefs = prefs.unwrap_or_default();
        let controller = Self {
            app: app.clone(),
            ui,
            page: Page::Loading,
            rule_return: Page::Settings,
            groups_pending: false,
            busy: Busy::Idle,
            list: List::default(),
            events: tx.clone(),
            worker,
            timer: None,
            tray: None,
            integration: if app.dbus_connection().is_some() {
                Integration::Waiting
            } else {
                Integration::NoBus
            },
            store,
            server: None,
            remembered: false,
            prefs,
            feed: Feed::default(),
            alerts: Alerts::default(),
            pending: None,
            warning,
            demo,
        };
        controller.populate();
        actions::bind(app, &controller.ui, &tx);
        controller.ui.get("window").set_property("application", app);
        controller
    }

    fn populate(&self) {
        self.ui.show("simulate", self.demo);
        self.ui.show("test_notice", !self.demo);
        self.ui.show("open_server", !self.demo);
        self.ui.show("forget", !self.demo);
        self.ui.enable("account", !self.demo);
        self.ui.get("interval").set_property(
            "selected",
            INTERVALS
                .iter()
                .position(|t| *t == self.prefs.interval)
                .unwrap_or(2) as u32,
        );
        for (name, severity) in [
            ("minimum", self.prefs.minimum),
            ("count_minimum", self.prefs.count_minimum),
        ] {
            self.ui.get(name).set_property("selected", severity as u32);
        }
        for (name, value) in [
            ("notify", self.prefs.notify),
            ("ack", self.prefs.include_acknowledged),
            ("suppressed", self.prefs.include_suppressed),
            ("details", self.prefs.show_details),
            ("tray_count", self.prefs.show_count),
            ("count_ack", self.prefs.count_acknowledged),
            ("login", !self.demo && self.store.autostart()),
        ] {
            self.ui.get(name).set_property("active", value);
        }
        self.rule_summary();
    }

    fn page(&mut self, page: Page) {
        if self.page == Page::Setup && page != Page::Setup {
            self.ui.get("token").set_property("text", "");
        }
        self.page = page;
        actions::enable(&self.app, "search", page == Page::Home);
        let name = match page {
            Page::Loading => "loading",
            Page::Home => "home",
            Page::Setup => "setup",
            Page::Settings => "settings",
            Page::RuleEditor => "rule_editor",
            Page::Shortcuts => "shortcuts",
        };
        self.ui
            .get("pages")
            .set_property("visible-child-name", name);
        if page == Page::Home {
            self.render();
        }
        if page == Page::Settings {
            self.confirm(false);
        }
    }

    fn render(&mut self) {
        if self.page == Page::Home && self.ui.get("window").property::<bool>("visible") {
            self.list
                .render(&self.ui, &self.feed, &self.prefs.problem_filter);
        }
    }

    fn show(&mut self) {
        self.ui.present();
        self.render();
    }

    fn request(&mut self, request: Request, busy: Busy) {
        if self.busy != Busy::Idle {
            return;
        }
        let Some(worker) = &self.worker else {
            return;
        };
        if worker.send(request).is_err() {
            self.ui
                .toast("Monitoring stopped unexpectedly. Restart Zubbix.");
            return;
        }
        self.busy = busy;
        self.schedule();
        self.status();
    }

    fn schedule(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.abort();
        }
        if self.busy != Busy::Idle || self.server.is_none() || self.demo {
            return;
        }
        let delay = self.prefs.delay(self.feed.failures);
        let tx = self.events.clone();
        self.timer = Some(MainContext::default().spawn_local(async move {
            glib::timeout_future_seconds(delay as u32).await;
            actions::send(&tx, Action::Refresh);
        }));
    }

    fn reply(&mut self, reply: Reply) {
        let previous = self.busy;
        if !matches!(reply, Reply::HostGroups(_)) {
            self.busy = Busy::Idle;
        }
        match reply {
            Reply::Setup(profile, error) => {
                self.pending = None;
                self.alerts.clear(&self.app);
                self.server = None;
                self.remembered = false;
                self.feed = Feed::default();
                if previous == Busy::Forgetting {
                    self.warning = None;
                    self.disable_autostart();
                    self.list
                        .render(&self.ui, &self.feed, &self.prefs.problem_filter);
                    self.restore_view();
                }
                self.setup(profile.as_ref(), error);
                self.show();
            }
            Reply::Connected(profile, snapshot, warning) => {
                self.alerts.clear(&self.app);
                self.server = Some(profile.server().expect("validated profile"));
                self.remembered = profile.remembered;
                if previous == Busy::Testing && !self.remembered {
                    self.disable_autostart();
                }
                self.warning = warning.or(self.warning.filter(|_| previous == Busy::Reading));
                self.feed = Feed::default();
                self.restore_view();
                self.page(Page::Home);
                self.snapshot(snapshot);
                if let Some(action) = self.pending.take() {
                    self.action(action);
                }
            }
            Reply::Rejected(error) => {
                self.setup_error(Some(&error));
                self.show();
            }
            Reply::Updated(snapshot) => self.snapshot(snapshot),
            Reply::HostGroups(result) => {
                // Suggestions never complete or reschedule a monitoring request.
                self.groups_pending = false;
                if self.page == Page::RuleEditor {
                    self.populate_groups(result.ok());
                }
                return;
            }
            Reply::ForgetFailed(message) => {
                self.ui.toast(message);
                self.confirm(false);
            }
        }
        self.status();
        self.schedule();
    }

    fn snapshot(&mut self, snapshot: Snapshot) {
        let new = match snapshot {
            Ok(problems) => self.feed.accept(problems, &self.prefs, now()),
            Err(error) => {
                self.feed.failed(error.to_string());
                vec![]
            }
        };
        let foreground = self.demo || self.ui.get("window").property::<bool>("is-active");
        if let Some((id, preview)) =
            self.alerts
                .update(&self.app, &self.feed, new, &self.prefs, foreground)
        {
            self.ui.alert(&preview, id);
        }
        self.status();
        if self.page == Page::RuleEditor {
            self.preview_rule();
        }
        self.render();
    }

    fn setup(&mut self, profile: Option<&Profile>, error: Option<&str>) {
        self.ui
            .get("url")
            .set_property("text", profile.map(|p| p.url.as_str()).unwrap_or(""));
        self.ui.get("token").set_property("text", "");
        self.ui
            .get("remember")
            .set_property("active", profile.is_none_or(|p| p.remembered));
        self.ui.get("http_consent").set_property("active", false);
        self.ui.show("cancel_connection", self.server.is_some());
        self.page(Page::Setup);
        self.url_changed();
        self.setup_error(error);
        native::focus(&self.ui.get(if profile.is_some() { "token" } else { "url" }));
    }

    fn setup_error(&self, error: Option<&str>) {
        self.ui.show("setup_error", error.is_some());
        self.ui.label("setup_error", error.unwrap_or(""));
    }

    fn url_changed(&self) {
        let http = Server::parse(&self.ui.text("url")).is_ok_and(|s| s.requires_consent());
        self.ui.show("http_consent", http);
        self.ui.show("url_hint", !http);
        self.ui.get("http_consent").set_property("active", false);
    }

    fn connect(&mut self) {
        if self.busy != Busy::Idle || self.page != Page::Setup {
            return;
        }
        let server = match Server::parse(&self.ui.text("url")) {
            Ok(s) => s,
            Err(e) => {
                self.setup_error(Some(&e.to_string()));
                native::focus(&self.ui.get("url"));
                return;
            }
        };
        let raw = Secret::new(self.ui.text("token"));
        let token = Secret::new(raw.trim().to_owned());
        if let Err(e) = api::validate_token(&token) {
            self.setup_error(Some(&e.to_string()));
            native::focus(&self.ui.get("token"));
            return;
        }
        if server.requires_consent() && !self.ui.active("http_consent") {
            self.setup_error(Some("Use HTTPS or explicitly allow unencrypted HTTP."));
            native::focus(&self.ui.get("http_consent"));
            return;
        }
        self.setup_error(None);
        self.request(
            Request::Connect {
                server,
                token,
                remember: self.ui.active("remember"),
            },
            Busy::Testing,
        );
    }

    fn confirm(&self, visible: bool) {
        self.ui.show("forget", !self.demo && !visible);
        self.ui.show("forget_confirm", visible);
        if visible {
            native::focus(&self.ui.get("cancel_forget"));
        }
    }

    fn disable_autostart(&mut self) {
        if self.store.autostart() && self.store.set_autostart(false).is_err() {
            self.ui.toast("Could not remove the login entry.");
        }
        self.ui
            .get("login")
            .set_property("active", self.store.autostart());
    }

    fn status(&self) {
        let connected = self.server.is_some();
        let idle = self.busy == Busy::Idle;
        let testing = self.busy == Busy::Testing;
        let refreshing = self.busy == Busy::Refreshing;
        let blocked = testing || self.busy == Busy::Forgetting;
        let offline = self.feed.error.is_some();
        let paused = self.prefs.snoozed_until > now();
        let quiet = paused || !self.prefs.notify;

        self.ui.enable("credentials", !testing);
        self.ui.enable("connect", idle);
        self.ui.enable("cancel_connection", !testing);
        self.ui.enable("settings", !blocked);
        self.ui.enable("do_forget", idle);
        self.ui.label(
            "connect_label",
            if testing { "Connecting…" } else { "Connect" },
        );
        for (name, show) in [("connect_spinner", testing), ("spinner", refreshing)] {
            self.ui.get(name).set_property("spinning", show);
            self.ui.show(name, show);
        }
        for (name, enable) in [
            ("refresh", connected && idle),
            ("preferences", connected && !blocked),
            (
                "open",
                (connected || self.busy == Busy::Reading) && !self.demo,
            ),
            ("simulate", self.demo),
            ("snooze", self.prefs.notify),
            ("resume", quiet),
        ] {
            actions::enable(&self.app, name, enable);
        }

        if let Some(tray) = &self.tray {
            tray.update(tray::Summary::new(
                &self.feed,
                &self.prefs,
                connected,
                paused,
                self.demo,
            ));
        }
        let Some(server) = &self.server else {
            return;
        };
        self.ui.get("server_title").set_property(
            "subtitle",
            if self.demo {
                "Demo · Sample data"
            } else {
                server.title()
            },
        );
        self.ui.get("account").set_property(
            "subtitle",
            if self.demo {
                "Demo connection"
            } else {
                server.url()
            },
        );
        self.ui.get("account").set_property(
            "title",
            if self.remembered {
                "Server and Saved Token"
            } else {
                "Server and Session Token"
            },
        );
        self.ui.get("bell").set_property(
            "icon-name",
            if quiet {
                "notifications-disabled-symbolic"
            } else {
                "preferences-system-notifications-symbolic"
            },
        );
        let mut status = if offline {
            "Offline"
        } else if self.demo {
            "Preview"
        } else {
            "Connected"
        }
        .to_owned();
        if let Some(updated) = self.feed.updated {
            let format = if now().saturating_sub(updated) > 86400 {
                "%d %b %H:%M"
            } else {
                "%H:%M:%S"
            };
            status.push_str(&format!("  ·  Updated at {}", local_time(updated, format)));
        }
        let alert_status = if !self.prefs.notify {
            "Notifications off".to_owned()
        } else if paused {
            format!(
                "Paused until {}",
                local_time(self.prefs.snoozed_until, "%H:%M")
            )
        } else {
            String::new()
        };
        if !alert_status.is_empty() {
            status.push_str(&format!("  ·  {alert_status}"));
        }
        self.ui.label("status", &status);
        self.ui
            .get("notify_row")
            .set_property("subtitle", &alert_status);
        let dot = self.ui.get("status_dot");
        native::style(&dot, "success", !offline);
        native::style(&dot, "error", offline);
        let mut tray_tip = false;
        let message = if let Some(error) = &self.feed.error {
            let stale = if self.feed.updated.is_some() {
                " Showing the last successful check."
            } else {
                ""
            };
            Some(format!("{error}{stale} Retrying automatically."))
        } else if let Some(warning) = self.warning {
            Some(warning.to_string())
        } else if self.prefs.problem_filter.error().is_some() {
            Some("The saved problem filter is invalid. Edit or clear it in Preferences to restore filtered results.".into())
        } else if self.prefs.problem_filter.active()
            && self
                .feed
                .problems
                .iter()
                .any(|p| p.groups.is_empty() && self.prefs.problem_filter.evaluate(p).is_none())
        {
            Some("Some host groups are unavailable. Filtered results skip unknown matches. Check trigger.get access to read groups and exclude disabled hosts.".into())
        } else if self.integration == Integration::NoBus && !self.demo {
            Some(
                "Desktop integration is unavailable. Keep the window open to monitor problems."
                    .into(),
            )
        } else if self.feed.missing_hosts {
            Some("Some host names are missing. Without trigger.get access, problems from disabled hosts may appear.".into())
        } else if self.integration == Integration::NoTray && !self.demo {
            tray_tip = true;
            Some("No tray icon detected. Enable AppIndicator support or reopen Zubbix from Applications. Monitoring continues when you close this window.".into())
        } else {
            None
        };
        self.ui.show("banner_settings", !tray_tip);
        self.ui.show("dismiss_tray_tip", tray_tip);
        self.ui.show("banner", message.is_some());
        if let Some(text) = message {
            self.ui.label("banner_text", &text);
        }
        for name in ["minimum", "ack_row", "suppressed_row"] {
            self.ui.enable(name, self.prefs.notify);
        }
        self.ui.enable("count_minimum", self.prefs.show_count);
        self.ui.enable("count_ack_row", self.prefs.show_count);
        let count_preview = if self.prefs.show_count && !offline && self.feed.updated.is_some() {
            format!(
                "Counting {} of {}",
                self.feed.tray_count(&self.prefs),
                self.feed.problems.len()
            )
        } else {
            String::new()
        };
        self.ui
            .get("count_minimum")
            .set_property("subtitle", count_preview);
        self.ui.enable("login_row", self.remembered && !self.demo);
        let hint = if self.demo {
            "Settings in this demo are temporary."
        } else if self.integration == Integration::NoBus {
            "No desktop session bus. Keep the window open to continue monitoring."
        } else if self.integration == Integration::Ready {
            "Closing the window keeps monitoring in the tray. Choose Quit to stop."
        } else if self.integration == Integration::Waiting {
            "Looking for a system tray. Reopen Zubbix from Applications."
        } else {
            "No tray host detected. Monitoring continues after closing the window. Reopen Zubbix from Applications."
        };
        self.ui
            .get("background_group")
            .set_property("description", hint);
        self.ui.get("login_row").set_property(
            "subtitle",
            if self.remembered {
                "Start monitoring with the window hidden"
            } else {
                "Remember the token to enable automatic startup"
            },
        );
    }

    fn save_preferences(&mut self, prefs: Preferences) {
        if self.prefs == prefs {
            return;
        }
        let reschedule = self.prefs.interval != prefs.interval;
        if !prefs.audible(now()) || self.prefs.show_details != prefs.show_details {
            self.alerts.clear(&self.app);
        } else {
            self.alerts.reconcile(&self.app, &self.feed, &prefs);
        }
        self.prefs = prefs;
        if !self.demo && self.store.save_preferences(&self.prefs).is_err() {
            self.ui
                .toast("Could not save preferences. Changes apply to this session only.");
        }
        if reschedule {
            self.schedule();
        }
        self.status();
    }

    fn restore_view(&mut self) {
        let view = self.prefs.list;
        self.list
            .restore(&self.ui, view, &self.prefs.problem_filter);
        actions::set_sort(&self.app, view.sort);
    }

    fn save_view(&mut self, list: ListView) {
        self.save_preferences(Preferences {
            list,
            ..self.prefs.clone()
        });
    }

    fn open(&mut self, event: Option<u64>) {
        if self.demo {
            self.show();
            self.ui
                .toast("Demo only. Connected problems open in your browser.");
            return;
        }
        let Some(server) = &self.server else {
            return;
        };
        // Only use numeric IDs for a current event. Never accept a URL from a
        // desktop action, a host name, a trigger or a notification payload.
        let url = if let Some(id) = event {
            let Some(problem) = self.feed.find(id) else {
                self.ui.present();
                self.ui.toast("This problem is no longer active.");
                return;
            };
            server.event_url(problem)
        } else {
            server.problems_url()
        };
        let events = self.events.clone();
        gio::AppInfo::launch_default_for_uri_async(
            url.as_str(),
            gio::AppLaunchContext::NONE,
            gio::Cancellable::NONE,
            move |result| {
                if result.is_err() {
                    actions::send(&events, Action::LaunchError);
                }
            },
        );
    }

    fn desktop(&mut self, event: tray::Event) {
        use tray::Event::*;
        if let Show(Some(id)) | Preferences(Some(id)) = &event {
            self.ui.get("window").set_property("startup-id", id);
        }
        match event {
            Available(available) => {
                if available {
                    self.integration = Integration::Ready;
                } else if self.integration != Integration::NoTrayDismissed {
                    self.integration = Integration::NoTray;
                }
                self.status();
            }
            Show(_) => {
                if self.server.is_some() && self.page != Page::Setup {
                    self.page(Page::Home);
                }
                self.show();
            }
            Refresh => self.action(Action::Refresh),
            Open => self.open(None),
            Problem(id) => self.open(Some(id)),
            ToggleSnooze => self.action(Action::Snooze(if self.prefs.audible(now()) {
                60
            } else {
                0
            })),
            Preferences(_) => self.action(Action::Preferences),
            Quit => self.action(Action::Quit),
        }
    }

    fn action(&mut self, action: Action) {
        use Action::*;
        match action {
            Open | Review(_) | Event(_) if self.busy == Busy::Reading => {
                self.pending = Some(action);
            }
            Show => self.show(),
            Hide => {
                if self.app.dbus_connection().is_none()
                    || (self.server.is_none() && self.busy == Busy::Idle)
                {
                    self.app.quit();
                } else {
                    if self.page == Page::Setup && self.busy != Busy::Testing {
                        self.page(Page::Home);
                    }
                    self.ui.show("window", false);
                    if self.list.view() != self.prefs.list {
                        // A notification review cleared the filters temporarily.
                        self.restore_view();
                    }
                }
            }
            Quit => {
                self.alerts.clear(&self.app);
                self.app.quit();
            }
            Back => match self.page {
                Page::RuleEditor => self.page(self.rule_return),
                Page::Setup if self.server.is_some() && self.busy != Busy::Testing => {
                    self.page(Page::Settings)
                }
                Page::Settings | Page::Shortcuts if self.busy != Busy::Forgetting => {
                    self.page(Page::Home)
                }
                Page::Home => self.ui.get("search_toggle").set_property("active", false),
                _ => {}
            },
            Preferences | Shortcuts => {
                if self.server.is_some() && !matches!(self.busy, Busy::Forgetting | Busy::Testing) {
                    self.page(if matches!(action, Preferences) {
                        Page::Settings
                    } else {
                        Page::Shortcuts
                    });
                    self.show();
                }
            }
            Search if self.page == Page::Home => {
                self.ui.get("search_toggle").set_property("active", true);
                native::focus(&self.ui.get("search"));
            }
            Resize if self.list.needs_resize(&self.ui) => self.render(),
            SearchToggled => {
                if self.ui.active("search_toggle") {
                    native::focus(&self.ui.get("search"));
                } else {
                    self.ui.get("search").set_property("text", "");
                    self.render();
                }
            }
            Filter => {
                self.list.reset_page();
                if let Some(view) = self.list.changed(&self.ui) {
                    self.save_view(view);
                }
                self.render();
            }
            Sort(sort) => {
                self.list.set_sort(sort);
                self.save_view(ListView {
                    sort,
                    ..self.prefs.list
                });
                self.render();
            }
            More => {
                self.list.more();
                self.render();
            }
            Reset => {
                let view = self.list.clear(&self.ui);
                self.save_view(view);
                self.render();
            }
            Open => self.open(None),
            Event(id) => self.open(Some(id)),
            Review(id) if self.server.is_some() && self.busy != Busy::Testing => {
                self.page(Page::Home);
                self.show();
                self.list
                    .review(&self.ui, &self.feed, &self.prefs.problem_filter, id);
            }
            LaunchError => {
                self.show();
                self.ui.toast("Could not open your default browser.");
            }
            DismissTrayTip if self.integration == Integration::NoTray => {
                self.integration = Integration::NoTrayDismissed;
                self.status();
            }
            Refresh if self.demo => {
                self.snapshot(Ok(self.feed.problems.clone()));
                self.ui.toast("Demo refreshed.");
            }
            Refresh if self.server.is_some() => self.request(Request::Refresh, Busy::Refreshing),
            Tick => {
                if self.page == Page::Home && self.ui.get("window").property::<bool>("visible") {
                    self.list.update_ages();
                }
                if self.prefs.snoozed_until != 0 && self.prefs.snoozed_until <= now() {
                    let mut prefs = self.prefs.clone();
                    prefs.snoozed_until = 0;
                    self.save_preferences(prefs);
                }
            }
            Snooze(minutes) if self.server.is_some() => {
                let mut prefs = self.prefs.clone();
                prefs.notify = true;
                self.ui.get("notify").set_property("active", true);
                prefs.snoozed_until = if minutes > 0 { now() + minutes * 60 } else { 0 };
                self.save_preferences(prefs);
            }
            EditRule if matches!(self.page, Page::Settings | Page::Home) => self.edit_rule(),
            ApplyRule if self.page == Page::RuleEditor => self.apply_rule(),
            PreviewRule if self.page == Page::RuleEditor => self.preview_rule(),
            InsertGroup(include) if self.page == Page::RuleEditor => self.insert_group(include),
            InsertToken(token) if self.page == Page::RuleEditor => self.insert_token(token),
            ClearRule if self.page == Page::RuleEditor => {
                self.ui.get("rule_text").set_property("text", "");
                native::focus(&self.ui.get("rule_view"));
            }
            Save => {
                let selected = |name| self.ui.get(name).property::<u32>("selected") as usize;
                let Some(&interval) = INTERVALS.get(selected("interval")) else {
                    return;
                };
                let Some(&minimum) = Severity::ALL.get(selected("minimum")) else {
                    return;
                };
                let Some(&count_minimum) = Severity::ALL.get(selected("count_minimum")) else {
                    return;
                };
                let notify = self.ui.active("notify");
                self.save_preferences(crate::model::Preferences {
                    interval,
                    notify,
                    minimum,
                    include_acknowledged: self.ui.active("ack"),
                    include_suppressed: self.ui.active("suppressed"),
                    show_details: self.ui.active("details"),
                    show_count: self.ui.active("tray_count"),
                    count_minimum,
                    count_acknowledged: self.ui.active("count_ack"),
                    snoozed_until: if notify { self.prefs.snoozed_until } else { 0 },
                    ..self.prefs.clone()
                });
            }
            Login if !self.demo => {
                let enabled = self.ui.active("login");
                if self.store.autostart() != enabled && self.store.set_autostart(enabled).is_err() {
                    self.ui.get("login").set_property("active", !enabled);
                    self.ui.toast("Could not change the login entry.");
                }
            }
            Edit if !self.demo => {
                let profile = self.server.as_ref().map(|s| Profile {
                    url: s.url().into(),
                    remembered: self.remembered,
                });
                self.setup(profile.as_ref(), None);
            }
            UrlChanged => self.url_changed(),
            FocusToken => native::focus(&self.ui.get("token")),
            Connect => self.connect(),
            Forget(visible) => self.confirm(visible),
            ConfirmForget => self.request(Request::Forget, Busy::Forgetting),
            TestNotification if !self.demo => {
                if Alerts::test(&self.app) {
                    self.ui.toast(
                        "Test sent. Check your desktop notification settings if it doesn’t appear.",
                    );
                } else {
                    self.ui.toast("Notifications need a desktop session bus.");
                }
            }
            Simulate if self.demo => {
                let mut problems = self.feed.problems.clone();
                let id = problems.iter().map(|p| p.event).max().unwrap_or_default() + 1;
                problems.push(demo::next(id));
                self.snapshot(Ok(problems));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
