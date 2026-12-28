//! A window about one session, one profile or one machine, next to the one with everything.

#[cfg(not(target_arch = "wasm32"))]
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use super::{App, Msg, Shown};
use crate::sessions::{Filter, Place, SessionRef, find};

/// Tells a program it starts which window it is.
#[cfg(not(target_arch = "wasm32"))]
const WINDOW: &str = "MANDOR_WINDOW";

/// The same for a tab of a browser, in its address.
#[cfg(target_arch = "wasm32")]
const WINDOW: &str = "#window=";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Only {
    Session(SessionRef),
    /// A machine with all its profiles, or one profile.
    Place(Place),
}

impl Only {
    /// What this program was started for, if not for everything.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn asked_for() -> Option<Self> {
        serde_json::from_str(&std::env::var(WINDOW).ok()?).ok()
    }

    #[cfg(target_arch = "wasm32")]
    pub fn asked_for() -> Option<Self> {
        let hash = web_sys::window()?.location().hash().ok()?;
        let which = js_sys::decode_uri_component(hash.strip_prefix(WINDOW)?).ok()?;
        serde_json::from_str(&String::from(which)).ok()
    }

    pub fn size(&self) -> (f32, f32) {
        match self {
            Self::Session(_) => (860.0, 760.0),
            Self::Place(_) => (1240.0, 800.0),
        }
    }

    fn holds(&self, place: &Place) -> bool {
        match self {
            Self::Session(at) => at.place == *place,
            Self::Place(p) if p.profile.is_none() => p.machine == place.machine,
            Self::Place(p) => p == place,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// This program, also after a newer one took its place on disk.
fn this_program() -> std::io::Result<std::path::PathBuf> {
    let path = std::env::current_exe()?;
    let replaced = path.to_str().and_then(|p| p.strip_suffix(" (deleted)"));
    Ok(replaced.map_or(path.clone(), Into::into))
}

impl App {
    /// Has the window show `only` that, and keep nothing of how it looks.
    pub fn limit_to(&mut self, only: Only) {
        self.kept = None;
        self.tray = false;
        self.split_before.clear();
        self.filter = Filter::All;
        self.current_before = match &only {
            Only::Session(at) => Some(at.clone()),
            Only::Place(_) => None,
        };
        self.sidebar_open = true;
        self.only = Some(only);
        self.find_color();
        self.leave_out();
    }

    /// Opens a tab for that.
    #[cfg(target_arch = "wasm32")]
    pub fn pop_out(&mut self, what: &Only) {
        let which = serde_json::to_string(what).unwrap_or_default();
        let which = js_sys::encode_uri_component(&which);
        let page = self.address().unwrap_or_default();
        if let Err(e) = rune::web::open_url(&format!("{page}/{WINDOW}{which}")) {
            let why = format!("No tab can be opened: {e}");
            self.link.post(Msg::Trouble(why));
        }
    }

    /// Opens another window for that, as a program of its own.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn pop_out(&mut self, what: &Only) {
        let which = serde_json::to_string(what).unwrap_or_default();
        let started = this_program().and_then(|program| {
            let mut run = Command::new(program);
            run.env(WINDOW, which).stdin(Stdio::null()).spawn()
        });
        let link = self.link.clone();
        match started {
            Ok(mut window) => crate::task::run(async move || drop(window.wait())),
            Err(e) => link.post(Msg::Trouble(format!("No window can be opened: {e}"))),
        }
    }

    /// The window is about one session.
    pub fn only_session(&self) -> bool {
        matches!(self.only, Some(Only::Session(_)))
    }

    /// The name of the one place the window shows.
    pub(super) fn only_place(&self) -> Option<&str> {
        let Some(Only::Place(place)) = &self.only else {
            return None;
        };
        let section = self.sections.iter().find(|s| s.place == *place)?;
        Some(&section.heading.as_ref()?.name)
    }

    /// Where something new goes when nothing says so.
    pub(super) fn or_only(&self, place: Place) -> Place {
        match &self.only {
            Some(Only::Place(own)) if place == Place::default() => own.clone(),
            _ => place,
        }
    }

    /// After the lists were read: hides what the window isn't about, and ends it when that is
    /// gone.
    pub(super) fn leave_out(&mut self) {
        let Some(only) = &self.only else { return };
        for s in &mut self.sections {
            s.left_out = !only.holds(&s.place);
        }
        if let Only::Session(at) = only
            && self.current.as_ref() == Some(at)
            && find(&self.sections, at).is_none()
        {
            self.over = true;
        }
        if self.only_session() {
            self.shown = Shown::Session;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;
    use crate::sessions::{Item, attention};

    fn place(machine: Option<&str>, profile: Option<&str>) -> Place {
        Place {
            machine: machine.map(str::to_owned),
            profile: profile.map(str::to_owned),
        }
    }

    #[test]
    fn a_machine_comes_with_its_profiles() {
        let all = Only::Place(place(Some("studio"), None));
        assert!(all.holds(&place(Some("studio"), None)));
        assert!(all.holds(&place(Some("studio"), Some("p1"))));
        assert!(!all.holds(&Place::default()));
        let one = Only::Place(place(None, Some("p1")));
        assert!(one.holds(&place(None, Some("p1"))) && !one.holds(&Place::default()));
    }

    #[test]
    fn a_window_for_a_machine_lists_and_starts_there_only() {
        let mut app = demo::app();
        let there = app.sections.iter().find(|s| s.place.machine.is_some());
        let there = there.unwrap().place.clone();
        app.limit_to(Only::Place(there.clone()));
        let elsewhere = |i: &Item| match i {
            Item::Session(s) => s.at.place.machine != there.machine,
            Item::Group(g) => g.place.machine != there.machine,
            _ => false,
        };
        assert!(!app.items().iter().any(elsewhere));
        let found = attention(&app.sections, None);
        assert!(found.iter().all(|a| a.at.place.machine == there.machine));
        assert_eq!(app.or_only(Place::default()), there);
    }

    #[test]
    fn a_window_for_a_session_ends_with_it() {
        let mut app = demo::app();
        app.current = None;
        app.limit_to(Only::Session(demo::here("titles")));
        app.restore_current();
        assert_eq!(app.current, Some(demo::here("titles")));
        app.leave_out();
        assert!(!app.over);
        app.sections[0].list.sessions.retain(|s| s.id != "titles");
        app.leave_out();
        assert!(app.over);
    }
}
