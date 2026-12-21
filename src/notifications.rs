// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

use crate::{
    APP_ID,
    model::{Feed, Preferences, Problem, Severity, now},
};
use gio::{Application, Notification, NotificationPriority, prelude::*};
use std::collections::HashSet;

const ALERT: &str = "new-problems";
const OFFLINE: &str = "monitor-offline";

/// Use one replaceable notification per burst. Track its members so obsolete
/// details disappear from the desktop when a problem leaves the current list.
#[derive(Default)]
pub struct Alerts {
    displayed: Vec<u64>,
    offline: bool,
}

struct Notice {
    title: String,
    body: String,
}

fn describe(first: &Problem, count: usize, details: bool) -> Notice {
    let title = if count > 1 {
        format!("{count} new problems")
    } else if details && !first.hosts.is_empty() {
        format!(
            "{} · {}",
            first.severity.label(),
            first.hosts.chars().take(80).collect::<String>()
        )
    } else {
        format!("New {} problem", first.severity.label().to_lowercase())
    };
    let body = if !details {
        if count > 1 {
            format!(
                "Highest severity is {}. Open Zubbix to review.",
                first.severity.label()
            )
        } else {
            "Open Zubbix to review active problems.".into()
        }
    } else if count > 1 {
        let host = if first.hosts.is_empty() {
            String::new()
        } else {
            format!("{} — ", first.hosts)
        };
        format!("{} · {host}{}", first.severity.label(), first.name)
    } else {
        first.name.clone()
    };
    Notice {
        title,
        body: body.chars().take(240).collect(),
    }
}

impl Alerts {
    pub fn test(app: &Application) -> bool {
        if app.dbus_connection().is_none() {
            return false;
        }
        let notification = Notification::new("Zubbix test notification");
        notification.set_body(Some(
            "Desktop alerts are working. Select this notification to return to Zubbix.",
        ));
        notification.set_icon(&gio::ThemedIcon::new(APP_ID));
        notification.set_default_action("app.show");
        app.send_notification(Some("test-notification"), &notification);
        true
    }

    pub fn clear(&mut self, app: &Application) {
        if !self.displayed.is_empty() {
            self.displayed.clear();
            app.withdraw_notification(ALERT);
        }
        if self.offline {
            self.offline = false;
            app.withdraw_notification(OFFLINE);
        }
    }

    /// Withdraw a burst if one of its problems recovered, was acknowledged
    /// or stopped matching the current notification settings.
    pub fn reconcile(&mut self, app: &Application, feed: &Feed, prefs: &Preferences) {
        if self.displayed.is_empty() {
            return;
        }
        let mut pending: HashSet<_> = self.displayed.iter().copied().collect();
        for problem in &feed.problems {
            if pending.contains(&problem.event) && prefs.allows(problem) {
                pending.remove(&problem.event);
                if pending.is_empty() {
                    return;
                }
            }
        }
        app.withdraw_notification(ALERT);
        self.displayed.clear();
    }

    pub fn update(
        &mut self,
        app: &Application,
        feed: &Feed,
        events: Vec<u64>,
        prefs: &Preferences,
        foreground: bool,
    ) -> Option<(u64, String)> {
        let bus = app.dbus_connection().is_some();
        if !prefs.audible(now()) {
            self.clear(app);
            return None;
        }
        if feed.failures == 0 && self.offline {
            app.withdraw_notification(OFFLINE);
            self.offline = false;
        } else if feed.failures >= 3 && !self.offline && bus {
            let note = Notification::new("Zabbix monitoring interrupted");
            note.set_body(Some("Three checks failed. Zubbix will keep retrying."));
            note.set_default_action("app.show");
            app.send_notification(Some(OFFLINE), &note);
            self.offline = true;
        }
        if feed.failures == 0 {
            self.reconcile(app, feed, prefs);
        }
        let first = feed.find(*events.first()?)?;
        let message = describe(first, events.len(), prefs.show_details);
        // When the window has focus, show a single actionable toast in it.
        // A demo never sends synthetic incidents to the real desktop.
        if foreground || !bus {
            return Some((first.event, format!("{} — {}", message.title, message.body)));
        }
        let note = Notification::new(&message.title);
        note.set_icon(&gio::ThemedIcon::new(APP_ID));
        note.set_body(Some(&message.body));
        if first.severity >= Severity::High {
            note.set_priority(NotificationPriority::High);
        }
        note.set_default_action_and_target_value("app.review", Some(&first.event.to_variant()));
        if events.len() == 1 {
            note.add_button_with_target_value(
                "Open in Zabbix",
                "app.event",
                Some(&first.event.to_variant()),
            );
        } else {
            note.add_button("Open Zabbix", "app.open");
        }
        app.send_notification(Some(ALERT), &note);
        self.displayed = events;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_show_the_right_detail_and_respect_privacy() {
        let problem = crate::demo::next(91);
        let notice = describe(&problem, 1, true);
        assert!(notice.title.contains(&problem.hosts) && notice.body.contains(&problem.name));
        let grouped = describe(&problem, 7, true);
        assert!(
            grouped.title.starts_with("7 new problems") && grouped.body.contains(&problem.hosts)
        );
        for n in [1, 3] {
            let notice = describe(&problem, n, false);
            let text = format!("{} {}", notice.title, notice.body);
            assert!(!text.contains(&problem.hosts));
            assert!(!text.contains(&problem.name));
        }
    }
}
