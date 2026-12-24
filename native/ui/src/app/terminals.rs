//! Terminal sessions: their output, their size, and what is typed into them.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::Result;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use rune::{ClipboardContent, Drag, Ime, KeyEvent, Phase, Tx, WheelEvent};
use serde_json::{Value, json};

use super::chats::with_profile;
use super::compose::Held;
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
    /// The size of the places on screen that terminals are shown in.
    places: HashMap<SessionRef, (f32, f32)>,
    /// The text size, in points.
    pub points: f32,
    pub focused: bool,
}

impl Terminals {
    /// For made-up content.
    pub fn take(&mut self, at: &SessionRef) -> Option<Terminal> {
        self.open.remove(at)
    }
}

impl Default for Terminals {
    fn default() -> Self {
        Self {
            open: HashMap::new(),
            places: HashMap::new(),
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
        self.terminal_of(self.current.as_ref()?)
    }

    pub fn terminal_of(&self, at: &SessionRef) -> Option<&Terminal> {
        self.terminals.open.get(at)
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

    /// Opens the terminal of a session on screen, starting claude in it if need be.
    pub(super) fn show_terminal(&mut self, at: &SessionRef, live: bool) {
        let colors = self.terminal_colors();
        let new = || Terminal::new(colors);
        let t = self.terminals.open.entry(at.clone()).or_insert_with(new);
        t.running = live;
        // Another size may have come while it wasn't shown.
        let panes = self.panes().to_vec();
        self.terminals.places.retain(|at, _| panes.contains(at));
        self.fit_terminal(at);
        if !live {
            self.start_terminal(at);
        }
    }

    pub fn start_terminal(&mut self, at: &SessionRef) {
        if !self.link.can_write() {
            return;
        }
        if let Some(t) = self.terminals.open.get_mut(at) {
            t.trouble = None;
        }
        let at = at.clone();
        self.link.work(async move |link, api| {
            let args = with_profile(&at, json!({ "id": at.id }));
            if let Err(e) = api
                .invoke_on(at.place.machine.as_ref(), "session_resume", args)
                .await
            {
                link.post(Msg::Terminal(at, TerminalMsg::Failed(format!("{e:#}"))));
            }
        });
    }

    /// Where a terminal is shown is now this large.
    pub fn place_terminal(&mut self, at: &SessionRef, w: f32, h: f32) {
        self.terminals.places.insert(at.clone(), (w, h));
        self.fit_terminal(at);
    }

    /// Makes this window's size the one a terminal has, whoever else shows it.
    pub fn take_over(&mut self, at: &SessionRef) {
        if let Some(t) = self.terminals.open.get_mut(at) {
            t.claim = true;
            self.tell_size(at);
        }
    }

    fn terminal_style(&self) -> rune::TextStyle {
        self.ui(f32::MAX).terminal(self.terminals.points)
    }

    fn fit_terminal(&mut self, at: &SessionRef) {
        let Some(&(w, h)) = self.terminals.places.get(at) else {
            return;
        };
        let size = fit(self.terminal_style(), w, h);
        let Some(t) = self.terminals.open.get_mut(at) else {
            return;
        };
        if t.resize(size) || t.redraw {
            self.tell_size(at);
        }
    }

    /// Tells the server the size, once at a time so that the last one wins.
    fn tell_size(&mut self, at: &SessionRef) {
        let placed = self.terminals.places.contains_key(at);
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
        let claim = std::mem::take(&mut t.claim);
        let at = at.clone();
        self.link.work(async move |link, api| {
            let Ok((api, relay)) = api.reach(at.place.machine.as_deref()) else {
                return link.post(Msg::Terminal(at, TerminalMsg::Told));
            };
            let tell =
                async |rows: usize| {
                    match &relay {
                None => api.invoke(
                    "resize_pty",
                    json!({
                        "id": at.id, "cols": cols, "rows": rows, "clientId": api.client_id(),
                    }),
                ).await,
                Some(m) => api.invoke(
                    "machine_resize",
                    json!({
                        "machine": m, "id": at.id, "cols": cols, "rows": rows, "claim": claim,
                    }),
                ).await,
            }
                };
            let told = async || -> Result<Value> {
                if claim && relay.is_none() {
                    let args = json!({ "id": at.id, "clientId": api.client_id() });
                    api.invoke("claim_control", args).await?;
                }
                if nudge {
                    tell(rows - 1).await?;
                    crate::task::sleep(NUDGE).await;
                }
                tell(rows).await
            };
            if let Err(e) = told().await {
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
        let current = self.current.as_ref() == Some(&at);
        // Never in silence: anything that prints to a terminal can ask for this.
        if let Some(text) = copied.filter(|t| current && !t.is_empty()) {
            self.say(format!("Copied {} characters", text.chars().count()));
            self.to_copy = Some(text);
        }
        self.on_screen(&at)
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
        self.on_screen(&at)
    }

    /// The socket to where these are is new: the server forgot the sizes, and output was missed.
    pub(super) fn reconnect_terminals(&mut self, there: &impl Fn(&SessionRef) -> bool) {
        let panes = self.panes().to_vec();
        let open = &mut self.terminals.open;
        open.retain(|at, _| panes.contains(at) || !there(at));
        for (_, t) in open.iter_mut().filter(|(at, _)| there(at)) {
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
                if t.redraw || t.claim {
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
        if let Some(api) = self.link.api.as_ref() {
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

    /// A key that is pressed while the terminal has the keyboard.
    pub fn terminal_typed(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        // A browser hands over what is pasted by itself, and may refuse to be asked for it.
        let pastes = keys::clipboard(ev) == Some(Clipboard::Paste);
        !(pastes && self.page.is_some()) && self.terminal_key(ev, tx)
    }

    /// What a browser was told to paste while no text field has the keyboard.
    pub fn paste_in_page(&mut self, content: &ClipboardContent, _: &mut Tx) {
        if self.terminals.focused {
            self.paste_in_terminal(content);
        }
    }

    fn paste_in_terminal(&mut self, content: &ClipboardContent) {
        let text = content.text();
        let files = Held::all(content);
        if !files.is_empty() && (!content.files().is_empty() || text.is_empty()) {
            return self.files_in_terminal(files);
        }
        let Some(t) = self.terminal() else { return };
        let modes = t.emulator().modes();
        // An empty paste has claude look for a picture on the clipboard itself.
        let picture = content.image().is_some() && self.page.is_none();
        if text.is_empty() && !(picture && modes.bracketed_paste) {
            return;
        }
        self.type_in(&keys::paste(text, modes));
    }

    /// Writes the files' paths, once they are where the session runs.
    pub(super) fn files_in_terminal(&mut self, files: Vec<Held>) {
        let Some(at) = self.current.clone() else {
            return;
        };
        self.link.work(async move |link, api| {
            let place = async || -> Result<Vec<String>> {
                let mut placed = Vec::new();
                for file in files {
                    let file = file.ready().await?;
                    placed.push(api.place_file(at.place.machine.as_ref(), &file).await?);
                }
                Ok(placed)
            };
            let msg = match place().await {
                Ok(paths) => TerminalMsg::Paste(format!("{} ", quote_paths(&paths))),
                Err(e) => TerminalMsg::Failed(format!("Can't add the files: {e:#}")),
            };
            link.post(Msg::Terminal(at, msg));
        });
    }

    fn cell_under(&self, session: &SessionRef, x: f32, y: f32) -> Option<At> {
        let size = self.terminal_of(session)?.size;
        Some(cell_at(self.terminal_style(), size, x, y))
    }

    pub fn terminal_drag(&mut self, d: &mut Drag, _: &mut Tx) {
        let session = self.current.as_ref();
        let Some(at) = session.and_then(|s| self.cell_under(s, d.x, d.y)) else {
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

    /// Any terminal on screen can be scrolled, not only the current one.
    pub fn terminal_wheel(&mut self, session: &SessionRef, w: WheelEvent) -> bool {
        let Some(at) = self.cell_under(session, w.x, w.y) else {
            return false;
        };
        let lines = lines(self.terminal_style(), w.dy);
        let t = self.terminals.open.get_mut(session);
        if let Some(data) = t.and_then(|t| t.scroll(lines, at)) {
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
        self.current
            .as_ref()
            .map_or(super::COMPOSER, |at| self.field_of(at))
    }

    pub(super) fn field_of(&self, at: &SessionRef) -> &'static str {
        match find(&self.sections, at) {
            Some((_, s)) if s.kind == "terminal" => TERMINAL,
            _ => super::COMPOSER,
        }
    }
}
