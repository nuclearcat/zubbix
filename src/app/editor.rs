// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

//! Keep the draft in the GTK buffer until Apply. Polling and notifications
//! continue to use the last saved rule while the editor is open.
use super::{Controller, Page, Preferences, Request, native};
use crate::rule::{Rule, quote_group};
use glib::{Object, prelude::*};
use std::collections::BTreeSet;

impl Controller {
    pub(super) fn rule_summary(&self) {
        let rule = &self.prefs.problem_filter;
        let summary = if rule.error().is_some() {
            "Invalid filter — edit or clear it"
        } else if rule.active() {
            rule.text()
        } else {
            "Filter by host group, state or severity"
        };
        self.ui.get("rule_row").set_property("subtitle", summary);
        self.ui.label("rule_summary", summary);
        self.ui
            .get("rule_summary")
            .set_property("tooltip-text", summary);
        if !rule.active() {
            self.ui.get("use_rule").set_property("active", false);
        }
    }

    pub(super) fn edit_rule(&mut self) {
        self.rule_return = self.page;
        self.ui
            .get("rule_text")
            .set_property("text", self.prefs.problem_filter.text().replace('\0', "�"));
        self.ui
            .get("filter_alerts")
            .set_property("active", self.prefs.filter_alerts);
        self.ui
            .get("filter_count")
            .set_property("active", self.prefs.filter_count);
        self.page(Page::RuleEditor);
        if let Some(worker) = &self.worker {
            self.groups_pending = self.groups_pending || worker.send(Request::HostGroups).is_ok();
        }
        self.populate_groups(None);
        self.preview_rule();
        native::focus(&self.ui.get("rule_view"));
    }

    fn selected_group(&self) -> Option<String> {
        self.ui
            .get("group_choice")
            .property::<Option<Object>>("selected-item")
            .map(|item| item.property("string"))
    }

    pub(super) fn populate_groups(&self, suggestions: Option<Vec<String>>) {
        let selected = self.selected_group();
        let hint = if self.groups_pending {
            "Loading host groups…"
        } else if suggestions.is_none() && !self.demo {
            "Could not load all groups. Choose from current problems or type a name."
        } else {
            ""
        };
        let mut names: BTreeSet<_> = suggestions.unwrap_or_default().into_iter().collect();
        for problem in &self.feed.problems {
            names.extend(problem.groups.iter().cloned());
        }
        let names: Vec<_> = names.into_iter().collect();
        native::set_strings(&self.ui.get("group_names"), &names);
        if let Some(name) = selected
            && let Ok(index) = names.binary_search(&name)
        {
            self.ui
                .get("group_choice")
                .set_property("selected", index as u32);
        }
        self.ui.show("group_picker", !names.is_empty());
        self.ui.label("group_hint", hint);
        self.ui.show("group_hint", !hint.is_empty());
    }

    pub(super) fn insert_group(&self, include: bool) {
        let Some(name) = self.selected_group() else {
            return;
        };
        let buffer = self.ui.get("rule_text");
        let cursor = buffer.property::<i32>("cursor-position") as usize;
        let before: String = self.ui.text("rule_text").chars().take(cursor).collect();
        let mut part = String::new();
        if !buffer.property::<bool>("has-selection")
            && !before.trim_end().ends_with("[!]")
            && (before.trim_end().ends_with([']', ')'])
                || (!before.trim().is_empty() && Rule::from(before).error().is_none()))
        {
            part.push_str(" AND ");
        }
        if !include {
            part.push_str("[!]");
        }
        part.push_str(&quote_group(&name));
        self.insert_token(&part);
    }

    pub(super) fn insert_token(&self, text: &str) {
        let view = self.ui.get("rule_view");
        native::focus(&view);
        view.emit_by_name::<()>("insert-at-cursor", &[&text]);
    }

    fn draft(&self) -> Preferences {
        Preferences {
            problem_filter: self.ui.text("rule_text").into(),
            filter_alerts: self.ui.active("filter_alerts"),
            filter_count: self.ui.active("filter_count"),
            ..self.prefs.clone()
        }
    }

    pub(super) fn preview_rule(&self) {
        let prefs = self.draft();
        let rule = &prefs.problem_filter;
        self.ui.enable("apply_rule", rule.error().is_none());
        self.ui.enable("clear_rule", rule.active());
        native::style(
            &self.ui.get("rule_preview"),
            "error",
            rule.error().is_some(),
        );
        let mut alerts = String::new();
        let mut count = String::new();
        let preview = if let Some(error) = rule.error() {
            error.to_owned()
        } else if self.feed.updated.is_none() {
            "Preview unavailable until the first successful check.".into()
        } else {
            let mut matches = 0;
            let mut unknown = 0;
            for problem in &self.feed.problems {
                match rule.evaluate(problem) {
                    Some(true) => matches += 1,
                    None => unknown += 1,
                    Some(false) => {}
                }
            }
            let total = self.feed.problems.len();
            let mut text = format!("Matches {matches} of {total} problems");
            if unknown > 0 {
                text.push_str(&format!(" · {unknown} missing host group data"));
            }
            if self.feed.error.is_some() {
                text.push_str(" · Last successful check");
            }
            alerts = if prefs.notify {
                let eligible = self
                    .feed
                    .problems
                    .iter()
                    .filter(|p| prefs.allows(p))
                    .count();
                format!("{eligible} of {total} meet the alert criteria")
            } else {
                "Notifications are off".into()
            };
            count = if prefs.show_count {
                format!("Counting {} of {total}", self.feed.tray_count(&prefs))
            } else {
                "Tray count is off".into()
            };
            text
        };
        self.ui.label("rule_preview", &preview);
        self.ui
            .get("rule_alert_row")
            .set_property("subtitle", alerts);
        self.ui
            .get("rule_count_row")
            .set_property("subtitle", count);
    }

    pub(super) fn apply_rule(&mut self) {
        let mut prefs = self.draft();
        if prefs.problem_filter.error().is_some() {
            self.preview_rule();
            return;
        }
        prefs.list.use_filter &= prefs.problem_filter.active();
        self.save_preferences(prefs);
        self.rule_summary();
        self.list.reset_page();
        self.page(self.rule_return);
    }
}
