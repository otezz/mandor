//! The new session page: setting it up, and starting or continuing a session from it.

use anyhow::{Context as _, Result};
use rune::Tx;
use rune::edit::TextEdit;
use serde_json::{Value, json};

use super::chats::{COMPOSER, Menu, attachments};
use super::{App, Msg, Shown};
use crate::sessions::{Place, Section, Session, SessionList, SessionRef};
use crate::start::{Earlier, Folder, Start};

pub enum StartMsg {
    Store(Value),
    Earlier(Vec<Earlier>),
    Folder(Result<Folder>),
    /// It runs, or why not: then the message goes back into the box.
    Started(Result<Session>, crate::conversation::Draft),
}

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

    /// Opens the page for `place`, for one of its groups if named.
    pub fn new_session(&mut self, place: Place, group: Option<&str>, tx: &mut Tx) {
        if self.settings.is_some() {
            self.close_settings();
        }
        self.find = None;
        self.viewing = None;
        self.split.clear();
        let from = self.current.take();
        if from.is_some() {
            self.swap_draft(from);
        }
        self.menu = None;
        self.shown = Shown::Session;
        self.set_start(place, group);
        self.report_viewing();
        tx.focus_when_shown(COMPOSER, false);
    }

    pub(super) fn set_start(&mut self, place: Place, group: Option<&str>) {
        let visit = self.start.visit + 1;
        let section = self.sections.iter().find(|s| s.place == place);
        let group = section.and_then(|s| {
            let mut groups = s.list.groups.iter();
            groups.find(|g| Some(g.id.as_str()) == group)
        });
        self.start = Start::new(place, group, visit);
        self.read_start(|api, place| {
            let store = api.invoke_on(
                place.machine.as_ref(),
                "get_store",
                with_place(place, json!({})),
            );
            StartMsg::Store(store.unwrap_or_default())
        });
        self.read_start(|api, place| {
            let args = with_place(place, json!({}));
            let list = api.invoke_on(place.machine.as_ref(), "list_sessions", args);
            StartMsg::Earlier(
                list.ok()
                    .and_then(|l| serde_json::from_value(l).ok())
                    .unwrap_or_default(),
            )
        });
    }

    fn read_start(&self, read: impl FnOnce(&crate::api::Api, &Place) -> StartMsg + Send + 'static) {
        let (visit, place) = (self.start.visit, self.start.place.clone());
        self.link.work(move |link, api| {
            link.post(Msg::Start(visit, read(api, &place)));
        });
    }

    pub(super) fn start_msg(&mut self, visit: u64, msg: StartMsg) -> bool {
        if let StartMsg::Started(Ok(session), _) = msg {
            return self.started(visit, session);
        }
        if visit != self.start.visit {
            return false;
        }
        let list = self.start_list().cloned().unwrap_or_default();
        let start = &mut self.start;
        match msg {
            StartMsg::Store(store) => start.set_store(&store, &list),
            StartMsg::Earlier(earlier) => {
                let known = |e: &Earlier| list.sessions.iter().any(|s| s.id == e.id);
                start.earlier = Some(earlier.into_iter().filter(|e| !known(e)).collect());
            }
            StartMsg::Folder(Ok(folder)) => start.folder = Some(folder),
            StartMsg::Folder(Err(e)) => start.trouble = format!("{e:#}"),
            StartMsg::Started(result, draft) => {
                start.starting = false;
                if let Err(e) = result {
                    start.trouble = format!("{e:#}");
                }
                if self.current.is_none() && self.chats.draft.is_empty() {
                    self.chats.draft = draft;
                }
            }
        }
        true
    }

    fn started(&mut self, visit: u64, mut session: Session) -> bool {
        let same = visit == self.start.visit;
        let at = SessionRef {
            place: self.start.place.clone(),
            id: session.id.clone(),
        };
        if !same {
            // Its list comes with the store's event.
            return false;
        }
        self.start.starting = false;
        session.name_incognito();
        if let Some(section) = self.section_mut(&at.place)
            && !section.list.sessions.iter().any(|s| s.id == at.id)
        {
            section.list.sessions.push(session);
        }
        if self.current.is_none() {
            self.open(at);
        }
        true
    }

    fn create(&mut self, options: Value, draft: crate::conversation::Draft) {
        self.start.starting = true;
        self.start.trouble.clear();
        self.read_start(move |api, place| {
            let machine = place.machine.as_ref();
            let created = || -> Result<Session> {
                let args = with_place(place, json!({ "options": options }));
                let record = api.invoke_on(machine, "session_create", args)?;
                let mut session: Session =
                    serde_json::from_value(record).context("an unknown answer")?;
                session.live = true;
                Ok(session)
            };
            let created = created();
            if let Ok(session) = &created
                && !draft.images.is_empty()
            {
                let images = attachments(&draft.images);
                let args = json!({ "id": session.id, "text": draft.message(), "images": images });
                if let Err(e) = api.invoke_on(machine, "chat_send", args) {
                    log::warn!("{e:#}");
                }
            }
            StartMsg::Started(created, draft)
        });
    }

    /// Starts the session the page describes, with what is in the box as its first message.
    pub fn start_session(&mut self) {
        if self.start.starting || !self.link.can_write() {
            return;
        }
        if self.start.cwd.is_empty() {
            self.menu = Some(Menu::Folder);
            return;
        }
        if self.start.incognito && !self.chats.draft.images.is_empty() {
            self.start.trouble = "An incognito session can't start with pictures".into();
            return;
        }
        let draft = self.put_draft(crate::conversation::Draft::default());
        let mut options = self.start.options(&draft.message());
        if !draft.images.is_empty() {
            // Only a chat takes pictures, and not with its first message.
            options["prompt"] = Value::Null;
            options["kind"] = json!("chat");
        }
        self.create(options, draft);
    }

    pub fn continue_session(&mut self, id: &str) {
        if self.start.starting || !self.link.can_write() {
            return;
        }
        let earlier = self.start.earlier.iter().flatten();
        let Some(e) = earlier.into_iter().find(|e| e.id == id) else {
            return;
        };
        let options = self.start.resume_options(e);
        self.create(options, crate::conversation::Draft::default());
    }

    pub fn set_start_folder(&mut self, cwd: &str) {
        let list = self.start_list().cloned().unwrap_or_default();
        self.start.set_cwd(cwd.to_owned(), &list);
        self.start.folder = None;
        self.start.trouble.clear();
    }

    pub fn set_start_group(&mut self, id: &str) {
        let list = self.start_list().cloned().unwrap_or_default();
        let group = list.groups.iter().find(|g| g.id == id);
        self.start.set_group(group);
    }

    /// Looks into a folder on the computer the session goes to.
    pub fn browse(&mut self, path: &str) {
        let path = path.to_owned();
        self.start.trouble.clear();
        self.read_start(move |api, place| {
            let args = json!({ "path": path });
            let folder = api.invoke_on(place.machine.as_ref(), "browse_dir", args);
            StartMsg::Folder(folder.and_then(|f| Ok(serde_json::from_value(f)?)))
        });
    }
}
