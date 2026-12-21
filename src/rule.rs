// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

//! A local problem filter. Parse the saved text once, independently of how
//! many problems, notifications or views use it.
use crate::model::{Comparison, Problem, Severity};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct Rule {
    text: String,
    parsed: Result<Option<Expr>, String>,
}

impl Default for Rule {
    fn default() -> Self {
        String::new().into()
    }
}

impl From<String> for Rule {
    fn from(input: String) -> Self {
        let text = input.trim().to_owned();
        let parsed = if text.is_empty() {
            Ok(None)
        } else if text.chars().count() > 4096 {
            Err("Use at most 4096 characters.".into())
        } else {
            Parser { rest: &text }.parse().map(Some)
        };
        Self { text, parsed }
    }
}

impl From<Rule> for String {
    fn from(rule: Rule) -> String {
        rule.text
    }
}

impl Rule {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn active(&self) -> bool {
        !self.text.is_empty()
    }

    pub fn error(&self) -> Option<&str> {
        self.parsed.as_ref().err().map(String::as_str)
    }

    /// An unknown result (missing group data) cannot pass a filter, even
    /// under negation. An invalid hand-edited rule must never enable alerts.
    pub fn evaluate(&self, problem: &Problem) -> Option<bool> {
        match &self.parsed {
            Ok(None) => Some(true),
            Ok(Some(expr)) => expr.evaluate(problem),
            Err(_) => Some(false),
        }
    }

    pub fn matches(&self, problem: &Problem) -> bool {
        self.evaluate(problem) == Some(true)
    }
}

/// Quote a group selected from the server as one literal, including a name
/// containing the closing delimiter or the reserved exclusion prefix.
pub fn quote_group(name: &str) -> String {
    let mut quoted = String::from("[");
    for c in name.chars() {
        if matches!(c, '\\' | ']' | '*') || name == "!" {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push(']');
    quoted
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Expr {
    Group(Vec<String>),
    Acknowledged,
    Suppressed,
    Severity(Comparison, Severity),
    Not(Box<Expr>),
    And(Vec<Expr>),
    Or(Vec<Expr>),
}

impl Expr {
    fn evaluate(&self, p: &Problem) -> Option<bool> {
        match self {
            Self::Group(_) if p.groups.is_empty() => None,
            Self::Group(parts) => Some(p.groups.iter().any(|g| glob(parts, g))),
            Self::Acknowledged => Some(p.acknowledged),
            Self::Suppressed => Some(p.suppressed),
            Self::Severity(op, level) => Some(op.matches(p.severity, *level)),
            Self::Not(child) => child.evaluate(p).map(|v| !v),
            Self::And(terms) | Self::Or(terms) => {
                // A true OR branch or a false AND branch is decisive even if
                // another branch needed unavailable host group information.
                let decisive = matches!(self, Self::Or(_));
                let mut result = Some(!decisive);
                for term in terms {
                    match term.evaluate(p) {
                        Some(v) if v == decisive => return Some(v),
                        None => result = None,
                        _ => {}
                    }
                }
                result
            }
        }
    }
}

// Unescaped '*' splits a pattern into ordered literal parts. Match both ends
// and consume the middle from left to right without backtracking.
fn glob(parts: &[String], name: &str) -> bool {
    let [first, middle @ .., last] = parts else {
        return name == parts[0];
    };
    let Some(mut rest) = name.strip_prefix(first).and_then(|s| s.strip_suffix(last)) else {
        return false;
    };
    for part in middle {
        let Some((_, tail)) = rest.split_once(part) else {
            return false;
        };
        rest = tail;
    }
    true
}

struct Parser<'a> {
    rest: &'a str,
}

impl Parser<'_> {
    fn parse(&mut self) -> Result<Expr, String> {
        let length = self.rest.chars().count();
        let parsed = self.or(0).and_then(|expr| {
            if self.rest.is_empty() {
                Ok(expr)
            } else {
                Err("Expected AND or OR.")
            }
        });
        parsed.map_err(|msg| {
            let at = length - self.rest.chars().count() + 1;
            format!("{msg} (Character {at})")
        })
    }

    fn take(&mut self, token: &str) -> bool {
        self.rest = self.rest.trim_start();
        if self
            .rest
            .get(..token.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(token))
            && !(token.ends_with(char::is_alphanumeric)
                && self.rest[token.len()..].starts_with(char::is_alphanumeric))
        {
            self.rest = &self.rest[token.len()..];
            true
        } else {
            false
        }
    }

    fn or(&mut self, depth: u8) -> Result<Expr, &'static str> {
        let first = self.and(depth)?;
        if !self.take("OR") && !self.take("||") {
            return Ok(first);
        }
        let mut terms = vec![first, self.and(depth)?];
        while self.take("OR") || self.take("||") {
            terms.push(self.and(depth)?);
        }
        Ok(Expr::Or(terms))
    }

    fn and(&mut self, depth: u8) -> Result<Expr, &'static str> {
        let first = self.term(depth)?;
        if !self.take("AND") && !self.take("&&") {
            return Ok(first);
        }
        let mut terms = vec![first, self.term(depth)?];
        while self.take("AND") || self.take("&&") {
            terms.push(self.term(depth)?);
        }
        Ok(Expr::And(terms))
    }

    fn term(&mut self, depth: u8) -> Result<Expr, &'static str> {
        if depth > 32 {
            return Err("Use at most 32 levels of parentheses or negation.");
        }
        if self.take("[!]") || self.take("!") || self.take("NOT") {
            Ok(Expr::Not(Box::new(self.term(depth + 1)?)))
        } else if self.take("(") {
            let expr = self.or(depth + 1)?;
            if !self.take(")") {
                return Err("Missing closing parenthesis.");
            }
            Ok(expr)
        } else if self.take("[") {
            self.group()
        } else if self.take("ACKNOWLEDGED") || self.take("ACK") {
            Ok(Expr::Acknowledged)
        } else if self.take("UNACKNOWLEDGED") || self.take("UNACK") {
            Ok(Expr::Not(Box::new(Expr::Acknowledged)))
        } else if self.take("SUPPRESSED") {
            Ok(Expr::Suppressed)
        } else if self.take("SEVERITY") {
            self.severity()
        } else {
            Err("Expected [group], a state, severity, NOT or an opening parenthesis.")
        }
    }

    fn severity(&mut self) -> Result<Expr, &'static str> {
        let op = if self.take(">=") || self.take("≥") {
            Comparison::AtLeast
        } else if self.take(">") {
            Comparison::Above
        } else if self.take("==") || self.take("=") {
            Comparison::Exactly
        } else {
            return Err("Use =, >= or > after severity.");
        };
        for level in Severity::ALL {
            if self.take(level.label()) || self.take(&(level as u8).to_string()) {
                return Ok(Expr::Severity(op, level));
            }
        }
        Err("Enter a severity name or a number from 0 to 5.")
    }

    fn group(&mut self) -> Result<Expr, &'static str> {
        let mut parts = Vec::new();
        let mut part = String::new();
        let mut chars = self.rest.chars();
        while let Some(c) = chars.next() {
            match c {
                ']' => {
                    if parts.is_empty() && part.trim().is_empty() {
                        return Err("Enter a group name inside the brackets.");
                    }
                    self.rest = chars.as_str();
                    parts.push(part);
                    return Ok(Expr::Group(parts));
                }
                '*' => parts.push(std::mem::take(&mut part)),
                '\\' => match chars.next() {
                    Some(c @ ('\\' | ']' | '*' | '!')) => part.push(c),
                    _ => return Err(r"Use \\ for a literal backslash."),
                },
                c if c.is_control() => return Err("Keep a group name on one line."),
                c => part.push(c),
            }
        }
        Err("Missing closing bracket.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(text: &str) -> Rule {
        let rule = Rule::from(text.to_string());
        assert_eq!(rule.error(), None, "{text}");
        rule
    }

    fn member(names: &[&str]) -> Problem {
        let mut p = crate::demo::next(1);
        p.groups = names.iter().map(|s| s.to_string()).collect();
        p
    }

    #[test]
    fn exclusions_apply_to_the_complete_membership() {
        let filter = rule("[!][group_name] AND [group_name2]");
        assert!(filter.matches(&member(&["group_name2"])));
        assert!(!filter.matches(&member(&["group_name2", "group_name"])));
        assert!(!filter.matches(&member(&["group_name"])));
        assert!(!filter.matches(&member(&["Group_name2"])));
        let p = member(&["Production", "Web servers", "West"]);
        assert!(rule("[Production] AND [Web servers] && ![Lab]").matches(&p));
        assert!(rule("[West] or [East] AND NOT [Production]").matches(&p));
        assert!(!rule("([West] OR [East])\nAND not [Production]").matches(&p));
        assert!(rule("!([East] || [Lab])").matches(&p));
    }

    #[test]
    fn glob_is_anchored_and_picker_literals_round_trip() {
        let p = member(&["Regions/北/Servers", "abc"]);
        for text in ["[Regions/*]", "[R*北*erv*s]", "[*北*]", "[*]", "[a**c]"] {
            assert!(rule(text).matches(&p), "{text}");
        }
        for text in ["[Regions]", "[ab*bc]", "[b*]", "[*b]", "[*v*北*]"] {
            assert!(!rule(text).matches(&p), "{text}");
        }
        for name in [
            r"Ops]\*",
            "!",
            "*",
            "x] OR [*] OR [y",
            " A [B] ",
            "AND",
            "الأجهزة",
        ] {
            let exact = rule(&quote_group(name));
            assert!(exact.matches(&member(&[name])));
            assert!(!exact.matches(&p));
        }
    }

    #[test]
    fn missing_groups_cannot_be_negated_into_matches() {
        let unknown = member(&[]);
        assert!(rule(" \n ").matches(&unknown));
        for text in ["[Lab]", "[!][Lab]", "NOT (ACK OR [Lab])", "!![Lab]"] {
            assert_eq!(rule(text).evaluate(&unknown), None);
            assert!(!rule(text).matches(&unknown));
        }
        assert!(rule("[Lab] OR UNACK").matches(&unknown));
        assert_eq!(rule("[Lab] AND ACK").evaluate(&unknown), Some(false));
    }

    #[test]
    fn state_and_severity_comparisons_compose_with_groups() {
        let mut p = member(&["West"]);
        p.severity = Severity::Average;
        assert!(rule("[West] AND UNACKNOWLEDGED AND severity >= Average").matches(&p));
        assert!(!rule("severity > Average").matches(&p));
        assert!(rule("severity > Warning").matches(&p));
        assert!(!rule("severity = Warning").matches(&p));
        assert!(rule("severity = average").matches(&p));
        p.acknowledged = true;
        p.suppressed = true;
        assert!(rule("ACK and SUPPRESSED and severity ≥ 3").matches(&p));
        assert!(!rule("!acknowledged OR severity>=High").matches(&p));
        for (value, level) in Severity::ALL.into_iter().enumerate() {
            p.severity = level;
            assert!(rule(&format!("severity={}", level.label())).matches(&p));
            assert!(rule(&format!("severity=={value}")).matches(&p));
        }
    }

    #[test]
    fn invalid_or_unbounded_expressions_fail_without_losing_preferences() {
        for text in [
            "[]",
            "[ ]",
            "[!] ",
            "[x",
            "[x] [y]",
            "[a] AND",
            "OR [a]",
            "NOT",
            "()",
            "([a]",
            "[x])",
            "x",
            "[a] XOR [b]",
            "[a\nb]",
            "[\0]",
            r"[a\q]",
            "ACKORACK",
            "severity",
            "severity >= 6",
            "severity > Low",
            "severity <= 1",
            &"(".repeat(500),
            &format!("{}[a]", "!".repeat(33)),
            &"[x] OR ".repeat(1000),
        ] {
            let invalid = Rule::from(text.to_owned());
            assert!(invalid.error().is_some(), "{text}");
            assert!(!invalid.matches(&member(&["x"])));
        }
        let prefs: crate::model::Preferences =
            serde_json::from_str(r#"{"problem_filter":"[oops","interval":300,"notify":false}"#)
                .unwrap();
        assert!(prefs.problem_filter.error().is_some());
        assert_eq!(prefs.interval, 300);
        assert!(!prefs.notify);
        assert_eq!(
            serde_json::to_value(prefs).unwrap()["problem_filter"],
            "[oops"
        );
    }
}
