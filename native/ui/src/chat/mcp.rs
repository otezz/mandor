//! What is being done to a session's MCP servers: calls that take a while, and signing in.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use super::info::Server;

/// Stands for all of claude.ai's connectors; a server's name is never empty.
pub const CONNECTORS: &str = "";

/// What signing in to a server waits for.
#[derive(Clone, Debug, PartialEq)]
pub struct Login {
    pub server: String,
    pub url: String,
    /// The browser may end on an address that claude has to be given.
    pub takes_address: bool,
}

/// One call per server at a time, by the request that claude answers.
#[derive(Default)]
pub struct Work {
    running: BTreeMap<String, Option<String>>,
    /// Answers that came before the request's name did.
    early: HashMap<String, Value>,
    pub login: Option<Login>,
}

impl Work {
    pub fn busy(&self, server: &str) -> bool {
        self.running.contains_key(server)
    }

    pub fn begin(&mut self, server: &str) {
        self.running.insert(server.to_owned(), None);
    }

    /// The call is on its way as `request`, or never went out. Whether it is over already.
    pub fn sent(&mut self, server: &str, request: Option<String>) -> bool {
        let Some(request) = request else {
            self.running.remove(server);
            return true;
        };
        if let Some(answer) = self.early.remove(&request) {
            self.finish(server, &answer);
            return true;
        }
        if let Some(waits) = self.running.get_mut(server) {
            *waits = Some(request);
        }
        false
    }

    /// Whether the answer was to one of these calls.
    pub fn answered(&mut self, request: &str, answer: &Value) -> bool {
        let is = |waits: &Option<String>| waits.as_deref() == Some(request);
        let found = self.running.iter().find(|(_, waits)| is(waits));
        if let Some(server) = found.map(|(server, _)| server.clone()) {
            self.finish(&server, answer);
            return true;
        }
        if self.running.values().any(Option::is_none) {
            self.early.insert(request.to_owned(), answer.clone());
        }
        false
    }

    fn finish(&mut self, server: &str, answer: &Value) {
        self.running.remove(server);
        if self.running.is_empty() {
            self.early.clear();
        }
        let body = &answer["response"];
        let web = |url: &&str| url.starts_with("https://") || url.starts_with("http://");
        if let Some(url) = body["authUrl"].as_str().filter(web) {
            self.login = Some(Login {
                server: server.to_owned(),
                url: url.to_owned(),
                takes_address: body["callbackExpected"] == true,
            });
        } else if answer["subtype"] == "success" {
            self.login.take_if(|l| l.server == server);
        }
    }

    /// The server that has been signed in to by now.
    pub fn signed_in(&mut self, servers: &[Server]) -> Option<String> {
        let connected = |l: &mut Login| {
            let mut of = servers.iter().filter(|s| s.name == l.server);
            of.any(|s| s.status == "connected")
        };
        self.login.take_if(connected).map(|l| l.server)
    }
}

/// How the servers with one status are headed, in the order they are shown.
const STATES: [(&str, &str); 5] = [
    ("failed", "Failed"),
    ("needs-auth", "Needs login"),
    ("pending", "Connecting"),
    ("connected", "Connected"),
    ("disabled", "Disabled"),
];

/// Servers with `query` in their name, by status.
pub fn by_status<'a>(servers: &'a [Server], query: &str) -> Vec<(&'a str, Vec<&'a Server>)> {
    let query = query.trim().to_lowercase();
    let mut found: Vec<(&str, Vec<&Server>)> = STATES.map(|(_, label)| (label, vec![])).into();
    for s in servers {
        if !s.name.to_lowercase().contains(&query) {
            continue;
        }
        let known = STATES.iter().find(|(status, _)| *status == s.status);
        let label = known.map_or(s.status.as_str(), |(_, label)| label);
        match found.iter_mut().find(|(l, _)| *l == label) {
            Some((_, group)) => group.push(s),
            None => found.push((label, vec![s])),
        }
    }
    found.retain(|(_, group)| !group.is_empty());
    found
}

pub fn summary(servers: &[Server]) -> String {
    let connected = servers.iter().filter(|s| s.status == "connected").count();
    let failed = servers.iter().filter(|s| s.status == "failed").count();
    match (servers.len(), failed) {
        (0, _) => "None".into(),
        (all, 0) => format!("{connected} of {all} connected"),
        (all, _) => format!("{connected} of {all} connected, {failed} failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn server(name: &str, status: &str) -> Server {
        Server {
            name: name.into(),
            status: status.into(),
            ..Server::default()
        }
    }

    #[test]
    fn an_answer_ends_its_own_call() {
        let mut w = Work::default();
        w.begin("a");
        w.begin("b");
        assert!(!w.sent("a", Some("1".into())));
        assert!(!w.sent("b", Some("2".into())));
        assert!(!w.answered("9", &json!({"subtype": "success"})));
        assert!(w.answered("1", &json!({"subtype": "success"})));
        assert!(!w.busy("a") && w.busy("b"));
        assert!(w.sent("b", None), "it never went out");
        assert!(!w.busy("b"));
    }

    #[test]
    fn an_answer_can_come_before_the_request_has_a_name() {
        let mut w = Work::default();
        w.begin("a");
        assert!(!w.answered("1", &json!({"subtype": "success"})));
        assert!(w.sent("a", Some("1".into())));
        assert!(!w.busy("a"));
    }

    #[test]
    fn signing_in_waits_until_the_server_is_connected() {
        let mut w = Work::default();
        w.begin("a");
        w.sent("a", Some("1".into()));
        let answer = json!({"subtype": "success",
            "response": {"authUrl": "https://example.com/in", "callbackExpected": true}});
        w.answered("1", &answer);
        assert!(w.login.as_ref().is_some_and(|l| l.takes_address));
        assert_eq!(w.signed_in(&[server("a", "needs-auth")]), None);
        assert_eq!(w.signed_in(&[server("a", "connected")]), Some("a".into()));
        assert_eq!(w.login, None);
    }

    #[test]
    fn only_web_pages_are_opened() {
        let mut w = Work::default();
        w.begin("a");
        w.sent("a", Some("1".into()));
        w.answered("1", &json!({"response": {"authUrl": "file:///etc/passwd"}}));
        assert_eq!(w.login, None);
    }

    #[test]
    fn servers_are_listed_with_trouble_first() {
        let all = [
            server("mail", "connected"),
            server("maps", "failed"),
            server("notes", "odd"),
        ];
        let labels = |q| -> Vec<_> { by_status(&all, q).iter().map(|(l, _)| *l).collect() };
        assert_eq!(labels(""), ["Failed", "Connected", "odd"]);
        assert_eq!(labels("MA"), ["Failed", "Connected"]);
        assert_eq!(summary(&all), "1 of 3 connected, 1 failed");
    }
}
