// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

mod actions;
mod api;
mod app;
mod demo;
mod model;
mod native;
mod notifications;
mod rule;
mod storage;
mod tray;
mod view;
mod worker;

use gio::prelude::*;
use std::{cell::Cell, process::ExitCode};

const APP_ID: &str = "org.zubbix.Zubbix";

fn main() -> ExitCode {
    let mut service = false;
    let mut demo = false;
    let mut background = false;
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--demo" => demo = true,
            "--gapplication-service" => service = true,
            "--background" => background = true,
            "-V" | "--version" => {
                println!("Zubbix {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "-h" | "--help" => {
                println!(
                    "Zubbix — desktop monitoring for Zabbix\n\n  zubbix               Show setup or current problems\n  zubbix --background  Start hidden with a saved connection\n  zubbix --demo        Preview with local sample data\n  zubbix --version     Print the application version"
                );
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("Unknown option. Run zubbix --help for usage.");
                return ExitCode::from(2);
            }
        }
    }

    glib::set_application_name("Zubbix");
    let id = if demo {
        "org.zubbix.Zubbix.Demo"
    } else {
        APP_ID
    };
    let app = native::application(id);
    app.set_resource_base_path(Some("/org/zubbix/Zubbix"));
    if service {
        app.set_flags(gio::ApplicationFlags::IS_SERVICE);
    }
    let (tx, rx) = async_channel::unbounded();
    let events = tx.clone();
    // Install actions during startup so D-Bus can activate a notification even
    // when there has been no ordinary launcher activation yet.
    app.connect_startup(move |app| {
        app::start(app, demo, events.clone(), rx.clone());
    });
    let hide_first = Cell::new(background && !demo);
    app.connect_activate(move |app| {
        if !hide_first.replace(false) || app.dbus_connection().is_none() {
            actions::send(&tx, actions::Action::Show);
        }
    });
    let _hold = app.hold();
    let status = app.run_with_args(&["zubbix"]);
    ExitCode::from(status.value() as u8)
}
