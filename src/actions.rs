// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

//! Convert GTK signals, keyboard shortcuts and notification actions to a single
//! stream. Signal handlers never borrow the controller or run blocking work.
use crate::{
    model::Sort,
    native::{self, Builder},
    tray, worker,
};
use async_channel::Sender;
use gio::{Application, SimpleAction, prelude::*};
use glib::VariantTy;

#[derive(Clone, Copy)]
pub enum Action {
    Show,
    Hide,
    Quit,
    Back,
    Preferences,
    Shortcuts,
    Search,
    SearchToggled,
    Resize,
    Filter,
    Sort(Sort),
    More,
    Reset,
    Open,
    Event(u64),
    Review(u64),
    LaunchError,
    Refresh,
    Tick,
    Snooze(u64),
    Save,
    EditRule,
    ApplyRule,
    PreviewRule,
    InsertGroup(bool),
    InsertToken(&'static str),
    ClearRule,
    Login,
    Edit,
    UrlChanged,
    FocusToken,
    Connect,
    Forget(bool),
    ConfirmForget,
    Simulate,
    TestNotification,
    DismissTrayTip,
}

pub enum Message {
    User(Action),
    Api(worker::Reply),
    Desktop(tray::Event),
}

pub fn send(tx: &Sender<Message>, action: Action) {
    let _ = tx.try_send(Message::User(action));
}

pub fn enable(app: &Application, name: &str, enabled: bool) {
    if let Some(action) = app
        .lookup_action(name)
        .and_then(|a| a.downcast::<SimpleAction>().ok())
    {
        action.set_enabled(enabled);
    }
}

/// Update the menu's selected item without emitting an action.
pub fn set_sort(app: &Application, sort: Sort) {
    let name = match sort {
        Sort::Severity => "severity",
        Sort::Newest => "newest",
        Sort::Oldest => "oldest",
    };
    if let Some(action) = app
        .lookup_action("sort")
        .and_then(|a| a.downcast::<SimpleAction>().ok())
    {
        action.set_state(&name.to_variant());
    }
}

pub fn bind(app: &Application, ui: &Builder, tx: &Sender<Message>) {
    use Action::*;
    for (name, action, keys) in [
        ("show", Show, &[][..]),
        ("hide", Hide, &["<Control>w"]),
        ("quit", Quit, &["<Control>q"]),
        ("back", Back, &["Escape", "<Alt>Left"]),
        ("preferences", Preferences, &["<Control>comma"]),
        ("shortcuts", Shortcuts, &["<Control>question"]),
        ("refresh", Refresh, &["<Control>r", "F5"]),
        ("search", Search, &["<Control>f"]),
        ("open", Open, &["<Control>o"]),
        ("resume", Snooze(0), &[]),
        ("simulate", Simulate, &[]),
    ] {
        let tx = tx.clone();
        let a = SimpleAction::new(name, None);
        a.connect_activate(move |_, _| send(&tx, action));
        app.add_action(&a);
        if !keys.is_empty() {
            native::accelerators(app, &format!("app.{name}"), keys);
        }
    }
    for (name, action) in [("event", Event as fn(u64) -> Action), ("review", Review)] {
        let tx = tx.clone();
        let a = SimpleAction::new(name, Some(VariantTy::UINT64));
        a.connect_activate(move |_, param| {
            if let Some(id) = param.and_then(|p| p.get()) {
                send(&tx, action(id));
            }
        });
        app.add_action(&a);
    }
    let snooze = SimpleAction::new("snooze", Some(VariantTy::INT32));
    let events = tx.clone();
    snooze.connect_activate(move |_, param| {
        if let Some(mins @ (15 | 60 | 240)) = param.and_then(|p| p.get::<i32>()) {
            send(&events, Snooze(mins as u64));
        }
    });
    app.add_action(&snooze);
    let sort =
        SimpleAction::new_stateful("sort", Some(VariantTy::STRING), &"severity".to_variant());
    let events = tx.clone();
    sort.connect_activate(move |a, param| {
        let Some(value) = param else {
            return;
        };
        let sort = match value.str() {
            Some("severity") => crate::model::Sort::Severity,
            Some("oldest") => crate::model::Sort::Oldest,
            Some("newest") => crate::model::Sort::Newest,
            _ => return,
        };
        a.set_state(value);
        send(&events, Sort(sort));
    });
    app.add_action(&sort);

    // Clear a stale validation error synchronously. Programmatic population of
    // the form can then supply its own, more recent keyring error.
    for (name, signal) in [
        ("url", "changed"),
        ("token", "changed"),
        ("http_consent", "toggled"),
    ] {
        let error = ui.get("setup_error");
        ui.get(name).connect_local(signal, false, move |_| {
            error.set_property("visible", false);
            None
        });
    }
    for (name, signal, action) in [
        ("window", "notify::default-width", Resize),
        ("connect", "clicked", Connect),
        ("test_notice", "activated", TestNotification),
        ("dismiss_tray_tip", "clicked", DismissTrayTip),
        ("token", "entry-activated", Connect),
        ("url", "entry-activated", FocusToken),
        ("url", "changed", UrlChanged),
        ("account", "activated", Edit),
        ("forget", "clicked", Forget(true)),
        ("cancel_forget", "clicked", Forget(false)),
        ("do_forget", "clicked", ConfirmForget),
        ("search_toggle", "notify::active", SearchToggled),
        ("search", "search-changed", Filter),
        ("search", "stop-search", Back),
        ("level_filter", "notify::selected", Filter),
        ("level_match", "notify::selected", Filter),
        ("state_filter", "notify::selected", Filter),
        ("use_rule", "toggled", Filter),
        ("rule_row", "activated", EditRule),
        ("edit_rule", "clicked", EditRule),
        ("apply_rule", "clicked", ApplyRule),
        ("rule_text", "changed", PreviewRule),
        ("filter_alerts", "notify::active", PreviewRule),
        ("filter_count", "notify::active", PreviewRule),
        ("include_group", "clicked", InsertGroup(true)),
        ("exclude_group", "clicked", InsertGroup(false)),
        ("insert_and", "clicked", InsertToken(" AND ")),
        ("insert_or", "clicked", InsertToken(" OR ")),
        ("insert_not", "clicked", InsertToken("NOT ")),
        ("insert_left", "clicked", InsertToken("(")),
        ("insert_right", "clicked", InsertToken(")")),
        ("clear_rule", "clicked", ClearRule),
        ("more", "clicked", More),
        ("reset_filters", "clicked", Reset),
        ("interval", "notify::selected", Save),
        ("minimum", "notify::selected", Save),
        ("notify", "notify::active", Save),
        ("ack", "notify::active", Save),
        ("suppressed", "notify::active", Save),
        ("details", "notify::active", Save),
        ("tray_count", "notify::active", Save),
        ("count_minimum", "notify::selected", Save),
        ("count_ack", "notify::active", Save),
        ("login", "notify::active", Login),
    ] {
        let tx = tx.clone();
        ui.get(name).connect_local(signal, false, move |_| {
            send(&tx, action);
            None
        });
    }
    let tx = tx.clone();
    ui.get("window")
        .connect_local("close-request", false, move |_| {
            send(&tx, Hide);
            Some(true.to_value())
        });
}
