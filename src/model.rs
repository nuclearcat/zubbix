// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

//! Domain types and pure monitoring decisions. Nothing here requires a display or D-Bus.
use crate::rule::Rule;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::HashSet,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

pub const INTERVALS: [u64; 6] = [15, 30, 60, 120, 300, 600];

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Unclassified,
    Information,
    Warning,
    Average,
    High,
    Disaster,
}

impl Severity {
    pub const ALL: [Self; 6] = [
        Self::Unclassified,
        Self::Information,
        Self::Warning,
        Self::Average,
        Self::High,
        Self::Disaster,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Unclassified => "Not classified",
            Self::Information => "Information",
            Self::Warning => "Warning",
            Self::Average => "Average",
            Self::High => "High",
            Self::Disaster => "Disaster",
        }
    }

    pub fn css(self) -> &'static str {
        match self {
            Self::Unclassified => "unclassified",
            Self::Information => "information",
            Self::Warning => "warning-level",
            Self::Average => "average",
            Self::High => "high",
            Self::Disaster => "disaster",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub event: u64,
    pub trigger: u64,
    pub started: u64,
    pub name: String,
    pub hosts: String,
    /// Visible host groups for this trigger, shared across events. Empty means unknown.
    pub groups: Arc<[String]>,
    pub severity: Severity,
    pub acknowledged: bool,
    pub suppressed: bool,
}

impl Problem {
    pub fn age(&self, time: u64) -> String {
        let secs = time.saturating_sub(self.started);
        match secs {
            0..60 => "<1m".into(),
            60..3600 => format!("{}m", secs / 60),
            3600..86400 => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
            _ => format!("{}d {}h", secs / 86400, secs % 86400 / 3600),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Preferences {
    pub interval: u64,
    pub notify: bool,
    pub minimum: Severity,
    pub include_acknowledged: bool,
    pub include_suppressed: bool,
    pub show_details: bool,
    pub show_count: bool,
    pub count_minimum: Severity,
    pub count_acknowledged: bool,
    pub problem_filter: Rule,
    pub filter_alerts: bool,
    pub filter_count: bool,
    pub list: ListView,
    pub snoozed_until: u64,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            interval: 60,
            notify: true,
            minimum: Severity::Warning,
            include_acknowledged: false,
            include_suppressed: false,
            show_details: true,
            show_count: true,
            count_minimum: Severity::Unclassified,
            count_acknowledged: false,
            problem_filter: Rule::default(),
            filter_alerts: true,
            filter_count: true,
            list: ListView::default(),
            snoozed_until: 0,
        }
    }
}

impl Preferences {
    pub fn audible(&self, time: u64) -> bool {
        self.notify && self.snoozed_until <= time
    }

    pub fn allows(&self, problem: &Problem) -> bool {
        problem.severity >= self.minimum
            && (self.include_acknowledged || !problem.acknowledged)
            && (self.include_suppressed || !problem.suppressed)
            && (!self.filter_alerts || self.problem_filter.matches(problem))
    }

    pub fn delay(&self, failures: u32) -> u64 {
        // The first failure retries at the regular interval. Stop growing after 15 minutes.
        (self.interval * (1 << failures.saturating_sub(1).min(6))).min(900)
    }
}

/// Only complete, successful snapshots advance the baseline. A transient outage must
/// never look like all problems recovered and then returned.
#[derive(Default)]
pub struct Feed {
    pub problems: Vec<Problem>,
    pub updated: Option<u64>,
    pub failures: u32,
    pub error: Option<String>,
    pub missing_hosts: bool,
}

impl Feed {
    pub fn accept(
        &mut self,
        mut problems: Vec<Problem>,
        preferences: &Preferences,
        time: u64,
    ) -> Vec<u64> {
        problems.sort_by_key(|p| Reverse((p.severity, p.started, p.event)));
        let alerts = if self.updated.is_some() && preferences.audible(time) {
            let previous: HashSet<_> = self.problems.iter().map(|p| p.event).collect();
            problems
                .iter()
                .filter(|p| !previous.contains(&p.event) && preferences.allows(p))
                .map(|p| p.event)
                .collect()
        } else {
            Vec::new()
        };
        self.missing_hosts = problems.iter().any(|p| p.hosts.is_empty());
        self.problems = problems;
        self.updated = Some(time);
        self.error = None;
        self.failures = 0;
        alerts
    }

    pub fn failed(&mut self, error: String) {
        self.failures = self.failures.saturating_add(1);
        self.error = Some(error);
    }

    pub fn tray_count(&self, prefs: &Preferences) -> usize {
        // accept() sorts by descending severity, so qualifying problems come first.
        let end = self
            .problems
            .partition_point(|p| p.severity >= prefs.count_minimum);
        self.problems[..end]
            .iter()
            .filter(|p| prefs.count_acknowledged || !p.acknowledged)
            .filter(|p| !prefs.filter_count || prefs.problem_filter.matches(p))
            .count()
    }

    pub fn find(&self, event: u64) -> Option<&Problem> {
        self.problems.iter().find(|p| p.event == event)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    #[default]
    Severity,
    Newest,
    Oldest,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Any,
    Unacknowledged,
    Acknowledged,
    Suppressed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    #[default]
    Exactly,
    AtLeast,
    Above,
}

impl Comparison {
    pub fn matches(self, actual: Severity, level: Severity) -> bool {
        match self {
            Self::Exactly => actual == level,
            Self::AtLeast => actual >= level,
            Self::Above => actual > level,
        }
    }
}

/// The Problems list controls remembered between sessions. Search text is not stored.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ListView {
    pub severity: Option<Severity>,
    pub comparison: Comparison,
    pub status: Status,
    pub sort: Sort,
    pub use_filter: bool,
}

impl Default for ListView {
    fn default() -> Self {
        Self {
            severity: None,
            comparison: Comparison::default(),
            status: Status::Unacknowledged,
            sort: Sort::default(),
            use_filter: false,
        }
    }
}

#[derive(Default)]
pub struct Filter<'a> {
    pub query: String,
    pub severity: Option<Severity>,
    pub comparison: Comparison,
    pub status: Status,
    pub sort: Sort,
    pub rule: Option<&'a Rule>,
}

impl Filter<'_> {
    pub fn active(&self) -> bool {
        !self.query.trim().is_empty()
            || self.severity.is_some()
            || self.status != Status::Any
            || self.rule.is_some_and(Rule::active)
    }

    pub fn apply<'a>(&self, feed: &'a Feed) -> Vec<&'a Problem> {
        let query = self.query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        let exact_event = query
            .trim()
            .strip_prefix('#')
            .and_then(|s| s.parse::<u64>().ok());
        let mut matches: Vec<_> = feed
            .problems
            .iter()
            .filter(|p| {
                self.severity
                    .is_none_or(|s| self.comparison.matches(p.severity, s))
                    && match self.status {
                        Status::Any => true,
                        Status::Unacknowledged => !p.acknowledged,
                        Status::Acknowledged => p.acknowledged,
                        Status::Suppressed => p.suppressed,
                    }
            })
            .filter(|p| self.rule.is_none_or(|rule| rule.matches(p)))
            .filter(|p| {
                if let Some(id) = exact_event {
                    return p.event == id;
                }
                if terms.is_empty() {
                    return true;
                }
                let search = format!("{} {} {} {}", p.hosts, p.name, p.event, p.severity.label())
                    .to_lowercase();
                terms.iter().all(|term| search.contains(term))
            })
            .collect();
        match self.sort {
            Sort::Severity => {} // Already sorted by Feed::accept.
            Sort::Newest => matches.sort_by_key(|p| Reverse((p.started, p.event))),
            Sort::Oldest => matches.sort_by_key(|p| (p.started, p.event)),
        }
        matches
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problem(event: u64, severity: Severity) -> Problem {
        Problem {
            event,
            trigger: 45,
            started: event,
            name: "Disk almost full".into(),
            hosts: format!("DB-{event}"),
            groups: Arc::default(),
            severity,
            acknowledged: false,
            suppressed: false,
        }
    }

    #[test]
    fn existing_preferences_count_all_severities_by_default() {
        let prefs: Preferences =
            serde_json::from_str(r#"{"minimum":"high","show_count":true}"#).unwrap();
        assert_eq!(prefs.minimum, Severity::High);
        assert_eq!(prefs.count_minimum, Severity::Unclassified);
        assert!(!prefs.count_acknowledged && !prefs.include_acknowledged);
        assert!(!prefs.problem_filter.active());
        assert!(prefs.filter_count && prefs.filter_alerts);
        assert_eq!(prefs.list, ListView::default());
        assert_eq!(prefs.list.status, Status::Unacknowledged);
    }

    #[test]
    fn saved_rule_narrows_alerts_without_removing_events_or_replaying_them() {
        let mut prefs = Preferences {
            problem_filter: "[!][Databases] AND [Production]".to_string().into(),
            ..Default::default()
        };
        let mut feed = Feed::default();
        feed.accept(vec![], &prefs, 1);
        let mut rows = crate::demo::snapshot();
        assert_eq!(feed.accept(rows.clone(), &prefs, 2), [4608, 4606, 4605]);
        assert_eq!(feed.problems.len(), 6);
        assert_eq!(feed.tray_count(&prefs), 3);
        prefs.filter_count = false;
        assert_eq!(feed.tray_count(&prefs), 5);
        rows[0].groups = ["Production".into()].into();
        rows[2].acknowledged = false;
        assert!(feed.accept(rows.clone(), &prefs, 3).is_empty());
        prefs.filter_alerts = false;
        rows.push(problem(5011, Severity::High));
        assert_eq!(feed.accept(rows, &prefs, 4), [5011]);
        prefs.filter_alerts = true;
        assert!(!prefs.allows(feed.find(5011).unwrap()));
    }

    #[test]
    fn acknowledged_opt_ins_are_independent_and_update_on_the_next_snapshot() {
        let mut prefs = Preferences::default();
        let mut feed = Feed::default();
        let mut rows = vec![problem(12, Severity::High)];
        feed.accept(vec![], &prefs, 1);
        assert_eq!(feed.accept(rows.clone(), &prefs, 2), [12]);
        assert_eq!(feed.tray_count(&prefs), 1);
        rows[0].acknowledged = true;
        assert!(feed.accept(rows.clone(), &prefs, 3).is_empty());
        assert_eq!(feed.tray_count(&prefs), 0);
        assert!(!prefs.allows(&rows[0]));
        prefs.count_acknowledged = true;
        assert_eq!(feed.tray_count(&prefs), 1);
        assert!(!prefs.allows(&rows[0]));
        prefs.include_acknowledged = true;
        rows.push(Problem {
            event: 13,
            ..rows[0].clone()
        });
        assert_eq!(feed.accept(rows, &prefs, 4), [13]);
    }

    #[test]
    fn exact_inclusive_and_strict_severity_filters_compose_with_state_and_rule() {
        let mut feed = Feed::default();
        feed.accept(crate::demo::snapshot(), &Preferences::default(), 1);
        let rule = Rule::from("[Production] AND NOT [Databases]".to_string());
        let mut filter = Filter {
            severity: Some(Severity::Warning),
            status: Status::Unacknowledged,
            rule: Some(&rule),
            ..Default::default()
        };
        let events = |filter: &Filter| {
            filter
                .apply(&feed)
                .iter()
                .map(|p| p.event)
                .collect::<Vec<_>>()
        };
        assert_eq!(events(&filter), [4605]);
        filter.comparison = Comparison::AtLeast;
        assert_eq!(events(&filter), [4608, 4606, 4605]);
        filter.comparison = Comparison::Above;
        assert_eq!(events(&filter), [4608, 4606]);
        filter.query = "store".into();
        assert_eq!(events(&filter), [4606]);
        filter.query.clear();
        filter.rule = None;
        filter.severity = Some(Severity::Disaster);
        assert!(events(&filter).is_empty());
        filter.severity = None;
        assert_eq!(events(&filter).len(), 5);
        filter.status = Status::Acknowledged;
        assert_eq!(events(&filter), [4607]);
    }

    #[test]
    fn outage_does_not_reset_baseline_and_new_events_arrive_in_priority_order() {
        let mut feed = Feed::default();
        let prefs = Preferences::default();
        let first = problem(123, Severity::High);
        assert!(feed.accept(vec![first.clone()], &prefs, 200).is_empty());
        feed.failed("Offline".into());
        assert_eq!(feed.updated, Some(200));
        assert_eq!(feed.problems, std::slice::from_ref(&first));
        let next = vec![
            first,
            problem(125, Severity::Warning),
            problem(124, Severity::Disaster),
        ];
        assert_eq!(feed.accept(next.clone(), &prefs, 210), [124, 125]);
        assert!(feed.accept(next, &prefs, 220).is_empty());
        assert_eq!(feed.failures, 0);
        assert!(feed.error.is_none());
        assert!(feed.accept(vec![], &prefs, 240).is_empty());
        assert_eq!(
            feed.accept(vec![problem(129, Severity::High)], &prefs, 260),
            [129]
        );
    }

    #[test]
    fn snooze_and_thresholds_never_hide_rows_or_replay_alerts() {
        let mut feed = Feed::default();
        let mut prefs = Preferences {
            snoozed_until: 30,
            ..Default::default()
        };
        feed.accept(vec![], &prefs, 10);
        let mut rows = vec![problem(1, Severity::Disaster)];
        assert!(feed.accept(rows.clone(), &prefs, 29).is_empty());
        rows.extend([
            Problem {
                acknowledged: true,
                ..problem(2, Severity::Average)
            },
            Problem {
                suppressed: true,
                ..problem(3, Severity::Disaster)
            },
            problem(4, Severity::Information),
            problem(5, Severity::Warning),
        ]);
        assert_eq!(feed.accept(rows.clone(), &prefs, 30), [5]);
        assert_eq!(feed.problems.len(), 5);
        prefs.minimum = Severity::Unclassified;
        prefs.include_acknowledged = true;
        prefs.include_suppressed = true;
        assert!(feed.accept(rows.clone(), &prefs, 40).is_empty());
        prefs.notify = false;
        rows.push(problem(6, Severity::Disaster));
        assert!(feed.accept(rows, &prefs, 50).is_empty());
    }

    #[test]
    fn matching_uses_every_word_and_combines_with_filters() {
        let mut feed = Feed::default();
        feed.accept(
            vec![
                problem(17, Severity::High),
                Problem {
                    acknowledged: true,
                    ..problem(18, Severity::Average)
                },
            ],
            &Preferences::default(),
            35,
        );
        let mut filter = Filter {
            query: "  db-1 DISK ".into(),
            sort: Sort::Newest,
            ..Default::default()
        };
        assert_eq!(filter.apply(&feed)[0].event, 18);
        filter.status = Status::Unacknowledged;
        assert_eq!(filter.apply(&feed).len(), 1);
        filter.severity = Some(Severity::Average);
        assert!(filter.apply(&feed).is_empty());
    }

    #[test]
    fn exact_event_search_excludes_partial_matches() {
        let mut feed = Feed::default();
        feed.accept(
            vec![problem(7, Severity::High), problem(17, Severity::High)],
            &Preferences::default(),
            40,
        );
        let filter = Filter {
            query: "#7".into(),
            ..Default::default()
        };
        let found = filter.apply(&feed);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].event, 7);
    }

    #[test]
    fn bounded_retry_delay_and_age() {
        let prefs = Preferences::default();
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 40].map(|f| prefs.delay(f)),
            [60, 60, 120, 240, 480, 900, 900]
        );
        let p = problem(100, Severity::Warning);
        assert_eq!(p.age(10), "<1m");
        assert_eq!(p.age(3700), "1h 0m");
        assert_eq!(p.age(180100), "2d 2h");
    }
}
