//! What sessions ask the user to approve, wherever it is answered first.

use serde::Deserialize;
use serde_json::{Value, json};

use super::{App, Msg};
use crate::sessions::Place;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Approval {
    pub id: u64,
    pub title: String,
    pub text: String,
    pub items: Vec<String>,
    pub ok_label: String,
    pub deny_label: String,
}

impl App {
    /// Those asked before this window was there to hear it.
    pub(super) fn load_approvals(&mut self) {
        self.approvals.clear();
        self.link.work(async |link, api| {
            let profiles = api
                .invoke("get_profiles", json!({}))
                .await
                .unwrap_or_default();
            let own = profiles.as_array().into_iter().flatten();
            let all = own.map(|p| p["id"].clone()).filter(|id| *id != "");
            for id in [Value::Null].into_iter().chain(all) {
                match api
                    .invoke("pending_approvals", json!({ "profileId": id }))
                    .await
                {
                    Ok(list) => link.post(Msg::Approvals(list)),
                    Err(e) => log::warn!("{e:#}"),
                }
            }
        });
    }

    pub(super) fn add_approvals(&mut self, list: &Value) -> bool {
        let before = self.approvals.len();
        for one in list.as_array().into_iter().flatten() {
            match serde_json::from_value::<Approval>(one.clone()) {
                Ok(a) if self.approvals.iter().all(|b| b.id != a.id) => self.approvals.push(a),
                Ok(_) => {}
                Err(e) => log::warn!("approval: {e}"),
            }
        }
        self.approvals.len() > before
    }

    pub(super) fn drop_approval(&mut self, id: Option<u64>) -> bool {
        let before = self.approvals.len();
        self.approvals.retain(|a| Some(a.id) != id);
        self.approvals.len() < before
    }

    pub fn answer_approval(&mut self, approved: bool) {
        if self.approvals.is_empty() {
            return;
        }
        let a = self.approvals.remove(0);
        let args = json!({ "id": a.id, "approved": approved });
        self.act_simply(&Place::default(), "approval_reply", args);
    }
}
