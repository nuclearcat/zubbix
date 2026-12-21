// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

//! Export a StatusNotifierItem and a small DBusMenu on the application's existing
//! session bus connection. This works with GTK 4 without loading a GTK 3 indicator.
use crate::model::{Feed, Preferences, Severity};
use async_channel::Sender;
use cairo::{Context, Format, ImageSurface, LineCap, LineJoin};
use gio::{DBusCallFlags, DBusConnection, DBusNodeInfo};
use glib::ToVariant;
use glib::{Variant, variant::ObjectPath};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const ITEM: &str = "org.kde.StatusNotifierItem";
const ITEM_PATH: &str = "/StatusNotifierItem";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const MENU: &str = "com.canonical.dbusmenu";
const MENU_PATH: &str = "/MenuBar";
const XML: &str = include_str!("../data/tray.xml");

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum Event {
    Show(Option<String>),
    Refresh,
    Open,
    Problem(u64),
    ToggleSnooze,
    Preferences(Option<String>),
    Quit,
    Available(bool),
}

#[derive(Debug, PartialEq, Eq, Default, Clone)]
pub struct Summary {
    demo: bool,
    pub connected: bool,
    pub offline: bool,
    pub count: usize,
    pub highest: Option<Severity>,
    pub paused: bool,
    pub notifications: bool,
    label_count: usize,
    previews: Vec<(u64, String)>,
}

const MAX_PREVIEWS: usize = 3;
const PREVIEW_START: i32 = 100;

impl Summary {
    pub fn new(
        feed: &Feed,
        prefs: &Preferences,
        connected: bool,
        paused: bool,
        demo: bool,
    ) -> Self {
        let offline = feed.error.is_some();
        let mut previews = Vec::new();
        if prefs.show_details && !offline {
            for p in feed.problems.iter().take(MAX_PREVIEWS) {
                let mut label = format!("{} · ", p.severity.label());
                if !p.hosts.is_empty() {
                    label.push_str(&p.hosts);
                    label.push_str(" — ");
                }
                label.push_str(&p.name);
                if label.chars().count() > 55 {
                    label = label.chars().take(54).collect();
                    label.push('…');
                }
                // DBusMenu treats a single underscore as a keyboard mnemonic.
                previews.push((p.event, format!("{} ↗", label.replace('_', "__"))));
            }
        }
        Self {
            demo,
            connected,
            offline,
            count: feed.problems.len(),
            highest: feed.problems.first().map(|p| p.severity),
            paused,
            notifications: prefs.notify,
            label_count: if prefs.show_count && !offline {
                feed.tray_count(prefs)
            } else {
                0
            },
            previews,
        }
    }

    fn label(&self) -> String {
        match self.label_count {
            0 => String::new(),
            1..=99 => self.label_count.to_string(),
            _ => "99+".into(),
        }
    }

    fn caption(&self) -> String {
        let mut text = if !self.connected {
            return "Connect to Zabbix".into();
        } else if self.offline {
            "Offline · Retrying automatically".into()
        } else if self.count == 0 {
            "No active problems".into()
        } else {
            let unit = if self.count == 1 {
                "problem"
            } else {
                "problems"
            };
            format!(
                "{} {} · Highest severity {}",
                self.count,
                unit,
                self.highest.unwrap_or(Severity::Unclassified).label()
            )
        };
        if self.demo {
            text = format!("Demo · {text}");
        }
        if !self.notifications {
            text.push_str(" · Alerts off");
        } else if self.paused {
            text.push_str(" · Alerts paused");
        }
        text
    }

    fn icon(&self) -> Variant {
        [22, 32, 48]
            .into_iter()
            .map(|size| self.pixmap(size))
            .collect::<Vec<_>>()
            .to_variant()
    }

    fn pixmap(&self, size: i32) -> (i32, i32, Vec<u8>) {
        let (r, g, b) = match (self.connected, self.offline, self.highest) {
            (false, _, _) | (_, true, _) => (101, 113, 129),
            (_, _, Some(Severity::High | Severity::Disaster)) => (217, 45, 69),
            (_, _, Some(Severity::Warning | Severity::Average)) => (211, 111, 6),
            (_, _, Some(_)) => (41, 113, 207),
            _ => (22, 136, 92),
        };
        let mut surface = ImageSurface::create(Format::ARgb32, size, size).unwrap();
        let c = Context::new(&surface).unwrap();
        let scale = f64::from(size) / 24.0;
        c.scale(scale, scale);
        c.set_source_rgb(
            f64::from(r) / 255.,
            f64::from(g) / 255.,
            f64::from(b) / 255.,
        );
        c.set_line_join(LineJoin::Round);
        c.rectangle(6., 6., 12., 12.);
        c.set_line_width(10.);
        c.stroke_preserve().unwrap();
        c.fill().unwrap();
        c.set_line_cap(LineCap::Round);
        c.set_line_width(2.6);
        c.set_source_rgb(1., 1., 1.);
        if self.offline {
            c.move_to(12., 5.);
            c.line_to(12., 13.);
            c.move_to(12., 18.);
            c.line_to(12., 18.2);
        } else if self.connected && (!self.notifications || self.paused) {
            for x in [9., 15.] {
                c.move_to(x, 7.);
                c.line_to(x, 17.);
            }
        } else {
            c.move_to(3.5, 13.);
            for (x, y) in [(8., 13.), (11., 6.), (14., 18.), (17., 11.), (20.5, 11.)] {
                c.line_to(x, y);
            }
        }
        c.stroke().unwrap();
        drop(c);
        // Cairo uses native-endian ARGB. StatusNotifierItem requires big endian.
        let pixels = surface
            .data()
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| u32::from_ne_bytes(*p).to_be_bytes())
            .collect();
        (size, size, pixels)
    }
}

type Props = BTreeMap<String, Variant>;

// The Wayland compositor grants a short-lived focus transfer to a single
// panel action. Only the panel that supplied it can consume it.
struct Activation {
    sender: String,
    token: String,
    received: Instant,
}

struct State {
    activation: Option<Activation>,
    summary: Summary,
    pixmaps: Variant,
    revision: u32,
}

impl State {
    fn new(summary: Summary, revision: u32) -> Self {
        Self {
            activation: None,
            pixmaps: summary.icon(),
            summary,
            revision,
        }
    }

    fn provide_activation(&mut self, sender: &str, token: &str) {
        if !token.is_empty() && token.len() <= 4096 {
            self.activation = Some(Activation {
                sender: sender.to_owned(),
                token: token.to_owned(),
                received: Instant::now(),
            });
        }
    }

    fn take_activation(&mut self, sender: &str) -> Option<String> {
        self.activation
            .take_if(|a| a.sender == sender)
            .filter(|a| a.received.elapsed() < Duration::from_secs(5))
            .map(|a| a.token)
    }

    fn item_property(&self, name: &str) -> Variant {
        let empty = Vec::<(i32, i32, Vec<u8>)>::new();
        match name {
            "Category" => "SystemServices".to_variant(),
            "Id" if self.summary.demo => "zubbix-demo".to_variant(),
            "Id" => "zubbix".to_variant(),
            "Title" => format!("Zubbix · {}", self.summary.caption()).to_variant(),
            "Status" => "Active".to_variant(),
            "WindowId" => 0_i32.to_variant(),
            "Menu" => ObjectPath::try_from(MENU_PATH).unwrap().to_variant(),
            "ItemIsMenu" => false.to_variant(),
            "IconName" if self.pixmaps.n_children() == 0 => crate::APP_ID.to_variant(),
            "IconPixmap" => self.pixmaps.clone(),
            "XAyatanaLabel" => self.summary.label().to_variant(),
            "OverlayIconPixmap" | "AttentionIconPixmap" => empty.to_variant(),
            "ToolTip" => ("", empty, "Zubbix", self.summary.caption()).to_variant(),
            _ => "".to_variant(),
        }
    }

    // A click from a panel still displaying an old revision must never open a
    // different problem that has since moved into the same menu position.
    fn preview_id(&self, index: usize) -> i32 {
        PREVIEW_START + (self.revision % 100_000_000) as i32 * MAX_PREVIEWS as i32 + index as i32
    }

    fn menu(&self) -> BTreeMap<i32, Props> {
        let s = &self.summary;
        let mut items = BTreeMap::new();
        items.insert(
            0,
            Props::from([("children-display".into(), "submenu".to_variant())]),
        );
        let mut add = |id, label: &str, enabled: bool| {
            items.insert(
                id,
                Props::from([
                    ("label".into(), label.to_variant()),
                    ("enabled".into(), enabled.to_variant()),
                    ("visible".into(), true.to_variant()),
                ]),
            );
        };
        add(
            1,
            if s.connected {
                "Show Problems"
            } else {
                "Open Zubbix"
            },
            true,
        );
        add(2, &s.caption(), false);
        for (index, (_, label)) in s.previews.iter().enumerate() {
            add(self.preview_id(index), label, true);
        }
        add(3, "Refresh", s.connected);
        add(4, "Open in Zabbix", s.connected && !s.demo);
        add(
            6,
            if s.paused {
                "Resume Alerts"
            } else {
                "Pause Alerts for 1 Hour"
            },
            s.connected && s.notifications,
        );
        add(7, "Preferences", s.connected);
        add(9, "Quit", true);
        if !s.previews.is_empty() {
            items.insert(10, Props::from([("type".into(), "separator".to_variant())]));
        }
        for id in [5, 8] {
            items.insert(id, Props::from([("type".into(), "separator".to_variant())]));
        }
        items
    }

    fn handle_menu(
        &mut self,
        sender: &str,
        method: &str,
        args: &Variant,
        tx: &Sender<Event>,
    ) -> Option<Variant> {
        let items = self.menu();
        let mut action = |id: i32, event: &str| {
            if event != "clicked"
                || items.get(&id).and_then(|p| p.get("enabled")) != Some(&true.to_variant())
            {
                return;
            }
            let activation = self.take_activation(sender);
            let event = match id {
                1 => Event::Show(activation),
                3 => Event::Refresh,
                4 => Event::Open,
                6 => Event::ToggleSnooze,
                7 => Event::Preferences(activation),
                9 => Event::Quit,
                n if n >= PREVIEW_START => {
                    let Some((event, _)) =
                        self.summary.previews.get((n - self.preview_id(0)) as usize)
                    else {
                        return;
                    };
                    Event::Problem(*event)
                }
                _ => return,
            };
            let _ = tx.try_send(event);
        };
        Some(match method {
            "GetLayout" => {
                let (parent, depth, _) = args.get::<(i32, i32, Vec<String>)>()?;
                let props = items.get(&parent)?;
                let mut children = Vec::new();
                if parent == 0 && depth != 0 {
                    for (id, p) in items
                        .range(1..=2)
                        .chain(items.range(PREVIEW_START..))
                        .chain(items.range(10..=10))
                        .chain(items.range(3..=9))
                    {
                        children.push((id, p, Vec::<Variant>::new()).to_variant());
                    }
                }
                (self.revision, (parent, props, children)).to_variant()
            }
            "GetGroupProperties" => {
                let ids = args.child_get::<Vec<i32>>(0);
                let props: Vec<_> = items
                    .iter()
                    .filter(|(id, _)| ids.is_empty() || ids.contains(id))
                    .collect();
                (props,).to_variant()
            }
            "GetProperty" => {
                let (id, name) = args.get::<(i32, String)>()?;
                (items.get(&id)?.get(&name)?,).to_variant()
            }
            "Event" => {
                action(args.child_get(0), &args.child_get::<String>(1));
                ().to_variant()
            }
            "EventGroup" => {
                for e in args.child_value(0).iter() {
                    action(e.child_get(0), &e.child_get::<String>(1));
                }
                (Vec::<i32>::new(),).to_variant()
            }
            "AboutToShow" => (false,).to_variant(),
            "AboutToShowGroup" => (Vec::<i32>::new(), Vec::<i32>::new()).to_variant(),
            _ => return None,
        })
    }
}

pub struct Tray {
    bus: DBusConnection,
    state: Arc<Mutex<State>>,
}

impl Tray {
    pub fn register(bus: DBusConnection, events: Sender<Event>) -> Result<Self, glib::Error> {
        let tray = Self::export(bus, events.clone())?;
        tray.watch(events);
        Ok(tray)
    }

    fn export(bus: DBusConnection, events: Sender<Event>) -> Result<Self, glib::Error> {
        let node = DBusNodeInfo::for_xml(XML)?;
        let state = Arc::new(Mutex::new(State::new(Summary::default(), 1)));
        let item_state = state.clone();
        let item_events = events.clone();
        let activation_state = state.clone();
        bus.register_object(
            ITEM_PATH,
            &node.lookup_interface(ITEM).unwrap(),
            move |_, sender, _, _, method, args, reply| {
                let mut state = activation_state.lock().unwrap();
                match method {
                    "ProvideXdgActivationToken" => {
                        state.provide_activation(sender, &args.child_get::<String>(0));
                    }
                    "Activate" | "SecondaryActivate" | "ContextMenu" => {
                        let _ = item_events.try_send(Event::Show(state.take_activation(sender)));
                    }
                    _ => {}
                }
                drop(state);
                reply.return_value(None);
            },
            move |_, _, _, _, property| item_state.lock().unwrap().item_property(property),
            |_, _, _, _, _, _| false,
        )?;
        let menu_state = state.clone();
        let menu_events = events.clone();
        bus.register_object(
            MENU_PATH,
            &node.lookup_interface(MENU).unwrap(),
            move |_, sender, _, _, method, args, reply| match menu_state
                .lock()
                .unwrap()
                .handle_menu(sender, method, &args, &menu_events)
            {
                Some(value) => reply.return_value(Some(&value)),
                None => reply.return_dbus_error(
                    "org.freedesktop.DBus.Error.InvalidArgs",
                    "Unknown menu property or item",
                ),
            },
            |_, _, _, _, property| match property {
                "Version" => 3_u32.to_variant(),
                "TextDirection" => "ltr".to_variant(),
                "IconThemePath" => Vec::<String>::new().to_variant(),
                _ => "normal".to_variant(),
            },
            |_, _, _, _, _, _| false,
        )?;
        Ok(Self { bus, state })
    }

    fn watch(&self, events: Sender<Event>) {
        // Re-register after a panel restart, including when it starts after us at login.
        let vanished = events.clone();
        gio::bus_watch_name_on_connection(
            &self.bus,
            WATCHER,
            gio::BusNameWatcherFlags::NONE,
            move |connection, _, _| {
                let ready = events.clone();
                connection.call(
                    Some(WATCHER),
                    "/StatusNotifierWatcher",
                    WATCHER,
                    "RegisterStatusNotifierItem",
                    Some(&(ITEM_PATH,).to_variant()),
                    None,
                    DBusCallFlags::NONE,
                    5000,
                    gio::Cancellable::NONE,
                    move |reply| {
                        let _ = ready.try_send(Event::Available(reply.is_ok()));
                    },
                );
            },
            move |_, _| {
                let _ = vanished.try_send(Event::Available(false));
            },
        );
    }

    pub fn update(&self, summary: Summary) {
        let mut state = self.state.lock().unwrap();
        if summary == state.summary {
            return;
        }
        let revision = state.revision.wrapping_add(1);
        *state = State {
            activation: state.activation.take(),
            ..State::new(summary, revision)
        };
        let props = state.menu().into_iter().collect::<Vec<_>>();
        let label = state.summary.label();
        drop(state);
        let _ = self.bus.emit_signal(
            None,
            ITEM_PATH,
            ITEM,
            "XAyatanaNewLabel",
            Some(&(label, "").to_variant()),
        );
        for signal in ["NewTitle", "NewToolTip", "NewIcon"] {
            let _ = self.bus.emit_signal(None, ITEM_PATH, ITEM, signal, None);
        }
        // Explicit updates refresh labels even in panels that cache known item IDs.
        let removed = Vec::<(i32, Vec<String>)>::new();
        let _ = self.bus.emit_signal(
            None,
            MENU_PATH,
            MENU,
            "ItemsPropertiesUpdated",
            Some(&(props, removed).to_variant()),
        );
        let _ = self.bus.emit_signal(
            None,
            MENU_PATH,
            MENU,
            "LayoutUpdated",
            Some(&(revision, 0_i32).to_variant()),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_properties_and_menu_use_the_declared_wire_types() {
        let xml = DBusNodeInfo::for_xml(XML).unwrap();
        assert!(xml.lookup_interface(ITEM).is_some() && xml.lookup_interface(MENU).is_some());
        let mut state = State::new(Summary::default(), 42);
        for (prop, ty) in [
            ("IconPixmap", "a(iiay)"),
            ("ToolTip", "(sa(iiay)ss)"),
            ("Menu", "o"),
            ("ItemIsMenu", "b"),
        ] {
            assert_eq!(state.item_property(prop).type_().as_str(), ty);
        }
        assert_eq!(state.pixmaps.n_children(), 3);
        for (width, height, pixels) in state.pixmaps.get::<Vec<(i32, i32, Vec<u8>)>>().unwrap() {
            assert_eq!(pixels.len(), (width * height * 4) as usize);
        }
        let (tx, rx) = async_channel::bounded(3);
        let layout = state
            .handle_menu(
                ":1.55",
                "GetLayout",
                &(0, -1, Vec::<String>::new()).to_variant(),
                &tx,
            )
            .unwrap();
        assert_eq!(layout.type_().as_str(), "(u(ia{sv}av))");
        assert_eq!(layout.child_value(1).child_value(2).n_children(), 9);
        let props = state
            .handle_menu(
                ":1.55",
                "GetGroupProperties",
                &(vec![1, 6], Vec::<String>::new()).to_variant(),
                &tx,
            )
            .unwrap();
        assert_eq!(props.type_().as_str(), "(a(ia{sv}))");
        for id in [3, 1] {
            state.handle_menu(
                ":1.55",
                "Event",
                &(id, "clicked", 0.to_variant(), 1_u32).to_variant(),
                &tx,
            );
        }
        assert_eq!(rx.try_recv(), Ok(Event::Show(None)));
        assert!(rx.is_empty());
    }

    /// Exercise real GLib D-Bus serialization without a running desktop. Each
    /// end owns a reader and writer of two crossed, process-local pipes.
    fn peer(input: std::io::PipeReader, output: std::io::PipeWriter) -> DBusConnection {
        // SAFETY: both descriptors are moved into the GIO streams, which close
        // them when the streams are dropped. We retain no aliases.
        let stream = unsafe {
            gio::SimpleIOStream::new(
                &gio::UnixInputStream::take_fd(input),
                &gio::UnixOutputStream::take_fd(output),
            )
        };
        DBusConnection::new_sync(
            &stream,
            None,
            gio::DBusConnectionFlags::NONE,
            None,
            gio::Cancellable::NONE,
        )
        .unwrap()
    }

    #[test]
    fn panel_can_query_and_activate_the_exported_item_over_dbus() {
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                context.block_on(async {
                    let (read_a, write_a) = std::io::pipe().unwrap();
                    let (read_b, write_b) = std::io::pipe().unwrap();
                    let bus = peer(read_a, write_b);
                    let panel = peer(read_b, write_a);
                    // Emulate the message bus attaching a unique sender to calls.
                    panel.add_filter(|_, message, incoming| {
                        if incoming {
                            return Some(message.clone());
                        }
                        let outgoing = message.copy().unwrap();
                        outgoing.set_sender(Some(":1.55"));
                        Some(outgoing)
                    });
                    let (tx, rx) = async_channel::bounded(8);
                    let tray = Tray::export(bus.clone(), tx).unwrap();
                    let prefs = Preferences {
                        count_minimum: Severity::Warning,
                        ..Default::default()
                    };
                    let mut feed = Feed::default();
                    feed.accept(crate::demo::snapshot(), &prefs, 123);
                    tray.update(Summary::new(&feed, &prefs, true, false, false));
                    let call = |path: &str, interface: &str, method: &str, params: Variant| {
                        panel.call_future(
                            None,
                            path,
                            interface,
                            method,
                            Some(&params),
                            None,
                            DBusCallFlags::NONE,
                            2000,
                        )
                    };
                    let values = call(
                        ITEM_PATH,
                        "org.freedesktop.DBus.Properties",
                        "GetAll",
                        (ITEM,).to_variant(),
                    )
                    .await
                    .unwrap();
                    let props = values.child_get::<Props>(0);
                    assert_eq!(props["Menu"].str(), Some(MENU_PATH));
                    assert_eq!(props["XAyatanaLabel"].str(), Some("4"));
                    assert!(props["Title"].str().unwrap().contains("6 problems"));
                    assert_eq!(props["IconPixmap"].n_children(), 3);
                    call(
                        ITEM_PATH,
                        ITEM,
                        "ProvideXdgActivationToken",
                        ("test-activation",).to_variant(),
                    )
                    .await
                    .unwrap();
                    call(ITEM_PATH, ITEM, "Activate", (20, 40).to_variant())
                        .await
                        .unwrap();
                    assert_eq!(
                        rx.try_recv(),
                        Ok(Event::Show(Some("test-activation".into())))
                    );
                    call(ITEM_PATH, ITEM, "Activate", (20, 40).to_variant())
                        .await
                        .unwrap();
                    assert_eq!(rx.try_recv(), Ok(Event::Show(None)));
                    let menu = call(
                        MENU_PATH,
                        MENU,
                        "GetLayout",
                        (0, -1, Vec::<String>::new()).to_variant(),
                    )
                    .await
                    .unwrap();
                    assert_eq!(menu.type_().as_str(), "(u(ia{sv}av))");
                    call(
                        MENU_PATH,
                        MENU,
                        "Event",
                        (6, "clicked", 0.to_variant(), 1u32).to_variant(),
                    )
                    .await
                    .unwrap();
                    assert_eq!(rx.try_recv(), Ok(Event::ToggleSnooze));
                    let _ = panel.close_sync(gio::Cancellable::NONE);
                    let _ = bus.close_sync(gio::Cancellable::NONE);
                })
            })
            .unwrap();
    }

    #[test]
    fn focus_handoff_only_applies_to_the_next_click_from_the_same_panel() {
        let mut state = State::new(
            Summary {
                connected: true,
                ..Default::default()
            },
            1,
        );
        let (tx, rx) = async_channel::bounded(4);
        state.provide_activation(":1.55", "one-use");
        for sender in [":1.56", ":1.55", ":1.55"] {
            state.handle_menu(
                sender,
                "Event",
                &(7, "clicked", 0.to_variant(), 0u32).to_variant(),
                &tx,
            );
        }
        assert_eq!(rx.try_recv(), Ok(Event::Preferences(None)));
        assert_eq!(
            rx.try_recv(),
            Ok(Event::Preferences(Some("one-use".into())))
        );
        assert_eq!(rx.try_recv(), Ok(Event::Preferences(None)));
        state.provide_activation(":1.55", "expired");
        state.activation.as_mut().unwrap().received -= Duration::from_secs(10);
        assert!(state.take_activation(":1.55").is_none());
    }

    #[test]
    fn tray_count_includes_the_selected_severity_and_higher() {
        let mut feed = Feed::default();
        let mut prefs = Preferences {
            notify: false,
            count_acknowledged: true,
            ..Default::default()
        };
        let mut problems = crate::demo::snapshot();
        let mut unclassified = crate::demo::next(4610);
        unclassified.severity = Severity::Unclassified;
        problems.push(unclassified);
        feed.accept(problems, &prefs, 123);

        let all = Summary::new(&feed, &prefs, true, false, false);
        for (severity, expected) in Severity::ALL
            .into_iter()
            .zip(["7", "6", "5", "4", "3", "1"])
        {
            prefs.count_minimum = severity;
            let summary = Summary::new(&feed, &prefs, true, false, false);
            assert_eq!(summary.label(), expected, "{severity:?}");
            assert_eq!(summary.caption(), all.caption());
            assert_eq!(summary.previews, all.previews);
        }
    }

    #[test]
    fn count_combines_host_groups_acknowledgment_and_threshold_independently() {
        let mut feed = Feed::default();
        let mut prefs = Preferences {
            problem_filter: "[!][Web servers] AND ([Production] OR [Lab])"
                .to_string()
                .into(),
            ..Default::default()
        };
        feed.accept(crate::demo::snapshot(), &prefs, 123);
        let summary = |prefs: &Preferences| Summary::new(&feed, prefs, true, false, false);
        let filtered = summary(&prefs);
        assert_eq!(filtered.label(), "3");
        assert_eq!(filtered.count, 6);
        prefs.count_minimum = Severity::High;
        assert_eq!(summary(&prefs).label(), "1");
        prefs.count_acknowledged = true;
        assert_eq!(summary(&prefs).label(), "2");
        prefs.filter_count = false;
        assert_eq!(summary(&prefs).label(), "3");
        prefs.show_count = false;
        assert!(summary(&prefs).label().is_empty());
        assert_eq!(summary(&prefs).previews, filtered.previews);
    }

    #[test]
    fn below_threshold_problems_still_affect_the_icon_list_and_alerts() {
        let mut feed = Feed::default();
        let prefs = Preferences {
            minimum: Severity::Information,
            count_minimum: Severity::Warning,
            ..Default::default()
        };
        feed.accept(vec![], &prefs, 123);
        let mut info = crate::demo::next(4610);
        info.severity = Severity::Information;
        assert_eq!(feed.accept(vec![info], &prefs, 124), [4610]);
        let summary = Summary::new(&feed, &prefs, true, false, false);
        assert!(summary.label().is_empty());
        assert_eq!(summary.highest, Some(Severity::Information));
        assert_eq!(
            summary.caption(),
            "1 problem · Highest severity Information"
        );
        assert_eq!(summary.previews[0].0, 4610);
        assert!(feed.find(4610).is_some());
    }

    #[test]
    fn tray_label_caps_the_filtered_count_and_hides_it_when_offline() {
        let mut feed = Feed::default();
        let mut prefs = Preferences::default();
        let mut problems: Vec<_> = (1..=100).map(crate::demo::next).collect();
        problems[0].severity = Severity::Information;
        feed.accept(problems, &prefs, 123);
        assert_eq!(
            Summary::new(&feed, &prefs, true, false, false).label(),
            "99+"
        );
        prefs.count_minimum = Severity::Warning;
        assert_eq!(
            Summary::new(&feed, &prefs, true, false, false).label(),
            "99"
        );
        feed.failed("Offline".into());
        assert!(
            Summary::new(&feed, &prefs, true, false, false)
                .label()
                .is_empty()
        );
    }

    #[test]
    fn previews_respect_privacy_and_expired_item_ids_are_harmless() {
        let mut feed = Feed::default();
        let mut preferences = Preferences::default();
        feed.accept(crate::demo::snapshot(), &preferences, 123);
        let public = Summary::new(&feed, &preferences, true, false, false);
        assert_eq!(public.label(), "5");
        assert_eq!(public.previews.len(), 3);
        assert!(public.previews[0].1.contains("db-primary-01"));
        let mut before = State::new(public.clone(), 1);
        let first_id = before.preview_id(0);
        let mut after = State::new(public, 2);
        let (tx, rx) = async_channel::bounded(2);
        for state in [&mut before, &mut after] {
            state.handle_menu(
                ":1.55",
                "Event",
                &(first_id, "clicked", 0.to_variant(), 0u32).to_variant(),
                &tx,
            );
        }
        assert_eq!(rx.try_recv(), Ok(Event::Problem(feed.problems[0].event)));
        assert!(rx.is_empty());
        preferences.show_details = false;
        preferences.show_count = false;
        let private = Summary::new(&feed, &preferences, true, false, false);
        assert!(private.label().is_empty() && private.previews.is_empty());
    }
}
