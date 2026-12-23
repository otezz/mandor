//! Several sessions side by side. One of them is the current one: it has the keyboard, and
//! what is done in the window is done to it.

use rune::Tx;

use super::{App, Shown};
use crate::sessions::{Place, SessionRef, find};

const MOST: usize = 4;

/// The element that holds a session.
pub fn pane_key(at: &SessionRef) -> String {
    named("pane", at)
}

pub fn transcript_key(at: &SessionRef) -> String {
    named("transcript", at)
}

fn named(what: &str, at: &SessionRef) -> String {
    let machine = at.place.machine.as_deref().unwrap_or_default();
    let profile = at.place.profile.as_deref().unwrap_or_default();
    format!("{what}-{machine}-{profile}-{}", at.id)
}

impl App {
    /// The sessions on screen.
    pub fn panes(&self) -> &[SessionRef] {
        match &self.current {
            Some(_) if !self.split.is_empty() => &self.split,
            current => current.as_slice(),
        }
    }

    pub(super) fn on_screen(&self, at: &SessionRef) -> bool {
        self.panes().contains(at)
    }

    pub fn can_add_pane(&self, at: &SessionRef) -> bool {
        self.current.is_some() && !self.on_screen(at) && self.split.len() < MOST
    }

    /// Shows a session next to what is on screen, and moves to it.
    pub fn add_pane(&mut self, at: &SessionRef, tx: &mut Tx) {
        if !self.can_add_pane(at) {
            return;
        }
        if self.split.is_empty() {
            self.split.extend(self.current.clone());
        }
        self.split.push(at.clone());
        self.open(at.clone());
        self.focus_main(tx);
    }

    /// Takes a session off the screen; it goes on running.
    pub fn remove_pane(&mut self, at: &SessionRef, tx: &mut Tx) {
        self.split.retain(|p| p != at);
        self.settle_split();
        self.report_viewing();
        self.focus_main(tx);
    }

    /// The first of a group's sessions that aren't suspended.
    pub fn group_panes(&self, place: &Place, group: &str) -> Vec<SessionRef> {
        let section = self.sections.iter().find(|s| s.place == *place);
        let sessions = section.into_iter().flat_map(|s| &s.list.sessions);
        sessions
            .filter(|s| s.group_id.as_deref() == Some(group) && s.status != "suspended")
            .map(|s| SessionRef {
                place: place.clone(),
                id: s.id.clone(),
            })
            .take(MOST)
            .collect()
    }

    pub fn tile(&mut self, panes: Vec<SessionRef>, tx: &mut Tx) {
        let current = self.current.clone().filter(|at| panes.contains(at));
        let Some(first) = current.or_else(|| panes.first().cloned()) else {
            return;
        };
        self.split = panes;
        self.open(first);
        self.focus_main(tx);
    }

    /// Makes another session on screen the current one. Returns whether it wasn't yet.
    pub fn focus_pane(&mut self, at: &SessionRef) -> bool {
        if self.current.as_ref() == Some(at) || !self.on_screen(at) {
            return false;
        }
        self.make_current(at.clone());
        true
    }

    /// Gives the keyboard to the current session, or to the new session page.
    pub fn focus_main(&self, tx: &mut Tx) {
        match &self.current {
            Some(at) => tx.focus_when_shown_in(pane_key(at), self.main_field(), false),
            None => tx.focus_when_shown(self.main_field(), false),
        }
    }

    /// Drops the sessions that are gone. One alone is no split.
    pub(super) fn settle_split(&mut self) {
        if self.split.is_empty() {
            return;
        }
        let sections = &self.sections;
        self.split.retain(|at| find(sections, at).is_some());
        let gone = |at: &SessionRef| !self.split.contains(at);
        if self.current.as_ref().is_some_and(gone) {
            let mut looked_at = self.chats.recent.iter();
            let next = looked_at.find(|at| self.split.contains(at));
            if let Some(next) = next.or(self.split.first()).cloned() {
                self.make_current(next);
            }
        }
        if self.split.len() < 2 {
            self.split.clear();
        }
    }

    /// Puts the sessions of the last time side by side again, as far as they still run.
    /// Opens the session of the last time once its list is there, unless something else is open.
    pub(super) fn restore_current(&mut self) {
        let known = |at: &SessionRef| find(&self.sections, at).is_some();
        if self.current.is_none() && self.current_before.as_ref().is_some_and(known) {
            let at = self.current_before.take();
            at.into_iter().for_each(|at| self.make_current(at));
            self.show_session();
            self.shown = Shown::List;
        }
    }

    pub(super) fn restore_split(&mut self) {
        let mut panes = std::mem::take(&mut self.split_before);
        panes.retain(|at| find(&self.sections, at).is_some_and(|(_, s)| s.live));
        panes.truncate(MOST);
        if self.current.is_some() || panes.len() < 2 {
            return;
        }
        let before = self.current_before.take().filter(|at| panes.contains(at));
        let first = before.unwrap_or_else(|| panes[0].clone());
        self.split = panes;
        self.open(first);
        self.shown = Shown::List;
    }
}
