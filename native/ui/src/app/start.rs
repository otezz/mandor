//! The page a new session starts from and the dialog that resumes one: setting them up, and
//! what they do.

use anyhow::{Context as _, Result};
use rune::Tx;
use rune::edit::TextEdit;
use serde_json::{Value, json};

use super::chats::Menu;
use super::{App, Dialog, Msg, Shown};
use crate::sessions::{Group, Place, Section, Session, SessionList, SessionRef};
use crate::start::{Earlier, Start};

pub enum StartMsg {
    Store(Value),
    Earlier(Vec<Earlier>),
    /// The group just made for it.
    Group(Group),
    Started(Result<Session>),
}

/// The new session's name, and the filter of the earlier ones.
pub const START_NAME: &str = "start-name";
pub const EARLIER: &str = "search-earlier";

fn with_place(place: &Place, mut args: Value) -> Value {
    if let Some(profile) = &place.profile {
        args["profileId"] = json!(profile);
    }
    args
}

impl App {
    fn section_mut(&mut self, place: &Place) -> Option<&mut Section> {
        self.sections.iter_mut().find(|s| s.place == *place)
    }

    /// The sessions and groups of the place the new session goes to.
    pub fn start_list(&self) -> Option<&SessionList> {
        let own = |s: &&Section| s.place == self.start.place;
        self.sections.iter().find(own).map(|s| &s.list)
    }

    pub fn start_name(&mut self) -> &mut TextEdit {
        &mut self.start.name
    }

    pub fn start_query(&mut self) -> &mut TextEdit {
        &mut self.start.query
    }

    /// Asks how a session at `place` should start, in one of its groups if named.
    pub fn new_session(&mut self, place: Place, group: Option<&str>, tx: &mut Tx) {
        if self.settings.is_some() {
            self.close_settings();
        }
        self.set_start(self.or_only(place), group);
        self.start.page = true;
        self.shown = Shown::Session;
        self.write_in(START_NAME, tx);
    }

    /// Takes the keyboard to a field, but not where one is on the screen: it would cover what else there is.
    fn write_in(&self, field: &'static str, tx: &mut Tx) {
        if !self.touch {
            tx.focus_when_shown(field, false);
        }
    }

    /// Asks which of the earlier sessions at `place` to go on with.
    pub fn resume_session(&mut self, place: Place, tx: &mut Tx) {
        self.set_start(self.or_only(place), None);
        self.dialog = Some(Dialog::Earlier);
        self.write_in(EARLIER, tx);
    }

    /// Closes the page or the dialog; a session that is starting shows up in the list only.
    pub fn close_start(&mut self) {
        self.menu = None;
        if matches!(self.dialog, Some(Dialog::Earlier)) {
            self.dialog = None;
        }
        if self.start.page && self.current.is_none() {
            self.shown = Shown::List;
        }
        self.start = Start::new(Place::default(), None, self.start.visit + 1);
    }

    fn set_start(&mut self, place: Place, group: Option<&str>) {
        self.menu = None;
        self.context = None;
        let visit = self.start.visit + 1;
        let section = self.sections.iter().find(|s| s.place == place);
        let group = section.and_then(|s| {
            let mut groups = s.list.groups.iter();
            groups.find(|g| Some(g.id.as_str()) == group)
        });
        self.start = Start::new(place, group, visit);
        self.read_start(async |api, place| {
            let store = api
                .invoke_on(
                    place.machine.as_ref(),
                    "get_store",
                    with_place(place, json!({})),
                )
                .await;
            StartMsg::Store(store.unwrap_or_default())
        });
        self.read_start(async |api, place| {
            let args = with_place(place, json!({}));
            let list = api
                .invoke_on(place.machine.as_ref(), "list_sessions", args)
                .await;
            StartMsg::Earlier(
                list.ok()
                    .and_then(|l| serde_json::from_value(l).ok())
                    .unwrap_or_default(),
            )
        });
    }

    fn read_start(
        &self,
        read: impl AsyncFnOnce(&crate::api::Api, &Place) -> StartMsg + Send + 'static,
    ) {
        let (visit, place) = (self.start.visit, self.start.place.clone());
        self.link.work(async move |link, api| {
            link.post(Msg::Start(visit, read(api, &place).await));
        });
    }

    pub(super) fn start_msg(&mut self, visit: u64, msg: StartMsg) -> bool {
        if visit != self.start.visit {
            return false;
        }
        let list = self.start_list().cloned().unwrap_or_default();
        let start = &mut self.start;
        match msg {
            StartMsg::Store(store) => start.set_store(&store, &list),
            StartMsg::Earlier(earlier) => {
                start.earlier = Some(earlier);
            }
            StartMsg::Group(group) => {
                let id = group.id.clone();
                if let Some(section) = self.section_mut(&self.start.place.clone())
                    && !section.list.groups.iter().any(|g| g.id == id)
                {
                    section.list.groups.push(group);
                }
                self.set_start_group(&id);
            }
            StartMsg::Started(Ok(session)) => self.started(session),
            StartMsg::Started(Err(e)) => {
                start.starting = false;
                start.trouble = format!("{e:#}");
            }
        }
        true
    }

    fn started(&mut self, mut session: Session) {
        let at = SessionRef {
            place: self.start.place.clone(),
            id: session.id.clone(),
        };
        session.name_incognito();
        if let Some(section) = self.section_mut(&at.place)
            && !section.list.sessions.iter().any(|s| s.id == at.id)
        {
            section.list.sessions.push(session);
        }
        self.close_start();
        self.open_chosen(at);
        self.focus_soon = true;
    }

    fn create(&mut self, options: Value) {
        if self.start.starting || !self.link.can_write() {
            return;
        }
        self.start.starting = true;
        self.start.trouble.clear();
        self.read_start(async move |api, place| {
            let args = with_place(place, json!({ "options": options }));
            let created = api
                .invoke_on(place.machine.as_ref(), "session_create", args)
                .await;
            StartMsg::Started(created.and_then(|record| {
                let mut session: Session =
                    serde_json::from_value(record).context("an unknown answer")?;
                session.live = true;
                Ok(session)
            }))
        });
    }

    /// Starts the session the page describes.
    pub fn start_session(&mut self) {
        if self.start.cwd.is_empty() {
            self.menu = Some(Menu::Folder);
            return;
        }
        self.create(self.start.options());
    }

    /// Goes on with an earlier session, which may be in the sidebar already.
    pub fn continue_session(&mut self, id: &str) {
        let at = SessionRef {
            place: self.start.place.clone(),
            id: id.to_owned(),
        };
        if self.session(&at).is_some() {
            self.close_start();
            self.open_chosen(at);
            self.focus_soon = true;
            return;
        }
        let mut earlier = self.start.earlier.iter().flatten();
        if let Some(e) = earlier.find(|e| e.id == id) {
            self.create(self.start.resume_options(e));
        }
    }

    pub fn set_start_folder(&mut self, cwd: &str) {
        let list = self.start_list().cloned().unwrap_or_default();
        self.start.set_cwd(cwd.to_owned(), &list);
        self.start.trouble.clear();
    }

    pub fn set_start_group(&mut self, id: &str) {
        let list = self.start_list().cloned().unwrap_or_default();
        let group = list.groups.iter().find(|g| g.id == id);
        self.start.set_group(group);
    }
}
