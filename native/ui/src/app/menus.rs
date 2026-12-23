//! What can be done to a session or a group: their menus, and the dialogs these open.

use rune::edit::TextEdit;
use rune::{PopupMenuRequest, Tx};
use serde::Deserialize;
use serde_json::{Value, json};

use super::mcp::Servers;
use super::settings::{Confirm, GroupEdit};
use super::terminals::TERMINAL;
use super::{App, COMPOSER, Msg, Shown, pane_key};
use crate::api::Api;
use crate::sessions::{
    Group, Item, Place, RowState, Section, Session, SessionRef, SessionRow, find,
};
use crate::start::Folder;

/// The line to write a name in.
pub const NAME: &str = "rename";

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Session(SessionRef),
    /// A group, or `None` for what is in no group.
    Group(Place, Option<String>),
}

impl Target {
    pub fn place(&self) -> &Place {
        match self {
            Self::Session(at) => &at.place,
            Self::Group(place, _) => place,
        }
    }
}

/// Where a menu opens.
#[derive(Clone, Debug, PartialEq)]
pub enum From {
    Point(f32, f32),
    /// Under what is keyed so.
    Key(&'static str),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Context {
    pub target: Target,
    pub from: From,
    /// Choosing the group a session moves to.
    pub moving: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Worktree {
    pub path: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub dirty: bool,
}

pub enum Dialog {
    Rename(Target, TextEdit),
    /// A group to be made, for a session to move into if given.
    NewGroup(Place, Option<String>, TextEdit),
    Close {
        at: SessionRef,
        worktree: Option<Worktree>,
        /// Whether the worktree goes too.
        remove: bool,
    },
    /// The MCP servers of the session on screen.
    Servers(Servers),
    Confirm(Confirm),
    /// Which earlier session to go on with, from `App::start`.
    Earlier,
    Group(GroupEdit),
    /// The folder new sessions start in.
    DefaultFolder(Folder),
    /// The folder whose sessions join a group.
    GroupFolder(Place, String, Folder),
}

fn named(text: &str) -> TextEdit {
    TextEdit::new(text)
}

fn profiled(place: &Place, mut args: Value) -> Value {
    if let Some(profile) = &place.profile {
        args["profileId"] = json!(profile);
    }
    args
}

impl App {
    /// Rune asks for the menu of a text or a text field where the system has none to show.
    pub fn open_text_menu(&mut self, menu: PopupMenuRequest, _: &mut Tx) {
        self.text_menu = Some(menu);
    }

    /// Does what `id` stands for in that menu, or nothing.
    pub fn close_text_menu(&mut self, id: Option<&str>, tx: &mut Tx) {
        self.text_menu = None;
        tx.resolve_popup_menu(id);
    }

    /// Copies a whole entry of the conversation on screen.
    pub fn copy_entry(&mut self, id: u64, tx: &mut Tx) {
        let mut entries = self
            .conversation()
            .into_iter()
            .flat_map(|c| &c.model.entries);
        let text = entries.find(|e| e.id == id).and_then(|e| e.kind.said());
        if let Some(text) = text.map(str::to_owned) {
            self.copy(&text, tx);
        }
    }

    pub fn open_context(&mut self, target: Target, from: From) {
        self.menu = None;
        self.context = Some(Context {
            target,
            from,
            moving: false,
        });
    }

    pub fn session(&self, at: &SessionRef) -> Option<(&Section, &Session)> {
        find(&self.sections, at)
    }

    pub fn group(&self, place: &Place, id: &str) -> Option<&Group> {
        let section = self.sections.iter().find(|s| s.place == *place)?;
        section.list.groups.iter().find(|g| g.id == id)
    }

    /// Does something on the computer of `place`, off the window's thread; a failure is said.
    pub(super) fn act(
        &mut self,
        place: &Place,
        work: impl FnOnce(&Api, &Place) -> anyhow::Result<Option<Msg>> + Send + 'static,
    ) {
        if !self.link.can_write() {
            self.say_trouble("This window only looks, it changes nothing".into());
            return;
        }
        let place = place.clone();
        self.link.work(move |link, api| match work(api, &place) {
            Ok(Some(msg)) => link.post(msg),
            Ok(None) => {}
            Err(e) => link.post(Msg::Trouble(format!("{e:#}"))),
        });
    }

    pub(super) fn act_simply(&mut self, place: &Place, command: &'static str, args: Value) {
        self.act(place, move |api, place| {
            api.invoke_on(place.machine.as_ref(), command, profiled(place, args))?;
            Ok(None)
        });
    }

    pub fn on_session(&mut self, at: &SessionRef, command: &'static str) {
        self.act_simply(&at.place, command, json!({ "id": at.id }));
    }

    pub fn update_session(&mut self, at: &SessionRef, patch: Value) {
        let args = json!({ "id": at.id, "patch": patch });
        self.act_simply(&at.place, "session_update", args);
    }

    /// Stops and starts it again, or starts it when it doesn't run.
    pub fn restart_session(&mut self, at: &SessionRef) {
        let live = self.session(at).is_some_and(|(_, s)| s.live);
        let command = if live {
            "session_restart"
        } else {
            "session_resume"
        };
        self.on_session(at, command);
    }

    pub fn switch_view(&mut self, at: &SessionRef, tx: &mut Tx) {
        let Some((_, s)) = self.session(at) else {
            return;
        };
        let (kind, field) = if s.kind == "terminal" {
            ("chat", COMPOSER)
        } else {
            ("terminal", TERMINAL)
        };
        if self.current.as_ref() == Some(at) {
            tx.focus_when_shown_in(pane_key(at), field, false);
        }
        let args = json!({ "id": at.id, "kind": kind });
        self.act_simply(&at.place, "session_restart", args);
    }

    /// Shows the session in the Claude app too.
    pub fn enable_remote(&mut self, at: &SessionRef) {
        let terminal = self.session(at).is_some_and(|(_, s)| s.kind == "terminal");
        let (command, args) = if terminal {
            let args = json!({ "id": at.id, "data": "/remote-control\r" });
            ("write_pty", args)
        } else {
            let request = json!({ "subtype": "remote_control", "enabled": true });
            let args = json!({ "id": at.id, "request": request });
            ("chat_control", args)
        };
        self.act_simply(&at.place, command, args);
    }

    /// `with` its "editor" or its "terminal".
    pub fn open_folder(&mut self, at: &SessionRef, with: &'static str) {
        let args = json!({ "id": at.id, "with": with });
        self.act_simply(&at.place, "open_session_folder", args);
    }

    pub fn copy_id(&mut self, at: &SessionRef, tx: &mut Tx) {
        tx.copy(at.id.clone());
        self.say("Copied the session ID".into());
    }

    pub fn move_to(&mut self, at: &SessionRef, group: Option<&str>) {
        let args = json!({ "id": at.id, "groupId": group });
        self.act_simply(&at.place, "session_move", args);
    }

    pub fn delete_group(&mut self, place: &Place, id: &str) {
        self.act_simply(place, "group_delete", json!({ "id": id }));
    }

    pub fn dialog_name(&mut self) -> &mut TextEdit {
        match &mut self.dialog {
            Some(Dialog::Rename(_, name) | Dialog::NewGroup(_, _, name)) => name,
            _ => &mut self.start.name,
        }
    }

    pub fn ask_name(&mut self, target: Target, tx: &mut Tx) {
        let name = match &target {
            Target::Session(at) => {
                let session = self.session(at).filter(|(_, s)| !s.incognito);
                session.map(|(_, s)| s.title())
            }
            Target::Group(place, id) => {
                let group = id.as_ref().and_then(|id| self.group(place, id));
                group.map(|g| g.name.as_str())
            }
        };
        let Some(name) = name else { return };
        let name = named(name);
        self.dialog = Some(Dialog::Rename(target, name));
        tx.focus_when_shown(NAME, false);
    }

    pub fn ask_new_group_plainly(&mut self, place: Place) {
        self.dialog = Some(Dialog::NewGroup(place, None, named("")));
    }

    pub fn ask_new_group(&mut self, place: Place, session: Option<String>, tx: &mut Tx) {
        self.dialog = Some(Dialog::NewGroup(place, session, named("")));
        tx.focus_when_shown(NAME, false);
    }

    /// Takes the name that was written.
    pub fn take_name(&mut self) {
        match self.dialog.take() {
            Some(Dialog::Rename(target, name)) => {
                let name = name.text.trim();
                if name.is_empty() {
                    return;
                }
                let (command, id) = match &target {
                    Target::Session(at) => ("session_update", &at.id),
                    Target::Group(_, Some(id)) => ("group_update", id),
                    Target::Group(_, None) => return,
                };
                let args = json!({ "id": id, "patch": { "name": name } });
                self.act_simply(target.place(), command, args);
            }
            Some(Dialog::NewGroup(place, session, name)) => {
                let name = Some(name.text.trim().to_owned()).filter(|n| !n.is_empty());
                self.act(&place, move |api, place| {
                    let machine = place.machine.as_ref();
                    let args = profiled(place, json!({ "name": name }));
                    let group = api.invoke_on(machine, "group_create", args)?;
                    if let Some(id) = session {
                        let args = profiled(place, json!({ "id": id, "groupId": group["id"] }));
                        api.invoke_on(machine, "session_move", args)?;
                    }
                    Ok(None)
                });
            }
            other => self.dialog = other,
        }
    }

    /// Looks for a worktree that could go with it, then asks.
    pub fn ask_close(&mut self, at: &SessionRef) {
        let session = at.clone();
        self.act(&at.place, move |api, place| {
            let args = profiled(place, json!({ "id": session.id }));
            let worktree = api
                .invoke_on(place.machine.as_ref(), "session_worktree", args)
                .ok()
                .and_then(|w| serde_json::from_value(w).ok());
            Ok(Some(Msg::AskClose(session, worktree)))
        });
    }

    pub(super) fn answer_close(&mut self, at: SessionRef, worktree: Option<Worktree>) -> bool {
        let Some((_, s)) = self.session(&at) else {
            return false;
        };
        let nothing_lost = !s.live && worktree.is_none() && at.place.machine.is_none();
        self.dialog = Some(Dialog::Close {
            at,
            worktree,
            remove: false,
        });
        if nothing_lost {
            self.close_session();
        }
        true
    }

    /// Closes the session the dialog is about.
    pub fn close_session(&mut self) {
        let Some(Dialog::Close {
            at,
            worktree,
            remove,
        }) = self.dialog.take()
        else {
            return;
        };
        self.split.retain(|p| *p != at);
        if self.current.as_ref() == Some(&at) {
            match self.split.is_empty() {
                true => self.leave(),
                false => self.settle_split(),
            }
        }
        let worktree = worktree.filter(|w| remove && !w.dirty);
        self.act(&at.place.clone(), move |api, place| {
            let machine = place.machine.as_ref();
            let args = profiled(place, json!({ "id": at.id }));
            api.invoke_on(machine, "session_close", args)?;
            let Some(w) = worktree else { return Ok(None) };
            let removed = api.invoke_on(machine, "remove_worktree", json!({ "path": w.path }));
            Ok(Some(Msg::Say(match removed {
                Ok(_) => format!("Removed the worktree {}", w.path),
                Err(e) => format!("The worktree is still there: {e:#}"),
            })))
        });
    }

    /// From a session that goes away to the next one that runs, or the empty panel.
    fn leave(&mut self) {
        if let Some(next) = self.next_running() {
            self.make_current(next);
            self.show_session();
            self.shown = Shown::List;
            return;
        }
        let from = self.current.take();
        self.swap_draft(from);
        self.shown = Shown::List;
        self.report_viewing();
    }

    /// The one after the current one in the sidebar, or else the one before it. One that wants
    /// a look is left for the user to open: it would count as seen.
    fn next_running(&self) -> Option<SessionRef> {
        let rows = self.items().into_iter().filter_map(|i| match i {
            Item::Session(s) => Some(s),
            _ => None,
        });
        let rows: Vec<_> = rows.collect();
        let at = rows.iter().position(|s| s.current).unwrap_or(0);
        let (above, below) = rows.split_at(at);
        let runs = |s: &&SessionRow| {
            let calm = matches!(s.state, RowState::Idle | RowState::Working);
            calm && self.current.as_ref() != Some(&s.at)
        };
        let next = below.iter().find(runs).or(above.iter().rev().find(runs));
        next.map(|s| s.at.clone())
    }

    /// Stops it for now, and goes on with another one if it was on screen alone.
    pub fn suspend(&mut self, at: &SessionRef) {
        self.on_session(at, "session_suspend");
        if self.split.is_empty()
            && self.current.as_ref() == Some(at)
            && self.next_running().is_some()
        {
            self.leave();
        }
    }

    pub fn open_url(&mut self, url: &str, tx: &mut Tx) {
        if let Err(e) = tx.open_url(url) {
            self.say_trouble(format!("The link can't be opened: {e}"));
        }
    }

    pub fn browse_group_folder(&mut self, place: &Place, id: &str, path: Option<&str>) {
        let (id, path) = (id.to_owned(), path.map(str::to_owned));
        self.act(place, move |api, place| {
            let args = json!({ "path": path });
            let folder = api.invoke_on(place.machine.as_ref(), "browse_dir", args)?;
            let folder = serde_json::from_value(folder)?;
            Ok(Some(Msg::GroupFolder(place.clone(), id, folder)))
        });
    }

    pub fn take_group_folder(&mut self) {
        if let Some(Dialog::GroupFolder(place, id, folder)) = self.dialog.take() {
            let args = json!({ "id": id, "patch": { "dir": folder.path } });
            self.act_simply(&place, "group_update", args);
        }
    }
}
