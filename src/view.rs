// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

//! Rendering and filtering are local. No network request is needed to browse,
//! sort or search a snapshot.
use crate::{
    model::{Comparison, Feed, Filter, Problem, Severity, Sort, Status, now},
    native::{self, Builder},
    rule::Rule,
};
use glib::{Object, prelude::*};

const PAGE_SIZE: usize = 75;
const COMPACT_WIDTH: i32 = 530;

pub fn local_time(epoch: u64, format: &str) -> String {
    glib::DateTime::from_unix_local(epoch as i64)
        .and_then(|d| d.format(format))
        .map(|s| s.to_string())
        .unwrap_or_else(|_| "Unknown".into())
}

struct Row {
    data: Problem,
    widget: Object,
    age: Object,
}

impl Row {
    fn new(problem: &Problem, compact: bool) -> Self {
        let row = Builder::new(if compact {
            include_str!("../data/problem-compact.ui")
        } else {
            include_str!("../data/problem.ui")
        });
        row.label("level", problem.severity.label());
        native::style(&row.get("level"), problem.severity.css(), true);
        row.label("name", &problem.name);
        let mut host = if problem.hosts.is_empty() {
            format!("Trigger {}", problem.trigger)
        } else {
            problem.hosts.clone()
        };
        if problem.acknowledged {
            host.push_str("   ·   Acknowledged");
        }
        if problem.suppressed {
            host.push_str("   ·   Suppressed");
        }
        row.label("host", &host);
        let widget = row.get("row");
        let when = local_time(problem.started, "%d %b %Y, %H:%M:%S");
        let mut tooltip = format!(
            "{}\n{host}\nStarted {when}  ·  Event {}",
            problem.name, problem.event
        );
        if !problem.groups.is_empty() {
            let names = problem
                .groups
                .iter()
                .take(12)
                .map(String::as_str)
                .collect::<Vec<_>>();
            let groups = names.join(", ");
            tooltip.push_str("\nHost groups  ·  ");
            tooltip.extend(groups.chars().take(300));
            if names.len() < problem.groups.len() || groups.chars().count() > 300 {
                tooltip.push('…');
            }
        }
        widget.set_property("tooltip-text", tooltip);
        widget.set_property("action-target", problem.event.to_variant());
        widget.set_property("action-name", "app.event");
        Self {
            data: problem.clone(),
            widget,
            age: row.get("age"),
        }
    }
}

pub struct List {
    rows: Vec<Row>,
    limit: usize,
    compact: bool,
    pub sort: Sort,
}

impl Default for List {
    fn default() -> Self {
        Self {
            rows: vec![],
            limit: PAGE_SIZE,
            compact: false,
            sort: Sort::Severity,
        }
    }
}

fn filter<'a>(ui: &Builder, sort: Sort, rule: &'a Rule) -> Filter<'a> {
    let index = ui.get("level_filter").property::<u32>("selected");
    let severity = if (1..=6).contains(&index) {
        Some(Severity::ALL[6 - index as usize])
    } else {
        None
    };
    let status = match ui.get("state_filter").property::<u32>("selected") {
        1 => Status::Unacknowledged,
        2 => Status::Acknowledged,
        3 => Status::Suppressed,
        _ => Status::Any,
    };
    let comparison = match ui.get("level_match").property::<u32>("selected") {
        1 => Comparison::AtLeast,
        2 => Comparison::Above,
        _ => Comparison::Exactly,
    };
    Filter {
        query: ui.text("search"),
        severity,
        comparison,
        status,
        sort,
        rule: (rule.active() && ui.active("use_rule")).then_some(rule),
    }
}

pub fn reset_filters(ui: &Builder) {
    for name in ["level_filter", "level_match", "state_filter"] {
        ui.get(name).set_property("selected", 0u32);
    }
    ui.get("search").set_property("text", "");
    ui.get("search_toggle").set_property("active", false);
    ui.get("use_rule").set_property("active", false);
}

impl List {
    pub fn needs_resize(&self, ui: &Builder) -> bool {
        self.compact != (ui.get("window").property::<i32>("default-width") < COMPACT_WIDTH)
    }

    pub fn reset_page(&mut self) {
        self.limit = PAGE_SIZE;
    }
    pub fn more(&mut self) {
        self.limit += PAGE_SIZE;
    }

    pub fn update_ages(&self) {
        let time = now();
        for r in &self.rows {
            let age = r.data.age(time);
            if r.age.property::<String>("label") != age {
                r.age.set_property("label", age);
            }
        }
    }

    pub fn review(&mut self, ui: &Builder, feed: &Feed, rule: &Rule, id: u64) {
        reset_filters(ui);
        self.reset_page();
        let matches = filter(ui, self.sort, rule).apply(feed);
        if matches.iter().take(PAGE_SIZE).all(|p| p.event != id) && feed.find(id).is_some() {
            // A newly reported warning can be buried under thousands of old
            // high-severity problems. Avoid constructing widgets for all of them.
            ui.get("search_toggle").set_property("active", true);
            ui.get("search").set_property("text", format!("#{id}"));
        }
        self.render(ui, feed, rule);
        if let Some(row) = self.rows.iter().find(|r| r.data.event == id) {
            native::focus(&row.widget);
            native::style(&row.widget, "reviewing", true);
            let widget = row.widget.downgrade();
            glib::timeout_add_seconds_local_once(6, move || {
                if let Some(row) = widget.upgrade() {
                    native::style(&row, "reviewing", false);
                }
            });
        } else {
            ui.toast("This problem is no longer active.");
        }
    }

    pub fn render(&mut self, ui: &Builder, feed: &Feed, rule: &Rule) {
        let filter = filter(ui, self.sort, rule);
        let matches = filter.apply(feed);
        let count = matches.len();
        let filtered = filter.active() && !feed.problems.is_empty();
        let available = feed.updated.is_some();
        let shown = &matches[..self.limit.min(count)];
        let counter = if filtered {
            format!("{count} / {}", feed.problems.len())
        } else {
            count.to_string()
        };
        ui.label("count", &counter);
        ui.show("count", available);
        ui.show("filters", available && !feed.problems.is_empty());
        ui.show("level_match", filter.severity.is_some());
        ui.show(
            "rule_bar",
            rule.active() && available && !feed.problems.is_empty(),
        );
        ui.show("list", count > 0);
        ui.show("more", count > self.limit);
        if count > self.limit {
            ui.label(
                "more",
                &format!("Show {} More", (count - self.limit).min(PAGE_SIZE)),
            );
        }
        ui.show("empty", count == 0);
        if count == 0 {
            let (icon, title, description) =
                if feed.error.is_some() && (!available || feed.problems.is_empty()) {
                    (
                        "network-offline-symbolic",
                        "Unable to check problems",
                        "Check your connection or server settings.",
                    )
                } else if filtered
                    && filter.status == Status::Unacknowledged
                    && feed.problems.iter().all(|p| p.acknowledged)
                {
                    (
                        "system-search-symbolic",
                        "All active problems are acknowledged",
                        "Choose All states to include acknowledged problems.",
                    )
                } else if filtered {
                    (
                        "system-search-symbolic",
                        "No matches",
                        "Try a different search or clear the filters.",
                    )
                } else {
                    (
                        "object-select-symbolic",
                        "All clear",
                        "No active problems on the monitored hosts.",
                    )
                };
            let empty = ui.get("empty");
            empty.set_property("icon-name", icon);
            empty.set_property("title", title);
            empty.set_property("description", description);
            ui.show("reset_filters", filtered);
        }
        // Avoid disturbing scroll and keyboard focus on the common unchanged poll.
        let resized = self.needs_resize(ui);
        self.compact = ui.get("window").property::<i32>("default-width") < COMPACT_WIDTH;
        if resized {
            let margin = if self.compact { 12 } else { 22 };
            let page = ui.get("problem_page");
            page.set_property("margin-start", margin);
            page.set_property("margin-end", margin);
            let filters = ui.get("filters");
            let orientation =
                glib::EnumClass::with_type(filters.property_type("orientation").unwrap()).unwrap();
            let nick = if self.compact {
                "vertical"
            } else {
                "horizontal"
            };
            filters.set_property("orientation", orientation.to_value_by_nick(nick).unwrap());
        }
        let keep = self
            .rows
            .iter()
            .zip(shown.iter().copied())
            .take_while(|(r, p)| !resized && &r.data == *p)
            .count();
        let list = ui.get("list");
        let mut focused = None;
        for r in self.rows.drain(keep..) {
            if r.widget.property::<bool>("has-focus") {
                focused = Some(r.data.event);
            }
            native::list_row(&list, &r.widget, false);
        }
        for p in &shown[keep..] {
            let row = Row::new(p, self.compact);
            native::list_row(&list, &row.widget, true);
            if focused == Some(p.event) {
                native::focus(&row.widget);
            }
            self.rows.push(row);
        }
        self.update_ages();
    }
}
