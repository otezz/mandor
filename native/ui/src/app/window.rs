//! The window itself: its focus, its size of things, its shortcuts, and what it remembers.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
use rune::login_item::{self, LoginItemOptions, LoginItemStatus};
use rune::{
    CloseResponse, DragImage, Key, KeyEvent, Mods, SelectionChange, SubtreeCaptureOptions,
    TextSelection, Tx, WindowPlacement,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[cfg(not(target_arch = "wasm32"))]
use super::settings::SettingsMsg;
use super::{App, Msg, Shown};
use crate::components::{DRAG_CHIP, Links, drag_chip};
use crate::keep;
#[cfg(not(target_arch = "wasm32"))]
use crate::own;
use crate::pictures::dragged_chip;
use crate::sessions::{Filter, Place, SessionRef, find};
use crate::style::Ui;

/// Next to the look of the main window: the colour of each window's title bar.
const COLORS: &str = "window-colors.json";

/// How much of a selection is on its label, in characters. More than there is room for.
const LABEL_MOST: usize = 120;

/// The label of selected text, and what it was drawn for.
pub(super) struct SelectionDrawn {
    words: String,
    ui: Ui,
    zoom: f32,
    picture: Option<DragImage>,
}

/// The start of `text` in one line.
fn label_of(text: &str) -> String {
    let mut label = String::new();
    let (mut count, mut space) = (0, false);
    for c in text.chars() {
        if c.is_whitespace() {
            space = count > 0;
            continue;
        }
        if count >= LABEL_MOST {
            label.push('…');
            break;
        }
        if std::mem::take(&mut space) {
            label.push(' ');
            count += 1;
        }
        label.push(c);
        count += 1;
    }
    label
}

const ZOOMS: [f32; 11] = [0.5, 0.67, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5];

/// How long Mandor may take to be there.
#[cfg(not(target_arch = "wasm32"))]
const STARTS_WITHIN: Duration = Duration::from_secs(20);

/// Has the program start without its window, when that stays in the tray.
pub const HIDDEN: &str = "--hidden";
/// What the system knows the program by.
pub const LOGIN_ID: &str = "com.otezz.mandor-native";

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
    pub copy_on_select: bool,
    /// The name of the computer that a phone is connected to.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host: String,
    pub tray: bool,
    pub frame: Option<Frame>,
}

/// The window's size and place, in pixels of the screen, `scale` of them to a point.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Frame {
    pub position: (i32, i32),
    pub size: (u32, u32),
    pub scale: f64,
    pub maximized: bool,
    pub full_screen: bool,
}

impl Frame {
    /// The one kept in `file`.
    pub fn kept_in(file: &Path) -> Option<WindowPlacement> {
        let look: Look = serde_json::from_slice(&keep::read(file)?).ok()?;
        let f = look.frame.filter(|f| f.size.0 > 0 && f.size.1 > 0)?;
        Some(WindowPlacement {
            position: f.position,
            content_size: f.size,
            scale: f.scale,
            maximized: f.maximized,
            full_screen: f.full_screen,
            ..WindowPlacement::default()
        })
    }

    /// Filling the screen it keeps the size and place it returns to.
    fn after(self, before: Option<Self>) -> Self {
        match before {
            Some(before) if self.maximized || self.full_screen => Self {
                maximized: self.maximized,
                full_screen: self.full_screen,
                ..before
            },
            _ => self,
        }
    }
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
            copy_on_select: false,
            host: String::new(),
            tray: false,
            frame: None,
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
            copy_on_select: self.copy_on_select,
            host: match self.phone {
                true => self.host.clone(),
                false => String::new(),
            },
            tray: self.tray,
            frame: match (self.frame, self.drawn.get()) {
                (Some(frame), _) => Some(frame),
                (None, Some(drawn)) => {
                    Some(drawn.after(self.kept.as_ref().and_then(|(_, look)| look.frame)))
                }
                (None, None) => self.kept.as_ref().and_then(|(_, look)| look.frame),
            },
        }
    }

    /// Takes up the look kept in `file`, and keeps it there from now on.
    pub fn remember_in(&mut self, file: PathBuf) {
        let kept = keep::read(&file);
        let kept: Look = kept
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        self.zoom = kept.zoom.clamp(ZOOMS[0], ZOOMS[ZOOMS.len() - 1]);
        self.sidebar_open = kept.sidebar_open;
        self.filter = kept.filter;
        self.split_before = kept.split;
        self.current_before = kept.current;
        self.collapsed = kept.collapsed;
        self.copy_on_select = kept.copy_on_select;
        self.host = kept.host;
        self.tray = kept.tray;
        self.colors = Some(file.with_file_name(COLORS));
        self.find_color();
        let frame = kept.frame;
        self.kept = Some((
            file,
            Look {
                frame,
                ..self.look()
            },
        ));
    }

    /// All windows share the file, so it is read anew each time.
    fn kept_colors(&self) -> BTreeMap<String, usize> {
        let kept = self.colors.as_deref().and_then(keep::read);
        kept.and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// What this window's colour is kept under: what it is about.
    fn color_key(&self) -> String {
        let only = self.only.as_ref();
        only.map_or("all".into(), |only| {
            serde_json::to_string(only).unwrap_or_default()
        })
    }

    pub(super) fn find_color(&mut self) {
        self.color = self.kept_colors().get(&self.color_key()).copied();
    }

    /// Gives the title bar one of the tiles' colours, or none.
    pub fn choose_color(&mut self, color: Option<usize>) {
        self.color = color;
        let Some(file) = &self.colors else { return };
        let mut all = self.kept_colors();
        match color {
            Some(color) => all.insert(self.color_key(), color),
            None => all.remove(&self.color_key()),
        };
        let bytes = serde_json::to_vec(&all).unwrap_or_default();
        if let Err(e) = keep::write(file, &bytes) {
            log::warn!("{}: {e}", file.display());
        }
    }

    /// The window was moved or changed its size.
    pub fn placed(&mut self, now: WindowPlacement, tx: &mut Tx) -> bool {
        if !now.minimized {
            let frame = Frame {
                position: now.position,
                size: now.content_size,
                scale: now.scale,
                maximized: now.maximized,
                full_screen: now.full_screen,
            };
            let kept = self.kept.as_ref().and_then(|(_, look)| look.frame);
            self.frame = Some(frame.after(self.frame.or(kept)));
            tx.wake_after(Duration::from_secs(1));
        }
        false
    }

    /// Wayland says nothing about a window's place, but its size shows when it is drawn.
    pub fn saw_window(&self, (w, h): (f32, f32), maximized: bool) {
        self.hidden.set(false);
        let was_narrow = self.is_narrow();
        self.drawn.set(Some(Frame {
            size: (w.round() as u32, h.round() as u32),
            scale: 1.0,
            maximized,
            ..Frame::default()
        }));
        // What is in front is another now, which only the next poll follows.
        if self.is_narrow() != was_narrow
            && let Some(wake) = self.link.waker.get()
        {
            wake();
        }
    }

    /// Where this window keeps what is its own.
    pub(super) fn own_folder(&self) -> Option<PathBuf> {
        let (file, _) = self.kept.as_ref()?;
        Some(file.parent()?.to_owned())
    }

    /// Whether the narrow layout is on screen.
    pub(super) fn is_narrow(&self) -> bool {
        self.drawn_ui().is_some_and(|ui| ui.narrow)
    }

    fn drawn_ui(&self) -> Option<Ui> {
        let drawn = self.drawn.get()?;
        Some(self.ui(drawn.size.0 as f32 / self.zoom))
    }

    /// The user closes the window: the program ends with it, unless it stays in the tray.
    pub fn close_asked(&mut self, tx: &mut Tx) -> CloseResponse {
        if !self.tray || self.only.is_some() {
            tx.quit();
        }
        CloseResponse::Close
    }

    /// The window goes away.
    pub fn closing(&mut self, _: &mut Tx) {
        self.keep_look();
        self.hidden.set(true);
        self.focused = false;
        self.report_viewing();
    }

    /// Whether the window kept in `file` stays in the tray when it is closed.
    pub fn stays_in_tray(file: &Path) -> bool {
        let kept = keep::read(file);
        let look = kept.and_then(|b| serde_json::from_slice::<Look>(&b).ok());
        look.is_some_and(|l| l.tray)
    }

    /// Tells `show` whether there is to be an icon in the tray, now and whenever it changes.
    pub fn watch_tray(&mut self, show: impl Fn(bool) + 'static) {
        show(self.tray);
        self.show_tray = Some(Box::new(show));
    }

    pub fn keep_in_tray(&mut self, on: bool) {
        self.tray = on;
        if let Some(show) = &self.show_tray {
            show(on);
        }
    }

    /// Asks the system whether it starts this window at login, or has it do so first.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn at_login(&self, start: Option<bool>) {
        let link = self.link.clone();
        crate::task::run(async move || {
            let how = LoginItemOptions::new()
                .app_id(LOGIN_ID)
                .display_name("Mandor")
                .arg(HIDDEN);
            if let Some(on) = start
                && let Err(e) = login_item::set_enabled_with(on, &how)
            {
                link.post(Msg::Trouble(format!("That can't be changed: {e}")));
            }
            let starts = match login_item::status_with(&how) {
                LoginItemStatus::Enabled | LoginItemStatus::RequiresApproval => Some(true),
                LoginItemStatus::Disabled => Some(false),
                _ => None,
            };
            link.post(Msg::Settings(SettingsMsg::AtLogin(starts)));
        });
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn at_login(&self, _: Option<bool>) {}

    pub fn start_at_login(&mut self, on: bool) {
        self.at_login(Some(on));
    }

    /// Starts the Mandor on this computer when nothing answers there.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_mandor(&mut self) {
        let link = self.link.clone();
        crate::task::run(async move || {
            if own::is_reachable() {
                return;
            }
            link.post(Msg::Starting(true));
            if let Err(e) = own::start() {
                link.post(Msg::Trouble(format!("Mandor can't be started: {e:#}")));
            } else {
                crate::task::sleep(STARTS_WITHIN).await;
            }
            link.post(Msg::Starting(false));
        });
    }

    // A browser starts nothing.
    #[cfg(target_arch = "wasm32")]
    pub fn start_mandor(&mut self) {}

    /// Has the system name the window after its session.
    pub(super) fn name_window(&mut self, tx: &mut Tx) {
        let session = self.current.as_ref().filter(|_| !self.on_page());
        let session = session.and_then(|at| find(&self.sections, at));
        let title = match (session, self.only_place()) {
            (Some((_, s)), _) => format!("{} - Mandor", s.title()),
            (None, Some(name)) => format!("{name} - Mandor"),
            (None, None) => "Mandor".into(),
        };
        if title != self.title {
            tx.set_title(title.as_str());
            self.title = title;
        }
    }

    pub fn links(&self) -> Links<Self> {
        Links {
            over: self.over_link.clone(),
            enter: |a, url| {
                if a.over_link.as_deref() != url {
                    a.over_link = url.map(str::to_owned);
                    a.link_drawn = None;
                    a.link_selected = false;
                }
            },
            selected: self.link_selected,
            select: |a, selected| a.link_selected = selected,
            named: Self::draw_link,
            picture: |a| a.link_drawn.as_ref()?.1.clone(),
        }
    }

    /// Has the link under the pointer drawn, so that there is a picture of it when it is dragged.
    fn draw_link(&mut self, ui: &Ui, words: &str, tx: &mut Tx) {
        if matches!(&self.link_drawn, Some((drawn, _)) if drawn == words) {
            return;
        }
        self.link_drawn = Some((words.to_owned(), None));
        let owned = words.to_owned();
        self.draw_chip(ui, words, tx, move |a, chip| {
            if let Some((now, picture)) = &mut a.link_drawn
                && *now == owned
            {
                *picture = chip;
            }
        });
    }

    fn draw_chip(
        &self,
        ui: &Ui,
        words: &str,
        tx: &mut Tx,
        drawn: impl FnOnce(&mut Self, Option<DragImage>) + 'static,
    ) {
        let zoom = self.zoom;
        tx.capture_el_with(
            drag_chip(ui, words),
            DRAG_CHIP,
            SubtreeCaptureOptions::new(),
            move |a: &mut Self, chip, tx| {
                // Only a drag reads it, so nothing on screen has to be built again.
                tx.live_only();
                match chip {
                    Ok(chip) => drawn(a, dragged_chip(&chip, zoom)),
                    Err(e) => log::warn!("the picture of what is dragged: {e}"),
                }
            },
        );
    }

    /// Has the label of selected text drawn before it is dragged: then there is no time for it.
    fn draw_selection(&mut self, words: String, tx: &mut Tx) {
        let Some(ui) = self.drawn_ui().filter(|_| !words.is_empty()) else {
            self.selection_drawn = None;
            return;
        };
        let zoom = self.zoom;
        let same = move |now: &SelectionDrawn, words: &str| {
            now.words == words && now.ui == ui && now.zoom == zoom
        };
        if self
            .selection_drawn
            .as_ref()
            .is_some_and(|now| same(now, &words))
        {
            return;
        }
        let owned = words.clone();
        self.draw_chip(&ui, &words, tx, move |a, chip| {
            if let Some(now) = &mut a.selection_drawn
                && same(now, &owned)
            {
                now.picture = chip;
            }
        });
        self.selection_drawn = Some(SelectionDrawn {
            words,
            ui,
            zoom,
            picture: None,
        });
    }

    /// Draws the label anew once the theme or the zoom is another.
    pub(super) fn redraw_selection(&mut self, tx: &mut Tx) {
        if let Some(now) = &self.selection_drawn {
            self.draw_selection(now.words.clone(), tx);
        }
    }

    /// The label of `selection`, or nothing while only that of an earlier one is there.
    pub fn selection_picture(&self, selection: &TextSelection) -> Option<DragImage> {
        let now = self.selection_drawn.as_ref()?;
        let picture = now.picture.as_ref()?;
        (now.words == label_of(selection.text())).then(|| picture.clone())
    }

    /// Has a finished selection's label drawn, and copies it, if that is wanted.
    pub fn selection_changed(&mut self, change: &SelectionChange, tx: &mut Tx) {
        if change.cleared() && self.link_selected {
            self.link_selected = false;
        } else {
            tx.live_only();
        }
        if change.dragging() {
            return;
        }
        let Some(selection) = change.selection() else {
            // One in another conversation may have taken its place.
            if tx.text_selection().is_none() {
                self.selection_drawn = None;
            }
            return;
        };
        self.draw_selection(label_of(selection.text()), tx);
        if self.copy_on_select && !selection.text().is_empty() {
            tx.copy(selection.text());
        }
    }

    pub(super) fn keep_look(&mut self) {
        let look = self.look();
        let Some((file, kept)) = &mut self.kept else {
            return;
        };
        if *kept == look {
            return;
        }
        let bytes = serde_json::to_vec(&look).unwrap_or_default();
        if let Err(e) = keep::write(file, &bytes) {
            log::warn!("{}: {e}", file.display());
        }
        *kept = look;
    }

    /// One step back towards the list, for a swipe from the edge.
    pub fn go_back(&mut self) {
        if self.connecting.is_some() {
            self.keep_access();
        } else if self.settings.is_some() {
            self.leave_settings();
        } else if self.shown == Shown::List {
            self.stop_sharing();
        } else {
            if self.start.page {
                self.close_start();
            }
            self.shown = Shown::List;
        }
    }

    /// Whether Back has something to close or to leave in here, instead of leaving the app.
    pub fn can_step_back(&self) -> bool {
        if let Some(page) = &self.connecting {
            return page.changing;
        }
        let inside = self.shown == Shown::Session && !self.only_session();
        inside || self.sharing.is_some() || !self.nothing_over()
    }

    /// Android's Back, which comes as Escape. In a session it must not get to the message box,
    /// where Escape stops claude. On the list it isn't used, so the system leaves the app.
    pub(super) fn step_back(&mut self, tx: &mut Tx) -> bool {
        if self.close_suggestions() {
            return true;
        }
        if self.find.is_some() {
            self.close_find(tx);
            return true;
        }
        let back = self.shown == Shown::Session || self.sharing.is_some();
        if back {
            self.go_back();
        }
        back
    }

    /// The window came to the front, or went behind another.
    pub fn focus_changed(&mut self, focused: bool, _: &mut Tx) {
        self.focused = focused;
        if focused {
            self.hidden.set(false);
        }
        self.report_viewing();
        if focused {
            if let Some(api) = self
                .link
                .api
                .as_ref()
                .filter(|_| self.phone || self.page.is_some())
            {
                api.check();
            }
            self.see_current();
            self.look_for_update();
        } else {
            self.keep_drafts();
        }
    }

    pub(super) fn look_for_update(&self) {
        self.link.call("update_available", json!({}), |answer| {
            Some(Msg::Update(answer.ok()? == true))
        });
    }

    pub(super) fn look_for_when_idle(&self) {
        self.link.call("restart_when_idle", json!({}), |answer| {
            Some(Msg::WhenIdle(answer.ok().and_then(|a| a["on"].as_bool())))
        });
    }

    /// An older Mandor can only restart at once.
    pub fn can_wait_to_restart(&self) -> bool {
        self.when_idle.is_some()
    }

    pub fn waits_to_restart(&self) -> bool {
        self.when_idle == Some(true)
    }

    pub fn restart_when_idle(&mut self, on: bool) {
        self.dialog = None;
        self.act_simply(&Place::default(), "restart_when_idle", json!({ "on": on }));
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
        if let Some(page) = &self.connecting {
            let back = page.changing && ev.key == Key::Escape;
            if back {
                self.keep_access();
            }
            return back;
        }
        match ev.key {
            Key::Command(',') if self.dialog.is_none() => self.open_settings(),
            Key::Command('=' | '+') => self.set_zoom(next_zoom(self.zoom, true)),
            Key::Command('-' | '_') => self.set_zoom(next_zoom(self.zoom, false)),
            Key::Command('0') => self.set_zoom(1.0),
            Key::Function(2) if self.dialog.is_none() => {
                return self.name_pointed(tx);
            }
            Key::Escape if self.settings.is_some() && self.nothing_over() => {
                self.leave_settings();
            }
            Key::Escape if self.start.page && self.nothing_over() => match self.phone {
                true => self.go_back(),
                false => self.close_start(),
            },
            Key::Escape if self.phone && self.nothing_over() => return self.step_back(tx),
            // Off the Mac these belong to the program in the terminal.
            Key::Command(_) if self.in_terminal() && !cfg!(target_os = "macos") => return false,
            Key::Command('n' | 'b') if self.only_session() => return false,
            Key::Command('n') if self.dialog.is_none() => {
                self.new_session(Place::default(), None, tx);
            }
            Key::Command('f') if self.dialog.is_none() && !self.on_page() => {
                self.open_find(tx);
            }
            Key::Up | Key::Down if ev.mods == Mods::ALT && self.nothing_over() => {
                let at = self.current.as_ref().filter(|_| !self.on_page());
                let Some(at) = at.filter(|at| self.conversation_of(at).is_some()) else {
                    return false;
                };
                self.go_to_own(at, ev.key == Key::Up, tx);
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
            && self.picking.is_none()
            && self.renaming.is_none()
            && !self.text_menu.as_ref().is_some_and(|m| m.is_open())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Only;

    #[test]
    fn the_label_of_a_selection_is_the_start_of_it_in_one_line() {
        assert_eq!(label_of("one"), "one");
        assert_eq!(label_of(" \n one\r\n\n\ttwo  three \n"), "one two three");
        assert_eq!(label_of(" \n\t \u{a0}"), "");
        let most = "é".repeat(LABEL_MOST);
        assert_eq!(label_of(&most), most);
        assert_eq!(label_of(&format!("{most}\n ")), most);
        assert_eq!(label_of(&"é".repeat(1_000_000)), format!("{most}…"));
    }

    #[test]
    fn zoom_steps_and_stops_at_the_ends() {
        assert_eq!(next_zoom(1.0, true), 1.1);
        assert_eq!(next_zoom(1.0, false), 0.9);
        assert_eq!(next_zoom(0.97, true), 1.0);
        assert_eq!(next_zoom(2.5, true), 2.5);
        assert_eq!(next_zoom(0.5, false), 0.5);
    }

    #[test]
    fn a_window_filling_the_screen_keeps_the_size_it_returns_to() {
        let normal = Frame {
            position: (40, 30),
            size: (900, 700),
            scale: 2.0,
            ..Frame::default()
        };
        let full = Frame {
            size: (3840, 2160),
            scale: 2.0,
            maximized: true,
            ..Frame::default()
        };
        let kept = full.after(Some(normal));
        assert_eq!((kept.size, kept.position), (normal.size, normal.position));
        assert!(kept.maximized);
        assert!(!normal.after(Some(kept)).maximized);
        assert_eq!(full.after(None), full);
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
        app.copy_on_select = true;
        app.keep_in_tray(true);
        app.saw_window((900.0, 700.0), false);
        app.keep_look();
        let frame = Frame::kept_in(&file).unwrap();
        assert_eq!((frame.content_size, frame.maximized), ((900, 700), false));
        assert!(App::stays_in_tray(&file));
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

    #[test]
    fn an_update_no_longer_waits_after_the_restart() {
        const YES: &str = "200 OK\r\nContent-Length: 4\r\n\r\ntrue";
        const DOWN: &str = "502 Down\r\nContent-Length: 2\r\n\r\n{}";
        const NO: &str = "200 OK\r\nContent-Length: 5\r\n\r\nfalse";
        let (base, _asked) = crate::api::tests::answering(&[YES, DOWN, NO]);
        let mut app = App::new(Some(crate::api::Api::new(base, "t".into(), false)));
        for (waits, answered) in [(true, true), (true, false), (false, true)] {
            app.look_for_update();
            let msg = app
                .inbox
                .recv_timeout(Duration::from_secs(if answered { 5 } else { 1 }));
            assert_eq!(msg.is_ok(), answered);
            if let Ok(msg) = msg {
                app.receive(msg);
            }
            assert_eq!(app.update, waits);
        }
    }

    #[test]
    fn each_window_keeps_a_colour_of_its_own() {
        let folder = std::env::temp_dir().join(format!("mandor-colors-{}", std::process::id()));
        let open = |only: Option<Only>| {
            let mut app = App::new(None);
            app.remember_in(folder.join("window.json"));
            if let Some(only) = only {
                app.limit_to(only);
            }
            app
        };
        let studio = Only::Place(Place {
            machine: Some("studio".into()),
            profile: None,
        });
        let session = Only::Session(crate::demo::here("titles"));
        let (mut main, mut other) = (open(None), open(Some(studio.clone())));
        assert_eq!((main.color, other.color), (None, None));
        main.choose_color(Some(2));
        other.choose_color(Some(5));
        assert_eq!(open(None).color, Some(2));
        assert_eq!(open(Some(studio.clone())).color, Some(5));
        assert_eq!(open(Some(session)).color, None);
        main.choose_color(None);
        assert_eq!(open(None).color, None);
        assert_eq!(open(Some(studio)).color, Some(5));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
