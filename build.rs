// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

fn main() {
    println!("cargo:rerun-if-changed=data/resources.xml");
    println!("cargo:rerun-if-changed=data/org.zubbix.Zubbix.svg");
    let target =
        std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("app.gresource");
    assert!(
        std::process::Command::new("glib-compile-resources")
            .args(["--sourcedir=data", "data/resources.xml", "--target"])
            .arg(target)
            .status()
            .expect("install libglib2.0-dev-bin")
            .success()
    );
    for (name, version) in [("gtk4", "4.8"), ("libadwaita-1", "1.2")] {
        pkg_config::Config::new()
            .atleast_version(version)
            .probe(name)
            .unwrap_or_else(|e| panic!("Install development files for {name} >= {version}: {e}"));
    }
}
