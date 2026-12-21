// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

//! Read-only Zabbix JSON-RPC. Keep authentication, remote text and URL construction
//! out of both the desktop action interface and the user-facing error messages.
use crate::model::{Problem, Severity};
use reqwest::blocking::{Client, RequestBuilder, Response};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    io::Read,
    sync::Arc,
    time::Duration,
};
use thiserror::Error;
use url::{Host, Url};
use zeroize::Zeroizing;

const MAX_RESPONSE: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server(Url);

impl Server {
    pub fn parse(input: &str) -> Result<Self, Error> {
        let input = input.trim();
        if input.contains(['\\', '\r', '\n', '\t']) || !input.contains("://") {
            return Err(Error::Url);
        }
        let mut base = Url::parse(input).map_err(|_| Error::Url)?;
        if !matches!(base.scheme(), "https" | "http")
            || base.host().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
        {
            return Err(Error::Url);
        }
        // Accept a frontend URL copied from the browser without retaining its query.
        let path = base.path().trim_end_matches('/');
        let directory = match path.rsplit_once('/') {
            Some((parent, "api_jsonrpc.php" | "zabbix.php" | "index.php" | "tr_events.php")) => {
                parent
            }
            _ if base.query().is_some() || base.fragment().is_some() => return Err(Error::Url),
            _ => path,
        };
        let normalized = format!("{directory}/");
        base.set_path(&normalized);
        base.set_query(None);
        base.set_fragment(None);
        Ok(Self(base))
    }

    pub fn requires_consent(&self) -> bool {
        self.0.scheme() == "http"
            && !match self.0.host() {
                Some(Host::Domain("localhost")) => true,
                Some(Host::Ipv4(ip)) => ip.is_loopback(),
                Some(Host::Ipv6(ip)) => ip.is_loopback(),
                _ => false,
            }
    }

    pub fn url(&self) -> &str {
        self.0.as_str()
    }

    pub fn title(&self) -> &str {
        self.url()
            .split_once("://")
            .unwrap()
            .1
            .trim_end_matches('/')
    }

    fn endpoint(&self) -> Url {
        self.0.join("api_jsonrpc.php").expect("validated HTTP URL")
    }

    pub fn problems_url(&self) -> Url {
        self.0
            .join("zabbix.php?action=problem.view")
            .expect("validated HTTP URL")
    }

    pub fn event_url(&self, problem: &Problem) -> Url {
        self.0
            .join(&format!(
                "tr_events.php?triggerid={}&eventid={}",
                problem.trigger, problem.event
            ))
            .expect("event IDs are unsigned integers")
    }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("Enter an HTTP or HTTPS server URL without a username or password.")]
    Url,
    #[error("Enter a valid API token without spaces.")]
    Token,
    #[error("The server took too long to respond. Check your connection and try again.")]
    Timeout,
    #[error("Could not connect. Check the address, network and TLS certificate.")]
    Connection,
    #[error("The server redirected the request. Enter the final Zabbix URL.")]
    Redirect,
    #[error("The server returned HTTP {0}. Check the Zabbix URL and access permissions.")]
    Http(u16),
    #[error("The server did not return a valid Zabbix response. Check the frontend URL.")]
    Protocol,
    #[error("Zabbix rejected the request. Check the API token and its permissions.")]
    Access,
    #[error("Zabbix 6.0 or later is required.")]
    Version,
    #[error("The server response exceeds 16 MiB. Limit the token’s host access.")]
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ApiVersion {
    V60,
    V62,
    V64OrLater,
}

impl ApiVersion {
    fn detect(version: &str) -> Result<Self, Error> {
        let mut parts = version.split('.');
        let mut number = || {
            parts
                .next()
                .and_then(|s| s.parse::<u32>().ok())
                .ok_or(Error::Protocol)
        };
        match (number()?, number()?) {
            (0..=5, _) => Err(Error::Version),
            (6, 0..=1) => Ok(Self::V60),
            (6, 2..=3) => Ok(Self::V62),
            _ => Ok(Self::V64OrLater),
        }
    }
}

pub type Secret = Zeroizing<String>;

pub fn validate_token(token: &str) -> Result<(), Error> {
    if token.is_empty() || token.len() > 1024 || !token.bytes().all(|c| c.is_ascii_graphic()) {
        Err(Error::Token)
    } else {
        Ok(())
    }
}

/// A session never changes its destination, even if the server returns a redirect.
pub struct Session {
    client: Client,
    server: Server,
    token: Secret,
    version: Option<ApiVersion>,
}

impl Session {
    pub fn new(server: Server, token: Secret) -> Result<Self, Error> {
        validate_token(&token)?;
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(6))
            .timeout(Duration::from_secs(18))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("Zubbix/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| Error::Connection)?;
        Ok(Self {
            client,
            server,
            token,
            version: None,
        })
    }

    fn call(
        &self,
        send: &impl Fn(RequestBuilder) -> reqwest::Result<Response>,
        method: &str,
        params: Value,
    ) -> Result<Value, Error> {
        let mut body = json!({"jsonrpc":"2.0", "method":method, "params":params, "id":1});
        let mut request = self.client.post(self.server.endpoint());
        match self.version {
            Some(ApiVersion::V60 | ApiVersion::V62) => body["auth"] = json!(self.token.as_str()),
            Some(ApiVersion::V64OrLater) => request = request.bearer_auth(self.token.as_str()),
            None => debug_assert_eq!(method, "apiinfo.version"),
        }
        let response = send(request.json(&body)).map_err(|err| {
            if err.is_timeout() {
                Error::Timeout
            } else {
                Error::Connection
            }
        })?;
        match response.status().as_u16() {
            200..=299 => (),
            300..=399 => return Err(Error::Redirect),
            401 | 403 => return Err(Error::Access),
            status => return Err(Error::Http(status)),
        }
        let mut bytes = Vec::new();
        response
            .take(MAX_RESPONSE + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::Connection)?;
        if bytes.len() as u64 > MAX_RESPONSE {
            return Err(Error::Size);
        }
        let mut rpc: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Protocol)?;
        // A proxy, PHP error or the RPC error data can echo a credential. Never log it.
        if rpc["jsonrpc"] != "2.0" {
            return Err(Error::Protocol);
        }
        if rpc.get("error").is_some() {
            return Err(Error::Access);
        }
        if rpc["id"] != 1 || rpc["result"].is_null() {
            return Err(Error::Protocol);
        }
        Ok(rpc["result"].take())
    }

    pub fn poll(&mut self) -> Result<Vec<Problem>, Error> {
        self.poll_with(RequestBuilder::send)
    }

    /// Suggestions for the editor only. Polling never requires hostgroup.get.
    pub fn host_groups(&self) -> Result<Vec<String>, Error> {
        self.host_groups_with(RequestBuilder::send)
    }

    fn host_groups_with(
        &self,
        send: impl Fn(RequestBuilder) -> reqwest::Result<Response>,
    ) -> Result<Vec<String>, Error> {
        if self.version.is_none() {
            return Err(Error::Access);
        }
        let rows = self.call(&send, "hostgroup.get", json!({"output":["name"]}))?;
        group_names(&rows).ok_or(Error::Protocol)
    }

    fn poll_with(
        &mut self,
        send: impl Fn(RequestBuilder) -> reqwest::Result<Response>,
    ) -> Result<Vec<Problem>, Error> {
        if self.version.is_none() {
            let version = self.call(&send, "apiinfo.version", json!([]))?;
            self.version = Some(ApiVersion::detect(
                version.as_str().ok_or(Error::Protocol)?,
            )?);
        }
        let result = self.call(&send, "problem.get", json!({
            "source":0, "object":0, "recent":false,
            "output":["eventid","objectid","clock","name","severity","acknowledged","suppressed","r_eventid"]
        }));
        if matches!(result, Err(Error::Access)) {
            // Also recover after a Zabbix upgrade changes the accepted auth scheme.
            self.version = None;
        }
        let mut problems = parse_problems(&result?)?;
        if !problems.is_empty() {
            // problem.get can still return unresolved events after a host is disabled.
            // Ask Zabbix which triggers are monitored in the same batch as host names.
            let ids: BTreeSet<_> = problems.iter().map(|p| p.trigger.to_string()).collect();
            let selector = if self.version == Some(ApiVersion::V60) {
                "selectGroups"
            } else {
                "selectHostGroups"
            };
            match self.call(
                &send,
                "trigger.get",
                json!({
                    "triggerids":ids, "monitored":true,
                    "output":["triggerid"], "selectHosts":["name","host"],
                    (selector):["name"]
                }),
            ) {
                Ok(result) => retain_monitored(&mut problems, ids, &result)?,
                // Restricted accounts can still read problems by trigger ID.
                Err(Error::Access) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(problems)
    }
}

fn number(value: &Value) -> Result<u64, Error> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .ok_or(Error::Protocol)
}

fn flag(value: &Value) -> Result<bool, Error> {
    match number(value)? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(Error::Protocol),
    }
}

fn single_line(text: &str) -> String {
    // No NULs or multi-line content in GTK properties, shell notifications or menus.
    text.replace(char::is_control, " ")
        .trim()
        .chars()
        .take(2048)
        .collect()
}

fn parse_problems(result: &Value) -> Result<Vec<Problem>, Error> {
    let mut seen = HashSet::new();
    let mut problems = Vec::new();
    for row in result.as_array().ok_or(Error::Protocol)? {
        // An unresolved problem can have a null or zero recovery ID.
        if let Some(id) = row.get("r_eventid").filter(|id| !id.is_null())
            && number(id)? != 0
        {
            continue;
        }
        let event = number(&row["eventid"])?;
        let trigger = number(&row["objectid"])?;
        let name = single_line(row["name"].as_str().ok_or(Error::Protocol)?);
        if event == 0 || trigger == 0 || name.is_empty() || !seen.insert(event) {
            return Err(Error::Protocol);
        }
        let severity = usize::try_from(number(&row["severity"])?).map_err(|_| Error::Protocol)?;
        problems.push(Problem {
            event,
            trigger,
            name,
            severity: *Severity::ALL.get(severity).ok_or(Error::Protocol)?,
            started: number(&row["clock"])?,
            acknowledged: flag(&row["acknowledged"])?,
            suppressed: flag(&row["suppressed"])?,
            hosts: String::new(),
            groups: Arc::default(),
        });
    }
    Ok(problems)
}

// An incomplete list could make an exclusion incorrectly succeed. Preserve
// exact names for matching and treat the entire membership as unknown if any
// entry is unusable. Never put control characters in GTK properties.
fn group_names(value: &Value) -> Option<Vec<String>> {
    let names = value
        .as_array()?
        .iter()
        .map(|row| {
            row["name"].as_str().filter(|name| {
                !name.trim().is_empty()
                    && !name.contains(char::is_control)
                    && name.chars().count() <= 2048
            })
        })
        .collect::<Option<BTreeSet<_>>>()?;
    Some(names.into_iter().map(String::from).collect())
}

fn retain_monitored(
    problems: &mut Vec<Problem>,
    mut requested: BTreeSet<String>,
    result: &Value,
) -> Result<(), Error> {
    let mut names = HashMap::new();
    for trigger in result.as_array().ok_or(Error::Protocol)? {
        let id = number(&trigger["triggerid"])?;
        // A duplicate or unrelated ID makes the filtered snapshot unreliable.
        if !requested.remove(&id.to_string()) {
            return Err(Error::Protocol);
        }
        let values: BTreeSet<_> = trigger["hosts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|h| {
                h["name"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| h["host"].as_str())
            })
            .map(single_line)
            .filter(|s| !s.is_empty())
            .collect();
        let text = values.into_iter().collect::<Vec<_>>().join(", ");
        let groups: Arc<[String]> = trigger
            .get("hostgroups")
            .or_else(|| trigger.get("groups"))
            .and_then(group_names)
            .unwrap_or_default()
            .into();
        names.insert(id, (single_line(&text), groups));
    }
    problems.retain_mut(|p| {
        let Some((hosts, groups)) = names.get(&p.trigger) else {
            return false;
        };
        p.hosts.clone_from(hosts);
        p.groups.clone_from(groups);
        true
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn row() -> Value {
        json!({"eventid":"9007199254740993","objectid":"43","name":"CPU\n<hot>\0",
            "clock":1638316800,"severity":"5","suppressed":"0","acknowledged":1,"r_eventid":"0"})
    }

    #[test]
    fn normalized_urls_preserve_subpaths_and_only_use_event_ids() {
        for suffix in [
            "",
            "/",
            "/api_jsonrpc.php",
            "/index.php/",
            "/zabbix.php?action=problem.view#test",
        ] {
            let addr = Server::parse(&format!("https://EXAMPLE.test:8443/ops%20team/mon{suffix}"))
                .unwrap();
            assert_eq!(addr.title(), "example.test:8443/ops%20team/mon");
            assert_eq!(
                addr.endpoint().as_str(),
                "https://example.test:8443/ops%20team/mon/api_jsonrpc.php"
            );
            assert_eq!(
                addr.problems_url().as_str(),
                "https://example.test:8443/ops%20team/mon/zabbix.php?action=problem.view"
            );
            let problem = parse_problems(&json!([row()])).unwrap().remove(0);
            assert_eq!(
                addr.event_url(&problem).as_str(),
                "https://example.test:8443/ops%20team/mon/tr_events.php?triggerid=43&eventid=9007199254740993"
            );
        }
    }

    #[test]
    fn rejects_credentials_unsupported_schemes_and_insecure_defaults() {
        for url in [
            "",
            "example.org",
            "file:///etc/passwd",
            "ftp://a",
            "https://u:p@site/",
            "https://site/?token=secret",
            "https://site/#fragment",
            "https://site/\npath",
        ] {
            assert!(Server::parse(url).is_err(), "{url}");
        }
        for url in [
            "http://localhost:8000",
            "http://127.0.0.1",
            "http://[::1]",
            "https://a",
        ] {
            assert!(!Server::parse(url).unwrap().requires_consent());
        }
        assert!(
            Server::parse("http://localhost.example")
                .unwrap()
                .requires_consent()
        );
        for token in ["", "a b", "a\r\nheader"] {
            assert!(validate_token(token).is_err());
        }
    }

    #[test]
    fn rejects_incomplete_or_duplicate_rows_and_excludes_recoveries() {
        let mut bad = row();
        bad["severity"] = json!(-1);
        assert!(parse_problems(&json!([row(), bad])).is_err());
        assert!(parse_problems(&json!([row(), row()])).is_err());
        let mut resolved = row();
        resolved["r_eventid"] = json!(55);
        let mut active = row();
        active["r_eventid"] = Value::Null;
        let problems = parse_problems(&json!([resolved, active])).unwrap();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].name, "CPU <hot>");
        assert!(problems[0].acknowledged);
        assert!(!problems[0].suppressed);
    }

    fn session() -> Session {
        let server = Server::parse("https://monitor.example.org/mon").unwrap();
        Session::new(server, Secret::new("test-token".into())).unwrap()
    }

    fn reply(body: Value) -> reqwest::Result<Response> {
        Ok(http::Response::new(body.to_string()).into())
    }

    #[test]
    fn rpc_uses_version_appropriate_auth_and_batches_host_lookups() {
        for version in ["6.0.41", "6.2.9", "6.4.0", "7.0.0", "7.4.5", "8.0.0"] {
            let mut client = session();
            let calls = Cell::new(0);
            for _ in 0..2 {
                let problems = client.poll_with(|builder| {
                    let i = calls.get();
                    calls.set(i + 1);
                    let method = ["apiinfo.version","problem.get","trigger.get","problem.get","trigger.get"][i];
                    let request = builder.build().unwrap();
                    assert_eq!(request.url().path(), "/mon/api_jsonrpc.php");
                    let body: Value = serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
                    assert_eq!(body["method"], method);
                    let auth = request.headers().get("Authorization");
                    if method == "apiinfo.version" {
                        assert!(auth.is_none() && body.get("auth").is_none());
                    } else if version.starts_with("6.0") || version.starts_with("6.2") {
                        assert!(auth.is_none());
                        assert_eq!(body["auth"], "test-token");
                    } else {
                        assert!(body.get("auth").is_none());
                        assert_eq!(auth.unwrap(),"Bearer test-token");
                    }
                    let result = match method {
                        "apiinfo.version" => json!(version),
                        "problem.get" => {
                            assert_eq!(body["params"]["recent"],false);
                            let mut second = row();
                            second["eventid"] = json!("2");
                            json!([row(),second])
                        },
                        _ => {
                            assert_eq!(body["params"]["triggerids"],json!(["43"]));
                            assert_eq!(body["params"]["monitored"],true);
                            let legacy = version.starts_with("6.0");
                            let (select, other, groups) = if legacy {
                                ("selectGroups", "selectHostGroups", "groups")
                            } else {
                                ("selectHostGroups", "selectGroups", "hostgroups")
                            };
                            assert_eq!(body["params"][select], json!(["name"]));
                            assert!(body["params"].get(other).is_none());
                            json!([{"triggerid":43,"hosts":[{"name":"beta"},{"name":"","host":"alpha"}],
                                (groups):[{"name":"Web"},{"name":"Europe/West"},{"name":"Web"}]}])
                        },
                    };
                    reply(json!({"jsonrpc":"2.0","result":result,"id":1}))
                }).unwrap();
                assert_eq!(problems.len(), 2);
                assert!(problems.iter().all(|p| p.hosts == "alpha, beta"));
                assert!(problems.iter().all(|p| *p.groups == ["Europe/West", "Web"]));
                assert!(Arc::ptr_eq(&problems[0].groups, &problems[1].groups));
            }
            assert_eq!(calls.get(), 5);
        }
    }

    #[test]
    fn editor_suggestions_use_the_authenticated_session_but_are_optional() {
        let mut client = session();
        assert!(matches!(
            client.host_groups_with(|_| panic!("unauthenticated request")),
            Err(Error::Access)
        ));
        client.version = Some(ApiVersion::V64OrLater);
        let groups = client
            .host_groups_with(|builder| {
                let request = builder.build().unwrap();
                let body: Value =
                    serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
                assert_eq!(request.headers()["Authorization"], "Bearer test-token");
                assert_eq!(body["method"], "hostgroup.get");
                assert_eq!(body["params"], json!({"output":["name"]}));
                reply(json!({"jsonrpc":"2.0","id":1,"result":[
                {"name":"West"},{"name":"East"},{"name":"West"}]}))
            })
            .unwrap();
        assert_eq!(groups, ["East", "West"]);
        let denied = client
            .host_groups_with(|_| reply(json!({"jsonrpc":"2.0","id":1,"error":{"code":-32602}})));
        assert!(matches!(denied, Err(Error::Access)));
        assert_eq!(client.version, Some(ApiVersion::V64OrLater));
    }

    #[test]
    fn poll_drops_unresolved_problems_when_hosts_are_disabled() {
        let mut client = session();
        client.version = Some(ApiVersion::V64OrLater);
        let mut other = row();
        other["eventid"] = json!("2");
        other["objectid"] = json!("44");
        let mut poll = |triggers: Value| {
            client.poll_with(|builder| {
                let request = builder.build().unwrap();
                let body: Value =
                    serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
                let result = match body["method"].as_str().unwrap() {
                    "problem.get" => json!([row(), other]),
                    "trigger.get" => {
                        assert_eq!(body["params"]["triggerids"], json!(["43", "44"]));
                        assert_eq!(body["params"]["monitored"], true);
                        triggers.clone()
                    }
                    _ => panic!("unexpected API method"),
                };
                reply(json!({"jsonrpc":"2.0","id":1,"result":result}))
            })
        };

        // problem.get keeps returning both events even as their hosts are disabled.
        let problems = poll(json!([{"triggerid":"44","hosts":[{"name":"online"}]}])).unwrap();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].event, 2);
        assert_eq!(problems[0].hosts, "online");
        assert!(poll(json!([])).unwrap().is_empty());
    }

    #[test]
    fn rpc_errors_are_redacted_and_redirects_are_refused() {
        let mut client = session();
        let redirected = client.poll_with(|_| {
            Ok(http::Response::builder()
                .status(307)
                .header("Location", "/bad")
                .body(String::new())
                .unwrap()
                .into())
        });
        assert!(matches!(redirected, Err(Error::Redirect)));
        let error = client
            .poll_with(|_| reply(json!({"jsonrpc":"2.0","error":{"data":"test-token"},"id":1})))
            .unwrap_err();
        assert!(matches!(error, Error::Access));
        assert!(!format!("{error:?} {error}").contains("test-token"));
    }

    fn poll_with_trigger_reply(
        trigger_reply: impl Fn() -> reqwest::Result<Response>,
    ) -> Result<Vec<Problem>, Error> {
        session().poll_with(|builder| {
            let request = builder.build().unwrap();
            let body: Value =
                serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
            match body["method"].as_str().unwrap() {
                "apiinfo.version" => reply(json!({"jsonrpc":"2.0","id":1,"result":"7.0.1"})),
                "problem.get" => reply(json!({"jsonrpc":"2.0","id":1,"result":[row()]})),
                "trigger.get" => trigger_reply(),
                _ => panic!("unexpected API method"),
            }
        })
    }

    #[test]
    fn restricted_trigger_access_preserves_problem_data() {
        let problems = poll_with_trigger_reply(|| {
            reply(json!({"jsonrpc":"2.0","id":1,"error":{"code":-32602}}))
        })
        .unwrap();
        assert_eq!(problems, parse_problems(&json!([row()])).unwrap());
        assert!(problems[0].hosts.is_empty());
    }

    #[test]
    fn monitored_triggers_without_host_names_keep_their_problems() {
        let problems = poll_with_trigger_reply(|| {
            reply(json!({"jsonrpc":"2.0","id":1,"result":[{"triggerid":"43"}]}))
        })
        .unwrap();
        assert_eq!(problems, parse_problems(&json!([row()])).unwrap());
    }

    #[test]
    fn absent_or_incomplete_groups_never_produce_partial_exclusion_matches() {
        let rule = crate::rule::Rule::from("[!][Lab]".to_string());
        for groups in [
            json!([]),
            json!(null),
            json!({}),
            json!([{"name":"OK"},{}]),
            json!([{"name":"OK"},{"name":"bad\nname"}]),
            json!([{"name":""}]),
        ] {
            let problems = poll_with_trigger_reply(|| {
                reply(json!({
                    "jsonrpc":"2.0","id":1,"result":[{"triggerid":"43",
                        "hosts":[{"name":"online"}],"hostgroups":groups}]
                }))
            })
            .unwrap();
            assert_eq!(problems[0].hosts, "online");
            assert!(problems[0].groups.is_empty());
            assert!(!rule.matches(&problems[0]));
        }
    }

    #[test]
    fn failed_or_malformed_trigger_lookups_do_not_replace_the_snapshot() {
        for result in [
            json!({}),
            json!([{}]),
            json!([{"triggerid":"99"}]),
            json!([{"triggerid":43},{"triggerid":"43"}]),
        ] {
            let poll =
                poll_with_trigger_reply(|| reply(json!({"jsonrpc":"2.0","id":1,"result":result})));
            assert!(matches!(poll, Err(Error::Protocol)));
        }
        let unavailable = poll_with_trigger_reply(|| {
            Ok(http::Response::builder()
                .status(503)
                .body(String::new())
                .unwrap()
                .into())
        });
        assert!(matches!(unavailable, Err(Error::Http(503))));
    }

    #[test]
    fn failed_problem_auth_rechecks_version_on_next_poll() {
        let mut client = session();
        client.version = Some(ApiVersion::V60);
        let rejected =
            client.poll_with(|_| reply(json!({"jsonrpc":"2.0","id":1,"error":{"code":-32602}})));
        assert!(matches!(rejected, Err(Error::Access)));
        let result = client
            .poll_with(|builder| {
                let request = builder.build().unwrap();
                let body: Value =
                    serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
                let result = match body["method"].as_str().unwrap() {
                    "apiinfo.version" => {
                        assert!(
                            !request.headers().contains_key("Authorization")
                                && body.get("auth").is_none()
                        );
                        json!("7.4.0")
                    }
                    "problem.get" => {
                        assert_eq!(request.headers()["Authorization"], "Bearer test-token");
                        json!([])
                    }
                    _ => panic!("unexpected API method"),
                };
                reply(json!({"jsonrpc":"2.0","id":1,"result":result}))
            })
            .unwrap();
        assert!(result.is_empty());
        assert_eq!(client.version, Some(ApiVersion::V64OrLater));
    }

    #[test]
    fn mismatched_rpc_ids_invalid_json_and_oversized_snapshots_fail_closed() {
        let mut client = session();
        client.version = Some(ApiVersion::V64OrLater);
        let mismatch = client.poll_with(|_| reply(json!({"jsonrpc":"2.0","id":9,"result":[]})));
        assert!(matches!(mismatch, Err(Error::Protocol)));
        let invalid = client.poll_with(|_| Ok(http::Response::new("<html>Sign in</html>").into()));
        assert!(matches!(invalid, Err(Error::Protocol)));
        let oversized = client
            .poll_with(|_| Ok(http::Response::new(vec![b' '; MAX_RESPONSE as usize + 1]).into()));
        assert!(matches!(oversized, Err(Error::Size)));
    }
}
