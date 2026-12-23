//! The window itself: its focus, its size of things, its shortcuts, and what it remembers.

use std::collections::HashSet;
use std::path::PathBuf;

use rune::{Key, KeyEvent, Tx};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{App, Msg, Target};
use crate::sessions::{Filter, Place, SessionRef};

const ZOOMS: [f32; 11] = [0.5, 0.67, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5];

/// What the window looks like, kept for the next time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Look {
    pub zoom: f32,
    pub sidebar_open: bool,
    pub filter: Filter,
    pub split: Vec<SessionRef>,
    pub current: Option<SessionRef>,
    /// The groups and places folded in this window only.
    pub collapsed: HashSet<String>,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            sidebar_open: true,
            filter: Filter::All,
            split: Vec::new(),
            current: None,
            collapsed: HashSet::new(),
        }
    }
}

fn next_zoom(now: f32, larger: bool) -> f32 {
    let next = if larger {
        ZOOMS.iter().find(|z| **z > now + 0.01)
    } else {
        ZOOMS.iter().rev().find(|z| **z < now - 0.01)
    };
    next.copied().unwrap_or(now)
}

impl App {
    fn look(&self) -> Look {
        Look {
            zoom: self.zoom,
            sidebar_open: self.sidebar_open,
            filter: self.filter,
            split: match self.split_before.is_empty() {
                true => self.split.clone(),
                false => self.split_before.clone(),
            },
            current: self.current_before.clone().or(self.current.clone()),
            collapsed: self.collapsed.clone(),
        }
    }

    /// Takes up the look kept in `file`, and keeps it there from now on.
    pub fn remember_in(&mut self, file: PathBuf) {
        let kept = std::fs::read(&file).ok();
        let kept: Look = kept
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        self.zoom = kept.zoom.clamp(ZOOMS[0], ZOOMS[ZOOMS.len() - 1]);
        self.sidebar_open = kept.sidebar_open;
        self.filter = kept.filter;
        self.split_before = kept.split;
        self.current_before = kept.current;
        self.collapsed = kept.collapsed;
        self.kept = Some((file, self.look()));
    }

    pub(super) fn keep_look(&mut self) {
        let look = self.look();
        let Some((file, kept)) = &mut self.kept else {
            return;
        };
        if *kept == look {
            return;
        }
        let folder = file.parent().map_or(Ok(()), std::fs::create_dir_all);
        let bytes = serde_json::to_vec(&look).unwrap_or_default();
        if let Err(e) = folder.and_then(|()| std::fs::write(&*file, bytes)) {
            log::warn!("{}: {e}", file.display());
        }
        *kept = look;
    }

    /// The window came to the front, or went behind another.
    pub fn focus_changed(&mut self, focused: bool, _: &mut Tx) {
        self.focused = focused;
        self.report_viewing();
        if focused {
            self.see_current();
            self.look_for_update();
        }
    }

    pub(super) fn look_for_update(&self) {
        if !self.update {
            self.link.call("update_available", json!({}), |answer| {
                Some(Msg::Update(answer.is_ok_and(|a| a == true)))
            });
        }
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom;
        self.say(format!("{:.0}%", zoom * 100.0));
    }

    /// Shortcuts of the whole window, before anything that has the keyboard sees them.
    pub fn shortcut(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.approvals.is_empty() {
            return false;
        }
        match ev.key {
            Key::Command(',') if self.dialog.is_none() => self.open_settings(),
            Key::Command('=' | '+') => self.set_zoom(next_zoom(self.zoom, true)),
            Key::Command('-' | '_') => self.set_zoom(next_zoom(self.zoom, false)),
            Key::Command('0') => self.set_zoom(1.0),
            Key::Function(2) if self.dialog.is_none() => {
                let Some(at) = self.current.clone() else {
                    return false;
                };
                self.ask_name(Target::Session(at), tx);
            }
            Key::Escape if self.settings.is_some() && self.nothing_over() => {
                self.close_settings();
            }
            Key::Escape if self.start.page && self.nothing_over() => self.close_start(),
            // Off the Mac these belong to the program in the terminal.
            Key::Command(_) if self.in_terminal() && !cfg!(target_os = "macos") => return false,
            Key::Command('n') if self.dialog.is_none() => {
                self.new_session(Place::default(), None, tx);
            }
            Key::Command('f') if self.dialog.is_none() && !self.on_page() => {
                self.open_find(tx);
            }
            Key::Command('b') => self.sidebar_open = !self.sidebar_open,
            _ => return false,
        }
        true
    }

    fn in_terminal(&self) -> bool {
        !self.on_page() && self.terminal().is_some()
    }

    /// A page is in place of the session.
    pub fn on_page(&self) -> bool {
        self.settings.is_some() || self.start.page
    }

    pub fn nothing_over(&self) -> bool {
        self.dialog.is_none()
            && self.menu.is_none()
            && self.context.is_none()
            && self.viewing.is_none()
            && self.start.folder.is_none()
            && !self.text_menu.as_ref().is_some_and(|m| m.is_open())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_steps_and_stops_at_the_ends() {
        assert_eq!(next_zoom(1.0, true), 1.1);
        assert_eq!(next_zoom(1.0, false), 0.9);
        assert_eq!(next_zoom(0.97, true), 1.0);
        assert_eq!(next_zoom(2.5, true), 2.5);
        assert_eq!(next_zoom(0.5, false), 0.5);
    }

    #[test]
    fn the_look_is_there_the_next_time() {
        let file =
            std::env::temp_dir().join(format!("mandor-look-{}/look.json", std::process::id()));
        let mut app = App::new(None);
        app.remember_in(file.clone());
        app.zoom = 1.25;
        app.sidebar_open = false;
        app.filter = Filter::Recent;
        app.split = vec![crate::demo::here("stream"), crate::demo::here("titles")];
        app.current = Some(crate::demo::here("titles"));
        app.toggle_place("studio/");
        app.keep_look();
        let mut next = App::new(None);
        next.remember_in(file.clone());
        assert_eq!(next.look(), app.look());
        next.split_before.clear();
        next.restore_current();
        assert_eq!(next.current, None, "not known yet");
        next.sections = crate::demo::app().sections;
        next.restore_current();
        assert_eq!(next.current, app.current);
        next.restore_current();
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }
}
