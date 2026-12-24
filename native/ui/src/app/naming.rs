//! Naming sessions and groups: in their row of the sidebar, or in a dialog without it.

use rune::Tx;
use rune::edit::TextEdit;
use serde_json::json;

use super::menus::profiled;
use super::start::StartMsg;
use super::{App, Dialog, Msg, Target};
use crate::sessions::{Item, Place};

/// The line of a dialog to write a name in, and the one in the sidebar.
pub const NAME: &str = "rename";
pub const NAME_HERE: &str = "rename-here";

/// What goes into a new group at once.
#[derive(Clone, Debug, PartialEq)]
pub enum Joins {
    Nothing,
    Session(String),
    /// The session that the page is about to start.
    Start,
}

impl App {
    pub fn dialog_name(&mut self) -> &mut TextEdit {
        match &mut self.dialog {
            Some(Dialog::Rename(_, name) | Dialog::NewGroup(_, _, name)) => name,
            _ => &mut self.start.name,
        }
    }

    pub fn name_here(&mut self) -> &mut TextEdit {
        match &mut self.renaming {
            Some((_, name)) => name,
            None => &mut self.query,
        }
    }

    fn name_of(&self, target: &Target) -> Option<&str> {
        match target {
            Target::Session(at) => self.session(at).map(|(_, s)| s.title()),
            Target::Group(place, id) => {
                let group = self.group(place, id.as_ref()?)?;
                Some(&group.name)
            }
        }
    }

    /// Whether the sidebar shows a row for it.
    fn listed(&self, target: &Target) -> bool {
        self.sidebar_open
            && !self.is_narrow()
            && self.items().iter().any(|item| match (item, target) {
                (Item::Session(s), Target::Session(at)) => s.at == *at,
                (Item::Group(g), Target::Group(place, id)) => g.place == *place && g.id == *id,
                _ => false,
            })
    }

    pub fn ask_name(&mut self, target: Target, tx: &mut Tx) {
        let Some(name) = self.name_of(&target).map(TextEdit::new) else {
            return;
        };
        self.context = None;
        if self.listed(&target) {
            self.renaming = Some((target, name));
            tx.focus_when_shown(NAME_HERE, false);
        } else {
            self.dialog = Some(Dialog::Rename(target, name));
            tx.focus_when_shown(NAME, false);
        }
    }

    /// Renames what the pointer is on in the sidebar, or the session on screen.
    pub fn name_pointed(&mut self, tx: &mut Tx) -> bool {
        let pointed = self.pointed.clone();
        let pointed = pointed.filter(|t| self.name_of(t).is_some() && self.listed(t));
        let current = || self.current.clone().map(Target::Session);
        let Some(target) = pointed.or_else(current) else {
            return false;
        };
        self.ask_name(target, tx);
        true
    }

    /// The pointer came onto a row or left it.
    pub fn point_at(&mut self, target: &Target, over: bool, tx: &mut Tx) {
        tx.live_only();
        if over {
            self.pointed = Some(target.clone());
        } else if self.pointed.as_ref() == Some(target) {
            self.pointed = None;
        }
    }

    /// Ends naming in the sidebar, with the name taken or left as it was.
    pub fn end_naming(&mut self, take: bool, tx: &mut Tx) {
        let Some((target, name)) = self.renaming.take() else {
            return;
        };
        if take && self.name_of(&target) != Some(name.text.trim()) {
            self.rename(&target, name.text.trim());
        }
        self.focus_main(tx);
    }

    pub fn ask_new_group(&mut self, place: Place, joins: Joins, tx: &mut Tx) {
        self.menu = None;
        self.dialog = Some(Dialog::NewGroup(place, joins, TextEdit::new("")));
        tx.focus_when_shown(NAME, false);
    }

    fn rename(&mut self, target: &Target, name: &str) {
        if name.is_empty() {
            return;
        }
        let (command, id) = match target {
            Target::Session(at) => {
                if self.session(at).is_some_and(|(_, s)| s.incognito) {
                    self.own_names.insert(at.clone(), name.to_owned());
                    return self.keep_own_names();
                }
                ("session_update", &at.id)
            }
            Target::Group(_, Some(id)) => ("group_update", id),
            Target::Group(_, None) => return,
        };
        let args = json!({ "id": id, "patch": { "name": name } });
        self.act_simply(target.place(), command, args);
    }

    /// Nothing of an incognito session is saved, so its name is kept by this window.
    pub(super) fn keep_own_names(&mut self) {
        for section in &mut self.sections {
            for s in &mut section.list.sessions {
                let own = self
                    .own_names
                    .iter()
                    .find(|(at, _)| at.id == s.id && at.place == section.place);
                if let Some((_, name)) = own {
                    name.clone_into(&mut s.name);
                }
            }
        }
    }

    /// Takes the name that was written in the dialog.
    pub fn take_name(&mut self) {
        match self.dialog.take() {
            Some(Dialog::Rename(target, name)) => self.rename(&target, name.text.trim()),
            Some(Dialog::NewGroup(place, joins, name)) => {
                let name = Some(name.text.trim().to_owned()).filter(|n| !n.is_empty());
                let visit = self.start.visit;
                self.act(&place, async move |api, place| {
                    let machine = place.machine.as_ref();
                    let args = profiled(place, json!({ "name": name }));
                    let group = api.invoke_on(machine, "group_create", args).await?;
                    match joins {
                        Joins::Nothing => Ok(None),
                        Joins::Session(id) => {
                            let args = json!({ "id": id, "groupId": group["id"] });
                            api.invoke_on(machine, "session_move", profiled(place, args))
                                .await?;
                            Ok(None)
                        }
                        Joins::Start => {
                            let group = serde_json::from_value(group)?;
                            Ok(Some(Msg::Start(visit, StartMsg::Group(group))))
                        }
                    }
                });
            }
            other => self.dialog = other,
        }
    }
}
