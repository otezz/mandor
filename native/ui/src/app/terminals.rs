//! Terminal sessions: their output, their size, and what is typed into them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use rune::{ClipboardContent, Drag, Ime, KeyEvent, Phase, Tx, WheelEvent};
use serde_json::{Value, json};

use super::chats::with_profile;
use super::{App, Msg};
use crate::components::terminal::{cell_at, fit, lines};
use crate::pictures::quote_paths;
use crate::sessions::{SessionRef, find};
use crate::term::keys::{self, Clipboard};
use crate::term::{At, Colors};
use crate::terminal::Terminal;

pub const TERMINAL: &str = "terminal";
/// claude draws again only for another size, so it gets one for this long.
const NUDGE: Duration = Duration::from_millis(40);

pub struct Terminals {
    pub(super) open: HashMap<SessionRef, Terminal>,
    /// The size of the place terminals are shown in.
    place: Option<(f32, f32)>,
    /// The text size, in points.
    pub points: f32,
    pub focused: bool,
}

impl Default for Terminals {
    fn default() -> Self {
        Self {
            open: HashMap::new(),
            place: None,
            points: 11.0,
            focused: false,
        }
    }
}

pub enum TerminalMsg {
    /// The server has the size, or never will.
    Told,
    /// Files are where the session can read them.
    Paste(String),
    Failed(String),
}

impl App {
    pub fn terminal(&self) -> Option<&Terminal> {
        self.terminals.open.get(self.current.as_ref()?)
    }

    fn terminal_mut(&mut self) -> Option<&mut Terminal> {
        self.terminals.open.get_mut(self.current.as_ref()?)
    }

    /// For made-up content.
    pub fn put_terminal(&mut self, at: SessionRef, t: Terminal) {
        self.terminals.open.insert(at, t);
    }

    pub fn terminal_colors(&self) -> Colors {
        Colors::new(&self.theme().term)
    }

    pub(super) fn recolor_terminals(&mut self) {
        let colors = self.terminal_colors();
        for t in self.terminals.open.values_mut() {
            t.set_colors(colors);
        }
    }

    /// Opens the terminal of the current session, starting claude in it if need be.
    pub(super) fn show_terminal(&mut self, at: &SessionRef, live: bool) {
        let colors = self.terminal_colors();
        let new = || Terminal::new(colors);
        let t = self.terminals.open.entry(at.clone()).or_insert_with(new);
        t.running = live;
        self.fit_terminal();
        if !live {
            self.start_terminal();
        }
    }

    /// Starts claude again in the current session.
    pub fn start_terminal(&mut self) {
        let Some(at) = self.current.clone().filter(|_| self.link.can_write()) else {
            return;
        };
        if let Some(t) = self.terminals.open.get_mut(&at) {
            t.trouble = None;
        }
        self.link.work(move |link, api| {
            let args = with_profile(&at, json!({ "id": at.id }));
            if let Err(e) = api.invoke_on(at.place.machine.as_ref(), "session_resume", args) {
                link.post(Msg::Terminal(at, TerminalMsg::Failed(format!("{e:#}"))));
            }
        });
    }

    /// Where terminals are shown is now this large.
    pub fn place_terminal(&mut self, w: f32, h: f32) {
        self.terminals.place = Some((w, h));
        self.fit_terminal();
    }

    fn terminal_style(&self) -> rune::TextStyle {
        self.ui(f32::MAX).terminal(self.terminals.points)
    }

    fn fit_terminal(&mut self) {
        let (Some((w, h)), Some(at)) = (self.terminals.place, self.current.clone()) else {
            return;
        };
        let size = fit(self.terminal_style(), w, h);
        let Some(t) = self.terminals.open.get_mut(&at) else {
            return;
        };
        if t.resize(size) || t.redraw {
            self.tell_size(&at);
        }
    }

    /// Tells the server the size, once at a time so that the last one wins.
    fn tell_size(&mut self, at: &SessionRef) {
        let placed = self.terminals.place.is_some();
        let Some(t) = self.terminals.open.get_mut(at) else {
            return;
        };
        if !t.shown || !placed || !t.running || !self.link.can_write() {
            return;
        }
        if t.telling {
            t.redraw = true;
            return;
        }
        t.telling = true;
        let (nudge, (cols, rows)) = (std::mem::take(&mut t.redraw), t.size);
        let at = at.clone();
        self.link.work(move |link, api| {
            let tell = |rows: usize| match &at.place.machine {
                None => api.invoke(
                    "resize_pty",
                    json!({
                        "id": at.id, "cols": cols, "rows": rows, "clientId": api.client_id(),
                    }),
                ),
                Some(m) => api.invoke(
                    "machine_resize",
                    json!({ "machine": m, "id": at.id, "cols": cols, "rows": rows }),
                ),
            };
            let told = || -> Result<Value> {
                if nudge {
                    tell(rows - 1)?;
                    std::thread::sleep(NUDGE);
                }
                tell(rows)
            };
            if let Err(e) = told() {
                log::warn!("{e:#}");
            }
            link.post(Msg::Terminal(at.clone(), TerminalMsg::Told));
        });
    }

    /// The server now sends these terminals' output.
    pub(super) fn terminals_shown(&mut self, machine: Option<&str>, ids: &[&str]) {
        let mut ready = Vec::new();
        for (at, t) in &mut self.terminals.open {
            let there = at.place.machine.as_deref() == machine;
            if !t.shown && there && ids.contains(&at.id.as_str()) {
                t.shown = true;
                ready.push(at.clone());
            }
        }
        for at in ready {
            self.tell_size(&at);
        }
    }

    fn terminal_ref(&self, machine: Option<&str>, p: &Value) -> Option<SessionRef> {
        let id = p["id"].as_str()?;
        let is = |at: &&SessionRef| at.id == id && at.place.machine.as_deref() == machine;
        self.terminals.open.keys().find(is).cloned()
    }

    pub(super) fn terminal_output(&mut self, machine: Option<&str>, p: &Value) -> bool {
        let Some(at) = self.terminal_ref(machine, p) else {
            return false;
        };
        let bytes = BASE64.decode(p["b64"].as_str().unwrap_or_default());
        let t = self.terminals.open.get_mut(&at).unwrap();
        let answer = t.write(&bytes.unwrap_or_default());
        let copied = t.take_copied();
        if !answer.is_empty() {
            self.send_to(&at, &String::from_utf8_lossy(&answer));
        }
        let on_screen = self.current.as_ref() == Some(&at);
        // Never in silence: anything that prints to a terminal can ask for this.
        if let Some(text) = copied.filter(|t| on_screen && !t.is_empty()) {
            self.say(format!("Copied {} characters", text.chars().count()));
            self.to_copy = Some(text);
        }
        on_screen
    }

    /// claude started or stopped in a terminal.
    pub(super) fn terminal_process(&mut self, machine: Option<&str>, p: &Value, up: bool) -> bool {
        let Some(at) = self.terminal_ref(machine, p) else {
            return false;
        };
        let colors = self.terminal_colors();
        let t = self.terminals.open.get_mut(&at).unwrap();
        if up {
            t.restart(colors);
            self.show_streams();
        } else {
            t.running = false;
        }
        self.current.as_ref() == Some(&at)
    }

    /// The socket is new: the server forgot the sizes, and output was missed.
    pub(super) fn reconnect_terminals(&mut self) {
        let current = self.current.clone();
        self.terminals
            .open
            .retain(|at, _| current.as_ref() == Some(at));
        for t in self.terminals.open.values_mut() {
            t.shown = false;
            t.redraw = true;
        }
    }

    pub(super) fn terminal_msg(&mut self, at: &SessionRef, msg: TerminalMsg) -> bool {
        let Some(t) = self.terminals.open.get_mut(at) else {
            return false;
        };
        match msg {
            TerminalMsg::Told => {
                t.telling = false;
                if t.redraw {
                    self.tell_size(at);
                }
                return false;
            }
            TerminalMsg::Failed(why) => t.trouble = Some(why),
            TerminalMsg::Paste(text) => {
                let pasted = keys::paste(&text, t.emulator().modes());
                self.send_to(at, &pasted);
            }
        }
        true
    }

    fn send_to(&self, at: &SessionRef, data: &str) {
        if let Some(api) = &self.link.api {
            api.send_input(at.place.machine.as_deref(), &at.id, data);
        }
    }

    fn type_in(&mut self, data: &str) {
        if let Some(t) = self.terminal_mut() {
            t.typing();
        }
        if let Some(at) = &self.current {
            self.send_to(at, data);
        }
    }

    pub fn terminal_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(t) = self.terminal_mut() else {
            return false;
        };
        match keys::clipboard(ev) {
            Some(Clipboard::Paste) => {
                tx.read_clipboard(|a: &mut App, content, _| a.paste_in_terminal(content));
                return true;
            }
            Some(Clipboard::Copy) => {
                if let Some(text) = t.take_selection() {
                    tx.copy(text);
                    return true;
                }
                // Copying nothing must not interrupt claude.
                if ev.mods.shift {
                    return true;
                }
            }
            None => {}
        }
        let Some(bytes) = keys::to_bytes(ev, t.emulator().modes()) else {
            return false;
        };
        self.type_in(&String::from_utf8_lossy(&bytes));
        true
    }

    /// The input method's events, which go to the terminal while it has the keyboard.
    pub fn ime(&mut self, ev: &Ime, _: &mut Tx) -> bool {
        if !self.terminals.focused {
            return false;
        }
        let Some(t) = self.terminal_mut() else {
            return false;
        };
        match ev {
            Ime::Preedit(text, ..) => t.composing.clone_from(text),
            Ime::Commit(text) => {
                t.composing.clear();
                self.type_in(text);
            }
            _ => return false,
        }
        true
    }

    fn paste_in_terminal(&mut self, content: &ClipboardContent) {
        if !content.files().is_empty() {
            return self.files_in_terminal(content.files());
        }
        let Some(t) = self.terminal() else { return };
        let modes = t.emulator().modes();
        let text = content.text();
        // An empty paste has claude look for a picture on the clipboard itself.
        if text.is_empty() && !(content.image().is_some() && modes.bracketed_paste) {
            return;
        }
        self.type_in(&keys::paste(text, modes));
    }

    /// Writes the files' paths, once they are where the session runs.
    pub(super) fn files_in_terminal(&mut self, paths: &[PathBuf]) {
        let Some(at) = self.current.clone() else {
            return;
        };
        let paths = paths.to_vec();
        self.link.work(move |link, api| {
            let place = |p: &PathBuf| api.place_file(at.place.machine.as_ref(), p);
            let placed: Result<Vec<String>> = paths.iter().map(place).collect();
            let msg = match placed {
                Ok(paths) => TerminalMsg::Paste(format!("{} ", quote_paths(&paths))),
                Err(e) => TerminalMsg::Failed(format!("Can't add the files: {e:#}")),
            };
            link.post(Msg::Terminal(at, msg));
        });
    }

    fn cell_under(&self, x: f32, y: f32) -> Option<At> {
        let size = self.terminal()?.size;
        Some(cell_at(self.terminal_style(), size, x, y))
    }

    pub fn terminal_drag(&mut self, d: &mut Drag, _: &mut Tx) {
        let Some(at) = self.cell_under(d.x, d.y) else {
            return;
        };
        let beyond = i32::from(d.y < 0.0) - i32::from(d.y > d.h);
        let Some(t) = self.terminal_mut() else { return };
        let send = match d.phase {
            Phase::Down => t.press(at, d.clicks, d.press_mods.shift),
            Phase::Move => t.drag(at, beyond),
            Phase::Up => t.release(at),
        };
        if let (Some(data), Some(session)) = (send, &self.current) {
            self.send_to(session, &data);
        }
    }

    pub fn terminal_wheel(&mut self, w: WheelEvent, _: &mut Tx) -> bool {
        let Some(at) = self.cell_under(w.x, w.y) else {
            return false;
        };
        let lines = lines(self.terminal_style(), w.dy);
        let send = self.terminal_mut().and_then(|t| t.scroll(lines, at));
        if let (Some(data), Some(session)) = (send, &self.current) {
            self.send_to(session, &data);
        }
        true
    }

    pub fn terminal_to_bottom(&mut self) {
        if let Some(t) = self.terminal_mut() {
            t.scroll_to_bottom();
        }
    }

    /// The field that takes the keyboard in the current session.
    pub fn main_field(&self) -> &'static str {
        let terminal = |at| find(&self.sections, at).is_some_and(|(_, s)| s.kind == "terminal");
        match &self.current {
            Some(at) if terminal(at) => TERMINAL,
            _ => super::COMPOSER,
        }
    }

    /// Shows the current session the other way: as a conversation, or claude's own terminal.
    pub fn switch_view(&mut self, tx: &mut Tx) {
        let Some(at) = self.current.clone().filter(|_| self.link.can_write()) else {
            return;
        };
        let to_chat = self.main_field() == TERMINAL;
        let (kind, field) = match to_chat {
            true => ("chat", super::COMPOSER),
            false => ("terminal", TERMINAL),
        };
        tx.focus_when_shown(field, false);
        self.link.work(move |link, api| {
            let args = with_profile(&at, json!({ "id": at.id, "kind": kind }));
            if let Err(e) = api.invoke_on(at.place.machine.as_ref(), "session_restart", args) {
                link.post(Msg::Say(format!("Can't switch the view: {e:#}")));
            }
        });
    }
}
