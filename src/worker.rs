// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

//! Serialize all API and Secret Service access away from GTK's main context.
use crate::{
    APP_ID,
    api::{self, Secret, Server, Session},
    model::Problem,
    storage::{Profile, Store},
};
use std::sync::mpsc;

pub enum Request {
    Restore,
    Connect {
        server: Server,
        token: Secret,
        remember: bool,
    },
    Refresh,
    HostGroups,
    Forget,
}

pub type Snapshot = Result<Vec<Problem>, api::Error>;

pub enum Reply {
    Setup(Option<Profile>, Option<&'static str>),
    Connected(Profile, Snapshot, Option<&'static str>),
    Rejected(String),
    Updated(Snapshot),
    HostGroups(Result<Vec<String>, api::Error>),
    ForgetFailed(&'static str),
}

pub fn start(store: Store) -> (mpsc::Sender<Request>, async_channel::Receiver<Reply>) {
    let (tx, requests) = mpsc::channel();
    let (replies, rx) = async_channel::bounded(2);
    std::thread::spawn(move || {
        let mut worker = Worker {
            store,
            session: None,
            saved: None,
            vault: DesktopVault,
        };
        for request in requests {
            let reply = match request {
                Request::Restore => worker.restore(),
                Request::Connect {
                    server,
                    token,
                    remember,
                } => worker.connect(server, token, remember),
                Request::Refresh => match worker.session.as_mut() {
                    Some(s) => Reply::Updated(s.poll()),
                    None => continue,
                },
                Request::HostGroups => Reply::HostGroups(
                    worker
                        .session
                        .as_ref()
                        .ok_or(api::Error::Access)
                        .and_then(Session::host_groups),
                ),
                Request::Forget => worker.forget(),
            };
            if replies.send_blocking(reply).is_err() {
                break;
            }
        }
    });
    (tx, rx)
}

struct Worker<V> {
    store: Store,
    session: Option<Session>,
    // The saved profile can differ from the live session after a storage failure.
    saved: Option<Profile>,
    vault: V,
}

impl<V: Vault> Worker<V> {
    fn restore(&mut self) -> Reply {
        self.saved = match self.store.profile() {
            Ok(profile) => profile,
            Err(_) => {
                return Reply::Setup(
                    None,
                    Some("Could not read the saved server. Enter the connection again."),
                );
            }
        };
        let Some(p) = self.saved.as_ref().filter(|p| p.remembered) else {
            return Reply::Setup(self.saved.clone(), None);
        };
        let Ok(token) = self.vault.get(&p.url) else {
            return Reply::Setup(
                self.saved.clone(),
                Some("Could not read the saved token. Unlock your keyring or enter it again."),
            );
        };
        let mut session = match p.server().and_then(|s| Session::new(s, token)) {
            Ok(session) => session,
            Err(_) => {
                return Reply::Setup(
                    self.saved.clone(),
                    Some("Check your saved server and token."),
                );
            }
        };
        // A temporarily unreachable server must still be monitored after login.
        let snapshot = session.poll();
        self.session = Some(session);
        Reply::Connected(p.clone(), snapshot, None)
    }

    fn connect(&mut self, server: Server, token: Secret, remember: bool) -> Reply {
        let mut session = match Session::new(server.clone(), token.clone()) {
            Ok(s) => s,
            Err(e) => return Reply::Rejected(e.to_string()),
        };
        let problems = match session.poll() {
            Ok(p) => p,
            Err(e) => return Reply::Rejected(e.to_string()),
        };

        // Only a successful poll replaces a working connection. Never fall back to
        // writing a token into a file if the desktop keyring is unavailable.
        let (profile, warning) = self.save_connection(server.url(), &token, remember);
        self.session = Some(session);
        Reply::Connected(profile, Ok(problems), warning)
    }

    fn save_connection(
        &mut self,
        url: &str,
        token: &str,
        remember: bool,
    ) -> (Profile, Option<&'static str>) {
        let mut profile = Profile {
            url: url.into(),
            remembered: remember,
        };
        // Publish the URL first. A failed file write must never create a secret
        // that Forget Connection cannot find or overwrite a working credential.
        if self.store.save_profile(&profile).is_err() {
            profile.remembered = false;
            return (
                profile,
                Some(
                    "Could not save server settings. Connected for this session only. Saved settings are unchanged.",
                ),
            );
        }
        let mut warning = None;
        if remember && self.vault.put(url, token).is_err() {
            profile.remembered = false;
            warning =
                Some("Could not save the token in your keyring. Connected for this session only.");
            if self.store.save_profile(&profile).is_err() {
                warning = Some(
                    "Could not save the token or update server settings. Connect again after restarting.",
                );
            }
        }
        if let Some(old) = &self.saved
            && old.remembered
            && (old.url != profile.url || !profile.remembered)
            && self.vault.remove(&old.url).is_err()
        {
            warning = Some(if profile.remembered {
                "Could not remove the previous token. Delete it from your desktop keyring."
            } else {
                "Connected for this session only. The previous token could not be removed from the keyring."
            });
        }
        self.saved = Some(profile.clone());
        (profile, warning)
    }

    fn forget(&mut self) -> Reply {
        if let Some(p) = &self.saved
            && p.remembered
            && self.vault.remove(&p.url).is_err()
        {
            return Reply::ForgetFailed(
                "Could not remove the token. Unlock your desktop keyring and try again.",
            );
        }
        if self.store.forget().is_err() {
            return Reply::ForgetFailed(
                "Could not remove server settings. Check your configuration directory.",
            );
        }
        self.saved = None;
        self.session = None;
        Reply::Setup(None, None)
    }
}

trait Vault {
    fn get(&self, url: &str) -> keyring::Result<Secret>;
    fn put(&mut self, url: &str, token: &str) -> keyring::Result<()>;
    fn remove(&mut self, url: &str) -> keyring::Result<()>;
}

struct DesktopVault;

impl Vault for DesktopVault {
    fn get(&self, url: &str) -> keyring::Result<Secret> {
        keyring::Entry::new(APP_ID, url)?
            .get_password()
            .map(Secret::new)
    }

    fn put(&mut self, url: &str, token: &str) -> keyring::Result<()> {
        keyring::Entry::new(APP_ID, url)?.set_password(token)
    }

    fn remove(&mut self, url: &str) -> keyring::Result<()> {
        match keyring::Entry::new(APP_ID, url)?.delete_credential() {
            Err(keyring::Error::NoEntry) => Ok(()),
            result => result,
        }
    }
}

#[cfg(test)]
mod tests;
