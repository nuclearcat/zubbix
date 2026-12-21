// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

//! A self-contained preview. No server, saved preferences or keyring access.
use crate::model::{Problem, Severity, now};

fn example(event: u64, severity: Severity, host: &str, name: &str, age: u64) -> Problem {
    let groups = match host {
        "db-primary-01" | "cache-02" => ["Production", "Databases"],
        "worker-04" | "node-03" => ["Lab", "Linux servers"],
        "store-01" => ["Production", "Storage"],
        "backup-01" => ["Lab", "Storage"],
        _ => ["Production", "Web servers"],
    };
    Problem {
        event,
        trigger: event + 1000,
        started: now().saturating_sub(age),
        name: name.into(),
        hosts: host.into(),
        groups: groups.map(String::from).into(),
        severity,
        acknowledged: false,
        suppressed: false,
    }
}

pub fn snapshot() -> Vec<Problem> {
    use Severity::*;
    vec![
        example(
            4609,
            Disaster,
            "db-primary-01",
            "Database is unavailable",
            126,
        ),
        example(
            4608,
            High,
            "api-eu-west-02",
            "Response time above 2 seconds",
            546,
        ),
        Problem {
            acknowledged: true,
            ..example(4607, High, "worker-04", "CPU utilization above 95%", 2100)
        },
        example(4606, Average, "store-01", "Free disk space below 10%", 4020),
        example(
            4605,
            Warning,
            "edge-02",
            "Certificate expires in 7 days",
            10860,
        ),
        Problem {
            suppressed: true,
            ..example(
                4604,
                Information,
                "backup-01",
                "Scheduled maintenance in progress",
                86400,
            )
        },
    ]
}

pub fn next(event: u64) -> Problem {
    let (host, name) = match event % 3 {
        0 => ("api-us-east-01", "HTTP error rate above 5%"),
        1 => ("cache-02", "Cache connection lost"),
        _ => ("node-03", "Monitoring agent is unreachable"),
    };
    example(event, Severity::Disaster, host, name, 0)
}
