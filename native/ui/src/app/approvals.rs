//! What sessions ask the user to approve, wherever it is answered first.

use serde::Deserialize;
use serde_json::{Value, json};

use super::{App, Msg};
use crate::sessions::Place;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Approval {
    /// The computer that asks, if not the one this window is of. Each counts its own ids.
    #[serde(skip)]
    pub machine: Option<String>,
    /// Which of all that this window ever heard of.
    #[serde(skip)]
    pub number: u64,
    pub id: u64,
    pub title: String,
    pub text: String,
    pub items: Vec<String>,
    pub ok_label: String,
    pub deny_label: String,
}

/// How long a request is on screen before a press counts: it may have come up under the finger.
const TO_SEE: f64 = 0.5;

impl Approval {
    fn is_from(&self, machine: Option<&str>, id: u64) -> bool {
        self.machine.as_deref() == machine && self.id == id
    }

    /// Whether these are the same, whenever they came.
    fn asks_like(&self, other: &Self) -> bool {
        let number = self.number;
        *self
            == Self {
                number,
                ..other.clone()
            }
    }
}

impl App {
    /// Those asked before this window was there to hear it. Until they are read, those that are
    /// known stay.
    pub(super) fn load_approvals(&mut self, machine: Option<String>) {
        let own = self.approvals.iter().filter(|a| a.machine == machine);
        let known: Vec<_> = own.cloned().collect();
        self.link.work(async move |link, api| {
            let from = machine.as_ref();
            let read = async || -> anyhow::Result<Vec<Value>> {
                let profiles = api.invoke_on(from, "get_profiles", json!({})).await?;
                let own = profiles.as_array().into_iter().flatten();
                let all = own.map(|p| p["id"].clone()).filter(|id| *id != "");
                let mut found = Vec::new();
                for id in [Value::Null].into_iter().chain(all) {
                    let args = json!({ "profileId": id });
                    let list = api.invoke_on(from, "pending_approvals", args).await?;
                    found.extend(list.as_array().into_iter().flatten().cloned());
                }
                Ok(found)
            };
            match read().await {
                Ok(found) => link.post(Msg::Approvals(machine, known, found)),
                Err(e) => log::warn!("{e:#}"),
            }
        });
    }

    /// Takes what waits at a computer now, where `known` was waiting when it was asked.
    pub(super) fn take_approvals(
        &mut self,
        machine: Option<String>,
        known: &[Approval],
        found: Vec<Value>,
    ) -> bool {
        let before = self.approvals.clone();
        let from = machine.as_deref();
        let listed = |a: &Approval| found.iter().any(|f| f["id"].as_u64() == Some(a.id));
        // What came meanwhile isn't in the list, and stays.
        self.approvals
            .retain(|a| listed(a) || !known.iter().any(|k| k.number == a.number));
        for one in found {
            let id = one["id"].as_u64();
            let is = |a: &&Approval| Some(a.id) == id;
            let here = self
                .approvals
                .iter()
                .any(|a| a.is_from(from, id.unwrap_or(0)));
            // Answered since.
            if !here && known.iter().any(|k| is(&k)) {
                continue;
            }
            self.add_approval(machine.clone(), one);
        }
        self.approvals != before
    }

    pub(super) fn add_approval(&mut self, machine: Option<String>, asked: Value) -> bool {
        // It may have been removed meanwhile.
        if machine
            .as_ref()
            .is_some_and(|m| !self.machine_ids().contains(m))
        {
            return false;
        }
        let mut new: Approval = match serde_json::from_value(asked) {
            Ok(new) => new,
            Err(e) => {
                log::warn!("approval: {e}");
                return false;
            }
        };
        new.machine = machine;
        let own = |a: &&mut Approval| a.is_from(new.machine.as_deref(), new.id);
        let old = self.approvals.iter_mut().find(own);
        if old.as_ref().is_some_and(|old| old.asks_like(&new)) {
            return false;
        }
        self.approvals_heard += 1;
        new.number = self.approvals_heard;
        match old {
            // A Mandor that started again counts from the start.
            Some(old) => *old = new,
            None => self.approvals.push(new),
        }
        true
    }

    pub(super) fn drop_approval(&mut self, machine: Option<&str>, id: Option<u64>) -> bool {
        let before = self.approvals.len();
        self.approvals
            .retain(|a| !id.is_some_and(|id| a.is_from(machine, id)));
        self.approvals.len() < before
    }

    /// What the computer `from` asked is asked by `to`, which may have asked the same already.
    pub(super) fn call_approvals(&mut self, from: &str, to: &str) {
        let mut seen = std::collections::HashSet::new();
        self.approvals.retain_mut(|a| {
            if a.machine.as_deref() == Some(from) {
                a.machine = Some(to.to_owned());
            }
            seen.insert((a.machine.clone(), a.id))
        });
    }

    /// The request with this number is on screen.
    pub fn approval_shown(&mut self, number: u64, clock: f64) {
        if self.approval_since.is_none_or(|(n, _)| n != number) {
            self.approval_since = Some((number, clock));
        }
    }

    /// Answers the request with this number, if that still waits and could be read.
    pub fn answer_approval(&mut self, number: u64, approved: bool, clock: f64) {
        let since = self.approval_since.filter(|(n, _)| *n == number);
        if since.is_none_or(|(_, since)| clock - since < TO_SEE) {
            return;
        }
        let Some(i) = self.approvals.iter().position(|a| a.number == number) else {
            return;
        };
        let a = self.approvals.remove(i);
        let args = json!({ "id": a.id, "approved": approved });
        let place = Place {
            machine: a.machine,
            ..Place::default()
        };
        self.act_simply(&place, "approval_reply", args);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::api::Api;
    use crate::api::tests::answering;
    use crate::sessions::Machine;

    fn asked(id: u64) -> Value {
        json!({ "id": id, "title": "Close it?" })
    }

    /// Answers what is on screen, after a while.
    fn answer(app: &mut App, approved: bool) {
        let first = app.approvals[0].number;
        app.approval_shown(first, 0.0);
        app.answer_approval(first, approved, 1.0);
    }

    /// A phone whose Mandor is at `main`, with a connection to the computer "m2".
    fn phone(main: String) -> App {
        phone_with(main, "http://127.0.0.1:9".into())
    }

    fn phone_with(main: String, m2: String) -> App {
        let mut app = App::new(Some(Api::new(main, "t".into(), false)));
        app.link.api.as_ref().unwrap().pretend_up(true);
        app.pretend_computer("m2", "Attic", Api::new(m2, "t".into(), false));
        app
    }

    fn waiting(app: &App) -> Vec<(Option<&str>, u64)> {
        let all = app.approvals.iter();
        all.map(|a| (a.machine.as_deref(), a.id)).collect()
    }

    #[test]
    fn an_answer_goes_only_to_the_computer_that_asked() {
        const OK: &str = "200 OK\r\nContent-Length: 4\r\n\r\nnull";
        let (main, heard) = answering(&[OK]);
        let (m2, heard_there) = answering(&[OK]);
        let mut app = phone_with(main, m2);
        assert!(app.add_approval(Some("m2".into()), asked(1)));
        assert!(app.add_approval(None, asked(1)));
        assert!(!app.add_approval(None, asked(1)), "the same one again");
        assert_eq!(waiting(&app), [(Some("m2"), 1), (None, 1)]);

        let next = |heard: &std::sync::mpsc::Receiver<String>| {
            heard.recv_timeout(Duration::from_secs(5)).unwrap()
        };
        answer(&mut app, true);
        let there = next(&heard_there);
        assert!(
            there.starts_with("post /api/invoke/approval_reply"),
            "{there}"
        );
        assert!(there.contains(r#""approved":true"#), "{there}");
        assert_eq!(waiting(&app), [(None, 1)]);

        answer(&mut app, false);
        let own = next(&heard);
        assert!(own.starts_with("post /api/invoke/approval_reply"), "{own}");
        assert!(own.contains(r#""approved":false"#), "{own}");
        assert_eq!(waiting(&app), []);
    }

    #[test]
    fn one_computer_answered_elsewhere_leaves_the_others_waiting() {
        let mut app = phone("http://127.0.0.1:9".into());
        app.add_approval(None, asked(1));
        app.add_approval(Some("m2".into()), asked(1));
        assert!(app.drop_approval(Some("m2"), Some(1)));
        assert_eq!(waiting(&app), [(None, 1)]);
        assert!(!app.drop_approval(Some("m2"), Some(1)));
    }

    #[test]
    fn a_computer_that_is_gone_asks_nothing() {
        let mut app = phone("http://127.0.0.1:9".into());
        app.add_approval(Some("m2".into()), asked(1));
        app.add_approval(None, asked(2));
        app.set_link("m2", false, None);
        assert_eq!(waiting(&app), [(None, 2)], "it can't be answered now");
        app.add_approval(Some("m2".into()), asked(1));
        app.forget_computer("m2");
        assert_eq!(waiting(&app), [(None, 2)]);
        assert!(!app.add_approval(Some("m2".into()), asked(3)));
    }

    #[test]
    fn a_computer_known_by_another_name_asks_once() {
        let mut app = phone("http://127.0.0.1:9".into());
        app.add_approval(Some("m2".into()), asked(1));
        let mut twin = app.approvals[0].clone();
        twin.machine = Some("own".into());
        app.approvals.push(twin);
        app.call_approvals("m2", "own");
        assert_eq!(waiting(&app), [(Some("own"), 1)]);
    }

    #[test]
    fn a_window_hears_the_other_computers_too() {
        let mut app = phone("http://127.0.0.1:9".into());
        app.phone = false;
        app.machines = Some(vec![Machine {
            id: "m2".into(),
            ..Machine::default()
        }]);
        let there = |event: &str| json!({ "machine": "m2", "event": event, "payload": asked(1) });
        app.on_event(None, "approval-request", &asked(1));
        app.on_event(None, "machine-event", &there("approval-request"));
        assert_eq!(waiting(&app), [(None, 1), (Some("m2"), 1)]);
        app.on_event(None, "machine-event", &there("approval-closed"));
        assert_eq!(waiting(&app), [(None, 1)]);
    }

    #[test]
    fn a_press_for_a_request_that_is_gone_sends_nothing() {
        let (main, heard) = answering(&["200 OK\r\nContent-Length: 4\r\n\r\nnull"]);
        let mut app = phone(main);
        app.add_approval(None, asked(1));
        app.add_approval(None, asked(2));
        let first = app.approvals[0].number;
        app.approval_shown(first, 0.0);
        app.drop_approval(None, Some(1));
        app.answer_approval(first, true, 5.0);
        assert_eq!(waiting(&app), [(None, 2)]);
        // Nor when another one has its number at the server.
        app.add_approval(None, json!({ "id": 2, "title": "Close all?" }));
        app.answer_approval(first + 1, true, 5.0);
        assert_eq!(waiting(&app), [(None, 2)]);
        assert!(heard.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn reading_again_keeps_the_order() {
        let mut app = phone("http://127.0.0.1:9".into());
        app.add_approval(None, asked(1));
        app.add_approval(Some("m2".into()), asked(1));
        app.add_approval(None, asked(2));
        let numbers = |app: &App| app.approvals.iter().map(|a| a.number).collect::<Vec<_>>();
        let before = numbers(&app);
        let own = |app: &App| {
            let own = app.approvals.iter().filter(|a| a.machine.is_none());
            own.cloned().collect::<Vec<_>>()
        };
        let known = own(&app);
        app.load_approvals(None);
        assert_eq!(
            numbers(&app),
            before,
            "nothing goes until the answer is there"
        );
        assert!(!app.take_approvals(None, &known, vec![asked(2), asked(1)]));
        assert_eq!(numbers(&app), before);

        // One is over, one came while it was read, and one was answered here meanwhile.
        app.add_approval(None, asked(3));
        app.drop_approval(None, Some(2));
        let found = vec![asked(2), asked(4)];
        assert!(app.take_approvals(None, &known, found));
        assert_eq!(waiting(&app), [(Some("m2"), 1), (None, 3), (None, 4)]);
    }
}
