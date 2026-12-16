// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

//! XDG files contain preferences and the normalized frontend URL only. Tokens
//! belong to the Secret Service and are keyed by the exact server URL.
use crate::{
    api::Server,
    model::{INTERVALS, Preferences},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs::{self, DirBuilder},
    io::{self, Write},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Profile {
    pub url: String,
    pub remembered: bool,
}

impl Profile {
    pub fn server(&self) -> Result<Server, crate::api::Error> {
        let server = Server::parse(&self.url)?;
        // A different, hand-edited destination must never share a stored key.
        if server.url() != self.url {
            return Err(crate::api::Error::Url);
        }
        Ok(server)
    }
}

#[derive(Clone)]
pub struct Store {
    directory: PathBuf,
    autostart: PathBuf,
}

impl Store {
    pub fn new() -> Self {
        Self::in_dir(&glib::user_config_dir())
    }

    pub fn in_dir(root: &Path) -> Self {
        Self {
            directory: root.join("zubbix"),
            autostart: root.join("autostart/org.zubbix.Zubbix.desktop"),
        }
    }

    pub fn preferences(&self) -> io::Result<Preferences> {
        let mut p: Preferences =
            read_json(&self.directory.join("preferences.json"))?.unwrap_or_default();
        if !INTERVALS.contains(&p.interval) {
            p.interval = Preferences::default().interval;
        }
        Ok(p)
    }

    pub fn save_preferences(&self, prefs: &Preferences) -> io::Result<()> {
        write_private(
            &self.directory.join("preferences.json"),
            &serde_json::to_vec_pretty(prefs)?,
        )
    }

    pub fn profile(&self) -> io::Result<Option<Profile>> {
        let profile: Option<Profile> = read_json(&self.directory.join("server.json"))?;
        if let Some(p) = &profile {
            p.server().map_err(io::Error::other)?;
        }
        Ok(profile)
    }

    pub fn save_profile(&self, profile: &Profile) -> io::Result<()> {
        write_private(
            &self.directory.join("server.json"),
            &serde_json::to_vec_pretty(profile)?,
        )
    }

    pub fn forget(&self) -> io::Result<()> {
        remove_if_present(&self.directory.join("server.json"))
    }

    pub fn autostart(&self) -> bool {
        self.autostart.is_file()
    }

    pub fn set_autostart(&self, enable: bool) -> io::Result<()> {
        if enable {
            let command = desktop_exec(&std::env::current_exe()?)?;
            let contents = format!(
                "[Desktop Entry]\nType=Application\nName=Zubbix\nIcon=org.zubbix.Zubbix\nExec={command} --background\nTerminal=false\n"
            );
            write_private(&self.autostart, contents.as_bytes())
        } else {
            remove_if_present(&self.autostart)
        }
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    let dir = path.parent().expect("configuration path has a parent");
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let mut temp = NamedTempFile::new_in(dir)?;
    temp.write_all(contents)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

/// Escape both the desktop file string and the Exec field quoting layer.
fn desktop_exec(path: &Path) -> io::Result<String> {
    let path = path
        .to_str()
        .filter(|s| !s.contains(char::is_control))
        .ok_or_else(|| io::Error::other("Invalid executable path"))?;
    let mut out = String::from("\"");
    for c in path.chars() {
        match c {
            '%' => out.push_str("%%"),
            '\\' => out.push_str(r"\\\\"),
            '"' | '`' | '$' => {
                out.push_str(r"\\");
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out.push('"');
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn profile_contains_no_secret_and_writes_are_private() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store {
            directory: dir.path().join("app"),
            autostart: dir.path().join("autostart/test.desktop"),
        };
        assert!(store.profile().unwrap().is_none());
        assert_eq!(store.preferences().unwrap(), Preferences::default());
        let profile = Profile {
            url: "https://example.test/zabbix/".into(),
            remembered: true,
        };
        store.save_profile(&profile).unwrap();
        assert_eq!(store.profile().unwrap(), Some(profile));
        let path = store.directory.join("server.json");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let value: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"url":"https://example.test/zabbix/","remembered":true})
        );
        store.forget().unwrap();
        assert!(store.profile().unwrap().is_none());
        store.set_autostart(true).unwrap();
        assert!(
            fs::read_to_string(&store.autostart)
                .unwrap()
                .contains(" --background")
        );
        store.set_autostart(false).unwrap();
        assert!(!store.autostart());
    }

    #[test]
    fn interval_is_clamped_to_a_preset() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store {
            directory: dir.path().into(),
            autostart: dir.path().join("test.desktop"),
        };
        store
            .save_preferences(&Preferences {
                interval: 0,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(store.preferences().unwrap().interval, 60);
    }

    #[test]
    fn desktop_command_escapes_paths_and_rejects_line_breaks() {
        assert_eq!(
            desktop_exec(Path::new("/tmp/50% $bin/app")).unwrap(),
            r#""/tmp/50%% \\$bin/app""#
        );
        assert!(desktop_exec(Path::new("/tmp/app\nExec=other")).is_err());
    }
}
