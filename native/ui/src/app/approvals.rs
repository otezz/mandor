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
    pub id: u64,
    pub title: String,
    pub text: String,
    pub items: Vec<String>,
    pub ok_label: String,
    pub deny_label: String,
}

impl App {
    /// Those asked before this window was there to hear it.
    pub(super) fn load_approvals(&mut self, machine: Option<String>) {
        self.approvals.retain(|a| a.machine != machine);
        self.link.work(async move |link, api| {
            let from = machine.as_ref();
            let profiles = api
                .invoke_on(from, "get_profiles", json!({}))
                .await
                .unwrap_or_default();
            let own = profiles.as_array().into_iter().flatten();
            let all = own.map(|p| p["id"].clone()).filter(|id| *id != "");
            for id in [Value::Null].into_iter().chain(all) {
                match api
                    .invoke_on(from, "pending_approvals", json!({ "profileId": id }))
                    .await
                {
                    Ok(list) => link.post(Msg::Approvals(machine.clone(), list)),
                    Err(e) => log::warn!("{e:#}"),
                }
            }
        });
    }

    pub(super) fn add_approvals(&mut self, machine: Option<String>, list: &Value) -> bool {
        // It may have been removed meanwhile.
        if machine
            .as_ref()
            .is_some_and(|m| !self.machine_ids().contains(m))
        {
            return false;
        }
        let before = self.approvals.len();
        for one in list.as_array().into_iter().flatten() {
            match serde_json::from_value::<Approval>(one.clone()) {
                Ok(mut a) => {
                    a.machine.clone_from(&machine);
                    let same = |b: &Approval| (&b.machine, b.id) == (&a.machine, a.id);
                    if !self.approvals.iter().any(same) {
                        self.approvals.push(a);
                    }
                }
                Err(e) => log::warn!("approval: {e}"),
            }
        }
        self.approvals.len() > before
    }

    pub(super) fn drop_approval(&mut self, machine: Option<&str>, id: Option<u64>) -> bool {
        let before = self.approvals.len();
        self.approvals
            .retain(|a| a.machine.as_deref() != machine || Some(a.id) != id);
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

    pub fn answer_approval(&mut self, approved: bool) {
        if self.approvals.is_empty() {
            return;
        }
        let a = self.approvals.remove(0);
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
        json!([{ "id": id, "title": "Close it?" }])
    }

    /// A phone whose Mandor is at `main`, which passes things on to the computer "m2".
    fn phone(main: String) -> App {
        let mut app = App::new(Some(Api::new(main, "t".into(), false)));
        app.on_phone();
        app.link.api.as_ref().unwrap().pretend_up(true);
        app.machines = Some(vec![Machine {
            id: "m2".into(),
            name: "Attic".into(),
            ..Machine::default()
        }]);
        app.set_machines();
        app
    }

    fn waiting(app: &App) -> Vec<(Option<&str>, u64)> {
        let all = app.approvals.iter();
        all.map(|a| (a.machine.as_deref(), a.id)).collect()
    }

    #[test]
    fn an_answer_goes_only_to_the_computer_that_asked() {
        const OK: &str = "200 OK\r\nContent-Length: 4\r\n\r\nnull";
        let (main, heard) = answering(&[OK, OK]);
        let mut app = phone(main);
        assert!(app.add_approvals(Some("m2".into()), &asked(1)));
        assert!(app.add_approvals(None, &asked(1)));
        assert!(!app.add_approvals(None, &asked(1)), "the same one again");
        assert_eq!(waiting(&app), [(Some("m2"), 1), (None, 1)]);

        let next = || heard.recv_timeout(Duration::from_secs(5)).unwrap();
        app.answer_approval(true);
        let passed_on = next();
        assert!(passed_on.starts_with("post /api/invoke/machine_invoke"));
        assert!(passed_on.contains(r#""machine":"m2""#), "{passed_on}");
        assert!(passed_on.contains(r#""approved":true"#), "{passed_on}");
        assert_eq!(waiting(&app), [(None, 1)]);

        app.answer_approval(false);
        let own = next();
        assert!(own.starts_with("post /api/invoke/approval_reply"), "{own}");
        assert!(own.contains(r#""approved":false"#), "{own}");
        assert_eq!(waiting(&app), []);
    }

    #[test]
    fn one_computer_answered_elsewhere_leaves_the_others_waiting() {
        let mut app = phone("http://127.0.0.1:9".into());
        app.add_approvals(None, &asked(1));
        app.add_approvals(Some("m2".into()), &asked(1));
        assert!(app.drop_approval(Some("m2"), Some(1)));
        assert_eq!(waiting(&app), [(None, 1)]);
        assert!(!app.drop_approval(Some("m2"), Some(1)));
    }

    #[test]
    fn a_computer_that_is_gone_asks_nothing() {
        let mut app = phone("http://127.0.0.1:9".into());
        app.add_approvals(Some("m2".into()), &asked(1));
        app.add_approvals(None, &asked(2));
        app.set_link("m2", false, None);
        assert_eq!(waiting(&app), [(None, 2)], "it can't be answered now");
        app.add_approvals(Some("m2".into()), &asked(1));
        app.machines = Some(Vec::new());
        app.set_machines();
        assert_eq!(waiting(&app), [(None, 2)]);
        assert!(!app.add_approvals(Some("m2".into()), &asked(3)));
    }

    #[test]
    fn a_computer_known_by_another_name_asks_once() {
        let mut app = phone("http://127.0.0.1:9".into());
        app.add_approvals(Some("m2".into()), &asked(1));
        let mut twin = app.approvals[0].clone();
        twin.machine = Some("own".into());
        app.approvals.push(twin);
        app.call_approvals("m2", "own");
        assert_eq!(waiting(&app), [(Some("own"), 1)]);
    }

    #[test]
    fn a_desktop_hears_only_its_own() {
        let mut app = phone("http://127.0.0.1:9".into());
        app.phone = false;
        let ask = asked(1)[0].clone();
        app.on_event(Some("m2".into()), "approval-request", &ask);
        assert_eq!(waiting(&app), []);
        app.on_event(None, "approval-request", &ask);
        assert_eq!(waiting(&app), [(None, 1)]);
        app.phone = true;
        app.on_event(Some("m2".into()), "approval-request", &ask);
        assert_eq!(waiting(&app), [(None, 1), (Some("m2"), 1)]);
    }
}
