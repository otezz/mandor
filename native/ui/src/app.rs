//! The window's state, and how it stays in step with the Mandor it talks to.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use rune::edit::TextEdit;
use rune::{Tx, Waker};
use serde_json::{Value, json};

use crate::api::{Api, Event};
use crate::sessions::{
    Filter, GroupRow, Item, ListView, Place, Section, SessionList, SessionRef, find, items,
};
use crate::style::Ui;
use crate::theme::{DEFAULT_THEME, Theme, builtin};

/// Ages are in minutes.
const AGE_TICK: Duration = Duration::from_secs(60);

pub enum Msg {
    Connected,
    Server(Event),
    List(Result<SessionList>),
    Store(Result<Value>),
}

/// Runs calls off the window's thread and brings their answers back to `App::poll`.
#[derive(Clone)]
struct Link {
    api: Option<Api>,
    tx: Sender<Msg>,
    waker: Arc<OnceLock<Waker>>,
}

impl Link {
    fn post(&self, msg: Msg) {
        if self.tx.send(msg).is_ok()
            && let Some(wake) = self.waker.get()
        {
            wake();
        }
    }

    fn call(
        &self,
        command: &'static str,
        args: Value,
        then: impl FnOnce(Result<Value>) -> Option<Msg> + Send + 'static,
    ) {
        let Some(api) = self.api.clone() else { return };
        let link = self.clone();
        std::thread::spawn(move || {
            if let Some(msg) = then(api.invoke(command, args)) {
                link.post(msg);
            }
        });
    }

    /// A change the server answers with an event, so only a failure is worth a word.
    fn change(&self, command: &'static str, args: Value) {
        self.call(command, args, move |result| {
            if let Err(e) = result {
                log::warn!("{e:#}");
            }
            None
        });
    }
}

/// Which half the narrow layout shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shown {
    #[default]
    List,
    Session,
}

pub struct App {
    link: Link,
    inbox: Receiver<Msg>,
    pub sections: Vec<Section>,
    pub filter: Filter,
    pub query: TextEdit,
    pub current: Option<SessionRef>,
    pub sidebar_open: bool,
    pub shown: Shown,
    /// Why the list can't be read, instead of the usual footer.
    pub trouble: Option<String>,
    collapsed: HashSet<String>,
    themes: BTreeMap<String, Theme>,
    theme: String,
    /// Set by the environment, over the server's setting.
    pub fixed_theme: Option<String>,
    /// A fixed clock for tests and pictures.
    pub clock_ms: Option<u64>,
    /// Shows every component instead of the app.
    pub gallery: bool,
    loading: bool,
    load_again: bool,
    next_tick: f64,
}

impl App {
    pub fn new(api: Option<Api>) -> Self {
        let (tx, inbox) = channel();
        Self {
            link: Link {
                api,
                tx,
                waker: Arc::default(),
            },
            inbox,
            sections: vec![Section::default()],
            filter: Filter::All,
            query: TextEdit::new(""),
            current: None,
            sidebar_open: true,
            shown: Shown::List,
            trouble: None,
            collapsed: HashSet::new(),
            themes: builtin(),
            theme: DEFAULT_THEME.into(),
            fixed_theme: None,
            clock_ms: None,
            gallery: false,
            loading: false,
            load_again: false,
            next_tick: 0.0,
        }
    }

    pub fn start(&mut self, waker: Waker) {
        let _ = self.link.waker.set(waker);
        let Some(api) = &self.link.api else { return };
        let (events, connects) = (self.link.clone(), self.link.clone());
        api.start_events(
            move |ev| events.post(Msg::Server(ev)),
            move || connects.post(Msg::Connected),
        );
        self.load();
        self.load_store();
    }

    /// Returns whether anything on screen changed.
    pub fn poll(&mut self, clock: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.inbox.try_recv() {
            changed |= self.receive(msg);
        }
        if self.link.api.is_some() {
            if clock >= self.next_tick {
                self.next_tick = clock + AGE_TICK.as_secs_f64();
                self.report_viewing();
                changed = true;
            }
            tx.wake_after(Duration::from_secs_f64(self.next_tick - clock));
        }
        changed
    }

    fn receive(&mut self, msg: Msg) -> bool {
        match msg {
            Msg::Connected => {
                self.load();
                self.load_store();
                self.report_viewing();
                false
            }
            Msg::Server(ev) => self.on_event(&ev),
            Msg::List(result) => {
                self.loading = false;
                if std::mem::take(&mut self.load_again) {
                    self.load();
                }
                match result {
                    Ok(list) => {
                        self.trouble = None;
                        self.sections[0].list = list;
                        self.see_current();
                    }
                    Err(e) => {
                        log::warn!("{e:#}");
                        self.trouble = Some("Can't reach Mandor".into());
                    }
                }
                true
            }
            Msg::Store(Ok(store)) => self.apply_settings(&store["settings"]),
            Msg::Store(Err(e)) => {
                log::warn!("{e:#}");
                false
            }
        }
    }

    fn on_event(&mut self, ev: &Event) -> bool {
        let p = &ev.payload;
        match ev.name.as_str() {
            "session-status" => self.set_status(p),
            "store-update" if p["profileId"].as_str().unwrap_or("").is_empty() => {
                self.load();
                self.apply_settings(&p["value"]["settings"])
            }
            "session-started" | "pty-exit" | "chat-exit" => {
                self.load();
                false
            }
            _ => false,
        }
    }

    fn set_status(&mut self, p: &Value) -> bool {
        let (Some(id), Some(status)) = (p["id"].as_str(), p["status"].as_str()) else {
            return false;
        };
        let now = self.now_ms();
        let sessions = &mut self.sections[0].list.sessions;
        let Some(s) = sessions.iter_mut().find(|s| s.id == id) else {
            return false;
        };
        status.clone_into(&mut s.status);
        s.live = true;
        s.last_active_at = Some(now);
        // `waiting` can change without the status, and older servers don't send it.
        match p["waiting"].as_bool() {
            Some(waiting) => s.waiting = waiting,
            None => self.load(),
        }
        self.see_current();
        true
    }

    /// One `session_list` at a time; a burst of events becomes at most one more.
    fn load(&mut self) {
        if self.link.api.is_none() {
            return;
        }
        if self.loading {
            self.load_again = true;
            return;
        }
        self.loading = true;
        self.link.call("session_list", json!({}), |result| {
            Some(Msg::List(
                result.and_then(|v| Ok(serde_json::from_value(v)?)),
            ))
        });
    }

    fn load_store(&self) {
        self.link
            .call("get_store", json!({}), |result| Some(Msg::Store(result)));
    }

    fn apply_settings(&mut self, settings: &Value) -> bool {
        self.themes = builtin();
        for t in settings["customThemes"].as_array().into_iter().flatten() {
            let id = t["id"].as_str().unwrap_or_default();
            match serde_json::from_value::<Theme>(t.clone()) {
                Ok(theme) => drop(self.themes.insert(id.to_owned(), theme)),
                Err(e) => log::warn!("theme {id}: {e}"),
            }
        }
        if let Some(id) = settings["theme"].as_str() {
            id.clone_into(&mut self.theme);
        }
        true
    }

    pub fn ui(&self, width: f32) -> Ui {
        let id = self.fixed_theme.as_ref().unwrap_or(&self.theme);
        let theme = self.themes.get(id).unwrap_or(&self.themes[DEFAULT_THEME]);
        Ui::new(theme, width)
    }

    pub fn now_ms(&self) -> u64 {
        self.clock_ms.unwrap_or_else(|| {
            let since = SystemTime::now().duration_since(UNIX_EPOCH);
            since.map_or(0, |d| d.as_millis() as u64)
        })
    }

    pub fn items(&self) -> Vec<Item> {
        let view = ListView {
            filter: self.filter,
            query: &self.query.text,
            collapsed: &self.collapsed,
            current: self.current.as_ref(),
            now_ms: self.now_ms(),
        };
        items(&self.sections, &view)
    }

    pub fn open(&mut self, at: SessionRef) {
        self.current = Some(at);
        self.shown = Shown::Session;
        self.see_current();
        self.report_viewing();
    }

    pub fn show_new_session(&mut self) {
        self.current = None;
        self.shown = Shown::Session;
        self.report_viewing();
    }

    /// The session on screen has been seen, so its "finished" mark goes, everywhere.
    fn see_current(&mut self) {
        let Some(at) = self.current.clone() else {
            return;
        };
        let unseen = find(&self.sections, &at).is_some_and(|(_, s)| s.status == "needs-attention");
        if unseen && at.place == Place::default() {
            self.link.change("ack_attention", json!({ "id": at.id }));
        }
    }

    /// Keeps the session on screen from being suspended for idling.
    fn report_viewing(&self) {
        let Some(api) = &self.link.api else { return };
        let here = self
            .current
            .iter()
            .filter(|at| at.place == Place::default());
        let ids: Vec<&str> = here.map(|at| at.id.as_str()).collect();
        self.link.change(
            "set_viewing",
            json!({ "clientId": api.client_id(), "ids": ids }),
        );
    }

    pub fn toggle_group(&mut self, g: &GroupRow) {
        let own = self.sections.iter_mut().find(|s| s.place == g.place);
        let saved = g.id.as_ref().filter(|_| g.place == Place::default());
        match (saved, own) {
            (Some(id), Some(section)) => {
                let groups = &mut section.list.groups;
                if let Some(group) = groups.iter_mut().find(|x| x.id == *id) {
                    group.collapsed = !g.collapsed;
                }
                let patch = json!({ "collapsed": !g.collapsed });
                self.link
                    .change("group_update", json!({ "id": id, "patch": patch }));
            }
            _ if g.collapsed => drop(self.collapsed.remove(&g.key)),
            _ => drop(self.collapsed.insert(g.key.clone())),
        }
    }
}
