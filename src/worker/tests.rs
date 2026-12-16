// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

use super::*;
use std::{collections::HashMap, fs};

const FIRST: &str = "https://one.example.org/zabbix/";
const SECOND: &str = "https://two.example.org/";

#[derive(Default)]
struct TestVault {
    values: HashMap<String, String>,
    locked: bool,
}

impl Vault for TestVault {
    fn get(&self, url: &str) -> keyring::Result<Secret> {
        self.values
            .get(url)
            .filter(|_| !self.locked)
            .cloned()
            .map(Secret::new)
            .ok_or(keyring::Error::NoEntry)
    }
    fn put(&mut self, url: &str, token: &str) -> keyring::Result<()> {
        if self.locked {
            return Err(keyring::Error::NoEntry);
        }
        self.values.insert(url.to_owned(), token.to_owned());
        Ok(())
    }
    fn remove(&mut self, url: &str) -> keyring::Result<()> {
        if self.locked {
            return Err(keyring::Error::NoEntry);
        }
        self.values.remove(url);
        Ok(())
    }
}

fn worker(dir: &tempfile::TempDir) -> Worker<TestVault> {
    Worker {
        store: Store::in_dir(dir.path()),
        session: None,
        saved: None,
        vault: TestVault::default(),
    }
}

#[test]
fn switching_servers_and_disabling_storage_remove_obsolete_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let mut worker = worker(&dir);
    for (url, token) in [(FIRST, "old"), (FIRST, "rotated"), (SECOND, "new")] {
        let (profile, warning) = worker.save_connection(url, token, true);
        assert!(warning.is_none() && profile.remembered);
        assert_eq!(worker.store.profile().unwrap(), Some(profile));
        assert_eq!(worker.vault.values.len(), 1);
        assert_eq!(worker.vault.values[url], token);
    }
    let (profile, warning) = worker.save_connection(SECOND, "private", false);
    assert!(warning.is_none() && !profile.remembered);
    assert!(worker.vault.values.is_empty());
    assert!(matches!(worker.restore(), Reply::Setup(Some(_), None)));
    assert!(matches!(worker.forget(), Reply::Setup(None, None)));
    assert!(worker.store.profile().unwrap().is_none());
}

#[test]
fn locked_keyring_falls_back_to_session_and_forget_can_be_retried() {
    let dir = tempfile::tempdir().unwrap();
    let mut worker = worker(&dir);
    worker.vault.locked = true;
    let (profile, warning) = worker.save_connection(FIRST, "unsaved", true);
    assert!(warning.is_some() && !profile.remembered);
    assert_eq!(worker.store.profile().unwrap(), Some(profile));
    assert!(worker.vault.values.is_empty());
    worker.vault.locked = false;
    let (saved, _) = worker.save_connection(FIRST, "saved", true);
    worker.vault.locked = true;
    assert!(matches!(worker.restore(), Reply::Setup(Some(_), Some(_))));
    assert!(matches!(worker.forget(), Reply::ForgetFailed(_)));
    assert_eq!(worker.store.profile().unwrap(), Some(saved));
    worker.vault.locked = false;
    assert!(matches!(worker.forget(), Reply::Setup(None, None)));
    assert!(worker.vault.values.is_empty());
}

#[test]
fn unusable_config_directory_never_creates_or_overwrites_a_secret() {
    let dir = tempfile::tempdir().unwrap();
    let mut worker = worker(&dir);
    let (saved, _) = worker.save_connection(FIRST, "original", true);
    let location = dir.path().join("zubbix");
    let backup = dir.path().join("backup");
    fs::rename(&location, &backup).unwrap();
    fs::write(&location, b"file blocking directory creation").unwrap();
    for url in [FIRST, SECOND] {
        let (profile, warning) = worker.save_connection(url, "unsaved", true);
        assert!(warning.is_some() && !profile.remembered);
        assert_eq!(worker.saved.as_ref(), Some(&saved));
        assert_eq!(worker.vault.values.len(), 1);
        assert_eq!(worker.vault.values[FIRST], "original");
    }
}
