//! The window's state, and how it stays in step with the Mandor it talks to.

mod approvals;
mod arrange;
mod aside;
mod bell;
mod chats;
mod compose;
mod computers;
mod connect;
mod device;
mod drafts;
mod find;
mod folders;
mod front;
mod mcp;
mod menus;
mod naming;
mod only;
mod page;
mod scan;
mod settings;
mod share;
mod shoot;
mod split;
mod start;
mod terminals;
mod viewer;
mod window;

use crate::conversation::Location;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use anyhow::Result;
use rune::edit::TextEdit;
use rune::time::{SystemTime, UNIX_EPOCH};
use rune::{Cx, DragImage, El, ImageCache, PopupMenuRequest, Tx, Waker};
use serde_json::{Value, json};

use crate::api::{Api, Barred, Event, Refused};
use crate::find::Find;
use crate::sessions::{
    Edge, Filter, GroupRow, Item, ListView, Machine, Place, ProfileList, Section, SessionRef, find,
    items, set_lists, set_machines,
};
use crate::settings::{Page, Prefs, Programs};
use crate::start::{Folder, Start};
use crate::style::Ui;
use crate::theme::{DEFAULT_THEME, Theme, builtin};
use crate::version::Built;

pub use approvals::Approval;
pub use arrange::Dragged;
pub use aside::{ASIDE, Aside, Asked};
pub use bell::FILE as BELL_FILE;
pub use chats::{COMPOSER, Menu, short_path};
use chats::{ChatMsg, Chats};
use compose::Added;
pub use computers::Way;
pub use connect::{Connecting, Whom};
pub use device::{Device, Registration, SCHEME};
pub use find::FIND;
pub use folders::{PickFor, Picking};
pub use mcp::{Act, Servers};
pub use menus::{Context, Dialog, From, Part, Target, Worktree};
pub use naming::{Joins, NAME, NAME_HERE};
pub use only::Only;
pub use page::Push;
#[cfg(target_arch = "wasm32")]
pub(crate) use page::browser_name;
pub use scan::{Found, Scanner, is_mandors};
use settings::SettingsMsg;
pub use settings::{Confirm, GroupEdit};
pub use share::Shared;
pub use shoot::{Camera, Taken};
pub use split::{pane_key, transcript_key};
use start::StartMsg;
pub use start::{EARLIER, START_NAME};
pub use terminals::TERMINAL;
use terminals::{TerminalMsg, Terminals};
use window::Look;
pub use window::{Frame, HIDDEN, LOGIN_ID};

/// Ages are in minutes.
const AGE_TICK: Duration = Duration::from_secs(60);
/// How long a passing word stays, in seconds, and one about something that went wrong.
const SAID: f64 = 4.0;
const SAID_ERROR: f64 = 9.0;

/// A passing word for the user.
pub struct Said {
    pub words: String,
    pub error: bool,
    /// When it goes; `None` until the next poll.
    until: Option<f64>,
}

pub(crate) const UNREACHABLE: &str = "Can't reach Mandor";

fn lost_words(why: &anyhow::Error) -> String {
    match why.is::<Barred>() || why.is::<Refused>() {
        true => why.to_string(),
        false => UNREACHABLE.into(),
    }
}

pub enum Msg {
    /// The Mandor to talk to, or `None` to ask for it. Also why it can't be kept, if so.
    Access(Option<connect::Access>, Option<String>),
    NoAccess(anyhow::Error),
    /// To this computer directly, or to the Mandor itself for `None`; the same for the next two.
    Connected(Option<String>),
    /// It can't be reached, for this reason; tried again and again.
    Lost(Option<String>, String),
    Server(Option<String>, Event),
    /// The other computers this phone has a connection of its own to.
    Computers(Result<Vec<computers::Kept>>),
    /// Another one, or another way to one: it answers.
    Computer(Whom, connect::Access, String),
    /// Which of them turned out to be the same.
    Same(Vec<computers::Pair>),
    /// The lists of one computer, `None` for this one.
    Lists(Option<String>, Result<Vec<ProfileList>>),
    Machines(Result<Value>),
    Store(Result<Value>),
    Settings(SettingsMsg),
    /// What waits at a computer, and what was known to when it was asked.
    Approvals(Option<String>, Vec<Approval>, Vec<Value>),
    /// Whether a newer Mandor is installed than the one running.
    Update(bool),
    /// Whether Mandor waits to restart until nothing works; `None` from one that can't.
    WhenIdle(Option<bool>),
    /// Where a session works.
    Located(SessionRef, Location),
    /// Whether Mandor is being started.
    Starting(bool),
    Chat(SessionRef, Box<ChatMsg>),
    Terminal(SessionRef, TerminalMsg),
    /// A passing word for the user.
    Say(String),
    /// What the user asked for went wrong.
    Trouble(String),
    /// A notification about this session was pressed.
    OpenTold(String),
    /// What the phone's system tells about notifications is different.
    Device,
    /// The link of a QR code, or why there is none.
    Scanned(Result<String, String>),
    Shot(SessionRef, Result<Vec<u8>, String>),
    Push(Result<Push>),
    /// To close a session, once it is known whether it has a worktree.
    AskClose(SessionRef, Option<Worktree>),
    /// A folder looked into.
    Folder(PickFor, Box<Result<Folder>>),
    /// Pictures and files for a message, by the number they were asked for with.
    Added(u64, Added),
    /// For the dialog that starts a session, by its visit.
    Start(u64, StartMsg),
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

    fn can_write(&self) -> bool {
        self.api.as_ref().is_some_and(|api| !api.readonly())
    }

    fn call(
        &self,
        command: &'static str,
        args: Value,
        then: impl FnOnce(Result<Value>) -> Option<Msg> + Send + 'static,
    ) {
        let Some(api) = self.api.clone() else { return };
        let link = self.clone();
        crate::task::run(async move || {
            if let Some(msg) = then(api.invoke(command, args).await) {
                link.post(msg);
            }
        });
    }

    /// A change the server answers with an event, so only a failure is worth a word.
    fn change(&self, command: &'static str, args: Value) {
        self.change_on(None, command, args);
    }

    fn change_on(&self, machine: Option<String>, command: &'static str, args: Value) {
        let Some(api) = self.api.clone() else { return };
        crate::task::run(async move || {
            if let Err(e) = api.invoke_on(machine.as_ref(), command, args).await {
                log::warn!("{e:#}");
            }
        });
    }
}

/// Every profile's sessions on one computer, the default profile first.
async fn read_lists(api: &Api, machine: Option<&String>) -> Result<Vec<ProfileList>> {
    let list = async |args: Value| -> Result<_> {
        let list = api.invoke_on(machine, "session_list", args).await?;
        Ok(serde_json::from_value(list)?)
    };
    let mut lists = vec![(None, String::new(), list(json!({})).await?)];
    // An older Mandor can't list its profiles; its default one will do.
    let profiles = api
        .invoke_on(machine, "get_profiles", json!({}))
        .await
        .unwrap_or_default();
    for p in profiles.as_array().into_iter().flatten() {
        let Some(id) = p["id"].as_str().filter(|id| !id.is_empty()) else {
            continue;
        };
        let name = p["name"].as_str().unwrap_or("Profile").to_owned();
        lists.push((
            Some(id.to_owned()),
            name,
            list(json!({ "profileId": id })).await?,
        ));
    }
    Ok(lists)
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
    /// The sessions side by side, the current one among them; empty when there is only that.
    pub split: Vec<SessionRef>,
    /// Those of the last time, until the sessions are known.
    split_before: Vec<SessionRef>,
    /// The session on screen the last time, until it is known.
    current_before: Option<SessionRef>,
    pub sidebar_open: bool,
    pub shown: Shown,
    pub chats: Chats,
    pub terminals: Terminals,
    pub start: Start,
    pub menu: Option<Menu>,
    /// The menu of a session or a group.
    pub context: Option<Context>,
    pub dialog: Option<Dialog>,
    /// The folder being picked, over all but an approval.
    pub picking: Option<Picking>,
    /// What gets another name in the sidebar.
    pub renaming: Option<(Target, TextEdit)>,
    /// The row of the sidebar that the pointer is on.
    pointed: Option<Target>,
    /// Names of incognito sessions.
    own_names: HashMap<SessionRef, String>,
    /// The menu of a text or a text field.
    pub text_menu: Option<PopupMenuRequest>,
    pub prefs: Prefs,
    pub programs: Programs,
    /// The settings page, in place of a session.
    pub settings: Option<Page>,
    pub find: Option<Find>,
    /// The picture shown large, by its name in the conversation.
    pub viewing: Option<String>,
    /// The oldest is on screen.
    pub approvals: Vec<Approval>,
    approvals_heard: u64,
    /// The request on screen, by its number, and since when.
    approval_since: Option<(u64, f64)>,
    /// What this window, page or phone app was built from.
    pub built: Built,
    /// A newer Mandor is installed than the one running.
    pub update: bool,
    pub when_idle: Option<bool>,
    /// The user is in this window.
    focused: bool,
    pub zoom: f32,
    /// Where the look of the window is kept, and as what.
    kept: Option<(PathBuf, Look)>,
    /// The file with the colours of all windows, and the one of this window's title bar.
    colors: Option<PathBuf>,
    pub color: Option<usize>,
    /// Where what is dragged would land.
    pub landing: Option<(Target, Edge)>,
    /// What is dragged has left its own place.
    pub(crate) carried: bool,
    /// Files are held over this session.
    pub dropping: Option<SessionRef>,
    /// Decodes pictures off the window's thread.
    pub pictures: Option<Rc<ImageCache>>,
    /// The other computers set up on this one; `None` when this Mandor can't tell.
    pub machines: Option<Vec<Machine>>,
    pub computers: computers::Computers,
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
    pub gallery: Option<fn(&App, &mut Cx<App>) -> El>,
    /// The computers whose lists are being read, and whether to read them again after.
    loading: HashMap<Option<String>, bool>,
    next_tick: f64,
    next_second: f64,
    said: Option<Said>,
    /// What is selected in a conversation is copied at once.
    pub copy_on_select: bool,
    /// What the computer that a phone is connected to calls itself.
    pub(crate) host: String,
    /// There is no desktop around the app.
    pub phone: bool,
    /// It is used with fingers, and the keyboard is on the screen: no Escape, no Tab.
    pub touch: bool,
    /// The app is a page of a browser.
    page: Option<page::Page>,
    /// The session of a notification, until it is known.
    told: Option<String>,
    /// What another app gave, until a session is chosen for it.
    sharing: Option<Shared>,
    /// What a phone's program does for notifications, and how it is with them.
    device: Option<&'static dyn Device>,
    /// Reads QR codes, where there is a camera for it.
    scanner: Option<&'static dyn Scanner>,
    camera: Option<&'static dyn Camera>,
    registered: Option<Registration>,
    /// The sessions on screen that `device` was told last.
    on_device: Vec<String>,
    /// Which Mandor to talk to is being asked.
    pub connecting: Option<Connecting>,
    /// The window goes to the tray when it is closed.
    pub tray: bool,
    show_tray: Option<Box<dyn Fn(bool)>>,
    /// The window is closed, and in the tray.
    hidden: Cell<bool>,
    /// What the window is about, when it doesn't show everything.
    pub only: Option<Only>,
    /// That is gone, and the window goes with it.
    over: bool,
    /// The current session and all of those that were in front at the last poll.
    was_in_front: (Option<SessionRef>, Vec<SessionRef>),
    /// The sessions the bell has rung for and that weren't seen since.
    rung: HashSet<SessionRef>,
    /// The user has put the update off.
    /// Where sessions work now, as far as it was asked for.
    pub locations: HashMap<SessionRef, Location>,
    /// The link in a conversation that the pointer is on.
    pub over_link: Option<String>,
    /// It is on a selected part of that.
    link_selected: bool,
    /// The words of that, and what is under the pointer while it is dragged.
    link_drawn: Option<(String, Option<DragImage>)>,
    /// What is under the pointer while the selected text is dragged.
    selection_drawn: Option<window::SelectionDrawn>,
    /// The Mandor to talk to is the one on this computer, so it can be started.
    pub own_mandor: bool,
    /// It was started and isn't there yet.
    pub starting: bool,
    frame: Option<Frame>,
    /// The window as last drawn, for where the system doesn't tell its place.
    drawn: Cell<Option<Frame>>,
    title: String,
    /// For the clipboard, at the next poll.
    to_copy: Option<String>,
    /// The session on screen takes the keyboard at the next poll.
    focus_soon: bool,
    /// A web page to open, at the next poll.
    to_open: Option<String>,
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
            split: Vec::new(),
            split_before: Vec::new(),
            current_before: None,
            sidebar_open: true,
            shown: Shown::List,
            chats: Chats::default(),
            terminals: Terminals::default(),
            start: Start::default(),
            menu: None,
            context: None,
            dialog: None,
            picking: None,
            renaming: None,
            pointed: None,
            own_names: HashMap::new(),
            text_menu: None,
            prefs: Prefs::default(),
            programs: Programs::default(),
            settings: None,
            find: None,
            viewing: None,
            approvals: Vec::new(),
            approvals_heard: 0,
            approval_since: None,
            built: Built::default(),
            update: false,
            when_idle: None,
            focused: true,
            zoom: 1.0,
            kept: None,
            colors: None,
            color: None,
            landing: None,
            carried: false,
            dropping: None,
            pictures: None,
            machines: None,
            computers: computers::Computers::default(),
            trouble: None,
            collapsed: HashSet::new(),
            themes: builtin(),
            theme: DEFAULT_THEME.into(),
            fixed_theme: None,
            clock_ms: None,
            gallery: None,
            loading: HashMap::new(),
            next_tick: 0.0,
            next_second: 0.0,
            said: None,
            copy_on_select: false,
            host: String::new(),
            phone: false,
            touch: false,
            page: None,
            told: None,
            sharing: None,
            device: None,
            scanner: None,
            camera: None,
            registered: None,
            on_device: Vec::new(),
            connecting: None,
            tray: false,
            show_tray: None,
            hidden: Cell::new(false),
            only: None,
            over: false,
            was_in_front: Default::default(),
            rung: HashSet::new(),
            locations: HashMap::new(),
            over_link: None,
            link_selected: false,
            link_drawn: None,
            selection_drawn: None,
            own_mandor: false,
            starting: false,
            frame: None,
            drawn: Cell::new(None),
            title: String::new(),
            to_copy: None,
            focus_soon: false,
            to_open: None,
        }
    }

    pub fn start(&mut self, waker: Waker) {
        self.pictures = Some(Rc::new(ImageCache::new(waker.clone())));
        let _ = self.link.waker.set(waker);
        if self.phone && self.link.api.is_none() && !self.is_made_up() {
            self.find_access();
        }
        self.listen();
    }

    fn listen(&mut self) {
        self.restore_drafts();
        let Some(api) = &self.link.api else { return };
        let (events, connects, losses) = (self.link.clone(), self.link.clone(), self.link.clone());
        api.start_events(
            move |ev| events.post(Msg::Server(None, ev)),
            move || connects.post(Msg::Connected(None)),
            move |why| losses.post(Msg::Lost(None, lost_words(why))),
        );
        self.load(None);
        self.load_store();
        if self.phone {
            self.load_computers();
        }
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
                self.look_for_update();
                changed = true;
            }
            tx.wake_after(Duration::from_secs_f64(self.next_tick - clock));
        }
        changed |= self.keep_finding(changed, tx);
        if changed {
            self.fetch_shown();
        }
        self.keep_look();
        self.name_window(tx);
        self.redraw_selection(tx);
        if self.over {
            tx.quit();
        }
        self.open_pages(tx);
        self.follow_history(tx);
        self.follow_front();
        self.show_device();
        if let Some(left) = self.watch_login(clock) {
            tx.wake_after(Duration::from_secs_f64(left));
        }
        changed |= self.count_seconds(clock, tx);
        if let Some(text) = self.to_copy.take() {
            tx.copy(text);
        }
        if std::mem::take(&mut self.focus_soon) {
            self.focus_main(tx);
        }
        if let Some(said) = &mut self.said {
            let stays = if said.error { SAID_ERROR } else { SAID };
            let left = *said.until.get_or_insert(clock + stays) - clock;
            if left > 0.0 {
                tx.wake_after(Duration::from_secs_f64(left));
            } else {
                self.said = None;
                changed = true;
            }
        }
        changed
    }

    /// While claude works on screen, how long it has is worth a look every second.
    fn count_seconds(&mut self, clock: f64, tx: &mut Tx) -> bool {
        let busy = |at| self.conversation_of(at).is_some_and(|c| c.model.busy);
        if self.link.api.is_none() || self.hidden.get() || !self.panes().iter().any(busy) {
            return false;
        }
        let due = clock >= self.next_second;
        if due {
            self.next_second = clock + 1.0;
        }
        tx.wake_after(Duration::from_secs_f64(self.next_second - clock));
        due
    }

    pub fn copy(&mut self, text: &str, tx: &mut Tx) {
        tx.copy(text);
        self.say("Copied".into());
    }

    /// Shows a passing word.
    fn say(&mut self, words: String) {
        self.said = Some(Said {
            words,
            error: false,
            until: None,
        });
    }

    fn say_trouble(&mut self, words: String) {
        self.say(words);
        if let Some(said) = &mut self.said {
            said.error = true;
        }
    }

    pub fn said(&self) -> Option<&Said> {
        self.said.as_ref()
    }

    pub fn can_write(&self) -> bool {
        self.link.can_write()
    }

    fn receive(&mut self, msg: Msg) -> bool {
        match msg {
            Msg::Access(access, unkept) => self.take_access(access, unkept),
            Msg::NoAccess(why) => self.no_access(&why),
            Msg::Connected(Some(id)) => self.reached(&id),
            Msg::Lost(Some(id), why) => self.lost(&id, why),
            Msg::Computers(kept) => self.take_computers(kept),
            Msg::Computer(whom, access, host) => self.take_computer(whom, access, host),
            Msg::Same(pairs) => self.take_same(pairs),
            Msg::Located(at, location) => {
                let known = self.locations.insert(at, location.clone());
                known != Some(location)
            }
            Msg::Starting(starting) => {
                self.starting = starting && self.trouble.is_some();
                true
            }
            Msg::Connected(None) => {
                self.starting = false;
                self.load(None);
                self.load_store();
                self.load_machines();
                let phone = self.phone;
                self.reconnect(|at| at.place.machine.is_none() || !phone);
                self.report_viewing();
                self.load_approvals(None);
                self.read_missing_settings();
                self.look_for_host();
                self.look_for_update();
                self.look_for_when_idle();
                self.look_for_programs();
                self.look_for_push();
                if let Some(api) = &self.link.api {
                    self.subscribe(api.clone());
                }
                false
            }
            Msg::Lost(None, why) => {
                let new = self.trouble.as_ref() != Some(&why);
                self.trouble = Some(why);
                new
            }
            Msg::Server(from, ev) => self.on_event(from, &ev.name, &ev.payload),
            Msg::Lists(machine, result) => {
                if self.loading.remove(&machine) == Some(true) {
                    self.load(machine.clone());
                }
                match result {
                    Ok(lists) => {
                        set_lists(&mut self.sections, machine.as_ref(), lists);
                        self.keep_own_names();
                        if machine.is_none() {
                            self.trouble = None;
                        }
                        if machine.is_none() {
                            self.restore_split();
                        }
                        self.leave_out();
                        self.restore_current();
                        self.open_told_before(machine.as_deref());
                        self.settle_split();
                        self.keep_view();
                        self.see_current();
                    }
                    Err(e) if machine.is_none() => {
                        log::warn!("{e:#}");
                        self.trouble = Some(lost_words(&e));
                    }
                    Err(e) => log::warn!("{e:#}"),
                }
                true
            }
            Msg::Chat(at, msg) => self.chat_msg(at, *msg),
            Msg::Terminal(at, msg) => self.terminal_msg(&at, msg),
            Msg::Say(words) => {
                self.say(words);
                true
            }
            Msg::Trouble(words) => {
                self.say_trouble(words);
                true
            }
            Msg::OpenTold(id) => {
                self.open_told(&id);
                true
            }
            Msg::Device => self.device_changed(),
            Msg::Scanned(found) => self.scanned(found),
            Msg::Shot(at, taken) => {
                self.shot(at, taken);
                true
            }
            Msg::Push(push) => {
                self.push_changed(push);
                true
            }
            Msg::AskClose(at, worktree) => self.answer_close(at, worktree),
            Msg::Folder(what, folder) => self.folder_msg(what, *folder),
            Msg::Approvals(from, known, found) => self.take_approvals(from, &known, found),
            Msg::Update(there) => {
                let changed = there != self.update;
                self.update = there;
                changed
            }
            Msg::WhenIdle(on) => {
                let changed = on != self.when_idle;
                self.when_idle = on;
                changed
            }
            Msg::Settings(SettingsMsg::Added) => {
                self.reload_profiles();
                self.settings_msg(SettingsMsg::Added)
            }
            Msg::Settings(msg) => self.settings_msg(msg),
            Msg::Added(number, added) => {
                self.added(number, added);
                true
            }
            Msg::Start(visit, msg) => self.start_msg(visit, msg),
            Msg::Machines(Ok(list)) => {
                self.machines = Some(serde_json::from_value(list).unwrap_or_default());
                self.set_machines()
            }
            Msg::Store(Ok(store)) => self.apply_settings(&store["settings"]),
            // An older Mandor doesn't tell clients about its machines.
            Msg::Machines(Err(e)) | Msg::Store(Err(e)) => {
                log::warn!("{e:#}");
                false
            }
        }
    }

    /// An event from this computer's Mandor, or from the one on `machine`.
    fn on_event(&mut self, machine: Option<String>, name: &str, p: &Value) -> bool {
        match name {
            "session-status" => self.set_status(machine, p),
            "store-update" => {
                let settings =
                    machine.is_none() && p["profileId"].as_str().unwrap_or("").is_empty();
                self.load(machine);
                settings && self.apply_settings(&p["value"]["settings"])
            }
            "session-started" => {
                let changed = self.chat_process(machine.as_deref(), p, true)
                    | self.terminal_process(machine.as_deref(), p, true);
                self.load(machine);
                changed
            }
            "chat-exit" | "pty-exit" => {
                let changed = self.chat_process(machine.as_deref(), p, false)
                    | self.terminal_process(machine.as_deref(), p, false);
                self.load(machine);
                changed
            }
            "pty-output" => self.terminal_output(machine.as_deref(), p),
            "chat-event" => self.chat_events(machine.as_deref(), p),
            "chat-unsent" => self.chat_unsent(machine.as_deref(), p),
            "shown" => {
                let ids = p["ids"].as_array().into_iter().flatten();
                let ids: Vec<&str> = ids.filter_map(Value::as_str).collect();
                self.streams_shown(machine.as_deref(), &ids);
                self.terminals_shown(machine.as_deref(), &ids);
                false
            }
            // A phone has connections of its own.
            "machine-link" | "machine-event" if self.phone => false,
            "machines" if machine.is_none() => {
                for s in p["show"].as_array().into_iter().flatten() {
                    if let (Some(m), Some(id)) = (s["machine"].as_str(), s["session"].as_str()) {
                        self.streams_shown(Some(m), &[id]);
                        self.terminals_shown(Some(m), &[id]);
                    }
                }
                false
            }
            "limits" => {
                let profile = p["profileId"].as_str().filter(|id| !id.is_empty());
                let place = Place {
                    machine,
                    profile: profile.map(str::to_owned),
                };
                let limits = serde_json::from_value(p["limits"].clone()).ok();
                let section = self.sections.iter_mut().find(|s| s.place == place);
                section.is_some_and(|s| std::mem::replace(&mut s.list.limits, limits) != limits)
            }
            "approval-request" => self.add_approval(machine, p.clone()),
            "approval-closed" => self.drop_approval(machine.as_deref(), p["id"].as_u64()),
            "restart-when-idle" if machine.is_none() => {
                let on = p["on"].as_bool();
                std::mem::replace(&mut self.when_idle, on) != on
            }
            "push-changed" if machine.is_none() => {
                self.look_for_devices();
                false
            }
            "machines-changed" if machine.is_none() => {
                self.load_machines();
                false
            }
            "machine-link" if machine.is_none() => {
                let why = p["error"].as_str().map(str::to_owned);
                let from = p["machine"].as_str();
                from.is_some_and(|m| self.set_link(m, p["connected"] == true, why))
            }
            "machine-event" if machine.is_none() => {
                let from = p["machine"].as_str().map(str::to_owned);
                let event = p["event"].as_str().filter(|e| *e != "shown");
                let (Some(from), Some(event)) = (from, event) else {
                    return false;
                };
                self.on_event(Some(from), event, &p["payload"])
            }
            _ => false,
        }
    }

    fn set_machines(&mut self) -> bool {
        let machines = self.all_machines();
        set_machines(&mut self.sections, &machines);
        let gone = |id: &String| machines.iter().all(|m| m.id != *id);
        self.approvals
            .retain(|a| !a.machine.as_ref().is_some_and(gone));
        self.leave_out();
        self.show_streams();
        self.compare();
        true
    }

    fn machine_ids(&self) -> Vec<String> {
        self.all_machines().into_iter().map(|m| m.id).collect()
    }

    fn set_link(&mut self, id: &str, connected: bool, why: Option<String>) -> bool {
        let own = |s: &&mut Section| s.place.machine.as_deref() == Some(id);
        let Some(section) = self.sections.iter_mut().find(own) else {
            return false;
        };
        let Some(h) = &mut section.heading else {
            return false;
        };
        let before = h.clone();
        h.note = if connected { "Connected" } else { "Offline" }.into();
        h.trouble = why;
        // An unreachable machine is tried again and again, with the same answer.
        let changed = *h != before;
        if connected {
            self.load(Some(id.to_owned()));
            self.load_approvals(Some(id.to_owned()));
        } else {
            // They couldn't be answered. It tells again once it is back.
            self.approvals.retain(|a| a.machine.as_deref() != Some(id));
        }
        changed
    }

    fn set_status(&mut self, machine: Option<String>, p: &Value) -> bool {
        let (Some(id), Some(status)) = (p["id"].as_str(), p["status"].as_str()) else {
            return false;
        };
        let now = self.now_ms();
        let own = self
            .sections
            .iter_mut()
            .filter(|s| s.place.machine == machine);
        let mut own = own.flat_map(|x| {
            let place = &x.place;
            x.list.sessions.iter_mut().map(move |s| (place, s))
        });
        let Some((place, s)) = own.find(|(_, s)| s.id == id) else {
            return false;
        };
        let wants = status == "needs-attention" && s.status != status;
        let rings = (wants && machine.is_none()).then(|| SessionRef {
            place: place.clone(),
            id: id.to_owned(),
        });
        // Resuming a session or having looked at it is no activity.
        if [status, &s.status].contains(&"working") {
            s.last_active_at = Some(now);
        }
        status.clone_into(&mut s.status);
        s.live = true;
        if let Some(tasks) = p["backgroundTasks"].as_u64() {
            s.background_tasks = tasks as usize;
        }
        let done = status == "idle" || status == "needs-attention";
        let ended = (done && s.kind == "terminal").then(|| SessionRef {
            place: place.clone(),
            id: id.to_owned(),
        });
        // `waiting` can change without the status, and older servers don't send it.
        match p["waiting"].as_bool() {
            Some(waiting) => s.waiting = waiting,
            None => self.load(machine),
        }
        if let Some(at) = ended.filter(|at| self.panes().contains(at)) {
            self.locate(&at);
        }
        if let Some(at) = rings {
            self.ring_for(at);
        }
        self.see_current();
        true
    }

    /// Reads a computer's lists, once at a time: a burst of events becomes at most one more.
    fn load(&mut self, machine: Option<String>) {
        let Some(api) = self.link.api.clone() else {
            return;
        };
        if let Some(again) = self.loading.get_mut(&machine) {
            *again = true;
            return;
        }
        self.loading.insert(machine.clone(), false);
        let link = self.link.clone();
        crate::task::run(async move || {
            let lists = read_lists(&api, machine.as_ref()).await;
            link.post(Msg::Lists(machine, lists));
        });
    }

    fn load_machines(&self) {
        self.link.call("machines_list", json!({}), |result| {
            Some(Msg::Machines(result))
        });
    }

    fn load_store(&self) {
        self.link
            .call("get_store", json!({}), |result| Some(Msg::Store(result)));
    }

    fn apply_settings(&mut self, settings: &Value) -> bool {
        self.keep_prefs(settings);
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
        if let Some(points) = settings["terminalFontSize"].as_f64() {
            self.terminals.points = points.clamp(6.0, 40.0) as f32;
        }
        self.recolor_terminals();
        true
    }

    fn theme(&self) -> &Theme {
        let id = self.fixed_theme.as_ref().unwrap_or(&self.theme);
        self.themes.get(id).unwrap_or(&self.themes[DEFAULT_THEME])
    }

    pub fn ui(&self, width: f32) -> Ui {
        Ui::new(self.theme(), width)
    }

    /// The same as it would be with the theme `id`.
    pub fn ui_in(&self, id: &str, ui: &Ui) -> Ui {
        let theme = self.themes.get(id).unwrap_or(&self.themes[DEFAULT_THEME]);
        Ui {
            narrow: ui.narrow,
            ..Ui::new(theme, 0.0)
        }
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
            query: &crate::typing::typed(&self.query),
            collapsed: &self.collapsed,
            current: self.current.as_ref(),
            seen: self.seen(),
            now_ms: self.now_ms(),
            own_name: &self.own_name(),
        };
        items(&self.sections, &view)
    }

    pub fn open(&mut self, at: SessionRef) {
        if self.settings.is_some() {
            self.close_settings();
        }
        if self.start.page {
            self.close_start();
        }
        if !self.split.contains(&at) {
            self.split.clear();
        }
        self.make_current(at);
        self.show_session();
    }

    fn make_current(&mut self, at: SessionRef) {
        self.current_before = None;
        self.find = None;
        self.viewing = None;
        self.chats.looked_at(&at);
        self.locate(&at);
        let from = self.current.replace(at);
        self.swap_draft(from);
        self.shown = Shown::Session;
    }

    /// Follows sessions that are shown the other way now.
    fn keep_view(&mut self) {
        let other = |at: &SessionRef| {
            let shown_as = match (self.terminal_of(at), self.conversation_of(at)) {
                (Some(_), _) => TERMINAL,
                (_, Some(_)) => COMPOSER,
                _ => return false,
            };
            self.field_of(at) != shown_as
        };
        if self.panes().iter().any(other) {
            self.show_session();
        }
    }

    /// The session in front has been seen, so its "finished" mark goes, everywhere.
    fn see_current(&mut self) {
        self.quiet_bell();
        let Some(at) = self.seen().cloned().filter(|_| self.focused) else {
            return;
        };
        let unseen = find(&self.sections, &at).is_some_and(|(_, s)| s.status == "needs-attention");
        if unseen {
            let args = json!({ "id": at.id });
            self.link.change_on(at.place.machine, "ack_attention", args);
        }
    }

    /// Mandor then notifies no device, so a phone in the hand doesn't count.
    fn at_computer(&self) -> bool {
        self.focused && !self.phone
    }

    /// Keeps the sessions on screen from being suspended for idling.
    fn report_viewing(&self) {
        let Some(api) = &self.link.api else { return };
        let shown_on = |machine: Option<&String>| -> Vec<&str> {
            let there = |at: &&SessionRef| at.place.machine.as_ref() == machine;
            let panes = self.in_front().iter().filter(there);
            let panes = panes.filter(|_| !self.hidden.get());
            panes.map(|at| at.id.as_str()).collect()
        };
        for m in self.machine_ids() {
            // A report is forgotten after a while, so none is needed on leaving.
            let ids = shown_on(Some(&m));
            if !ids.is_empty() {
                let args = json!({ "clientId": api.client_id(), "ids": ids });
                self.link.change_on(Some(m), "set_viewing", args);
            }
        }
        let ids = shown_on(None);
        self.link.change(
            "set_viewing",
            json!({ "clientId": api.client_id(), "ids": ids, "focused": self.at_computer() }),
        );
    }

    /// Folds or unfolds a machine or a profile.
    pub fn toggle_place(&mut self, key: &str) {
        if !self.collapsed.remove(key) {
            self.collapsed.insert(key.to_owned());
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    #[test]
    fn only_a_turn_makes_a_session_recent() {
        let mut app = demo::app();
        let at = demo::here("config");
        let mut told = |status: &str, clock| {
            app.clock_ms = Some(clock);
            let p = json!({ "id": at.id, "status": status, "waiting": false });
            app.on_event(None, "session-status", &p);
            app.session(&at).and_then(|s| s.1.last_active_at)
        };
        assert_eq!(told("working", 1), Some(1));
        assert_eq!(told("needs-attention", 2), Some(2));
        assert_eq!(told("idle", 3), Some(2), "it was only looked at");
        assert_eq!(told("idle", 4), Some(2));
        assert_eq!(told("working", 5), Some(5));
    }

    #[test]
    fn a_phone_in_the_hand_silences_nothing() {
        let mut app = demo::app();
        assert!(app.at_computer());
        app.on_phone();
        assert!(!app.at_computer());
    }
}
