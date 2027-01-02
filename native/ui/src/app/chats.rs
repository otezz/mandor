//! Opening chat sessions, keeping them current, and what the user does in them.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use rune::Tx;
use rune::edit::TextEdit;
use serde_json::{Value, json};

use super::compose::Suggest;
use super::mcp::is_own_command;
use super::menus::profiled;
use super::{ASIDE, App, Dialog, Link, Msg, Shown, transcript_key};
use crate::api::{Api, Unreadable};
use crate::chat::text::shell_words;
use crate::chat::{AskKind, ChatModel, Kind, Signal};
use crate::components::ROW_TOP;
use crate::conversation::{
    Attachment, Conversation, Draft, Load, Loaded, Location, Reply, reply, sent,
};
use crate::limits::{Account, Limits, accounts, known_accounts};
use crate::sessions::{Place, SessionRef, find};

/// Conversations kept up to date, so going back to one shows it at once.
const KEPT: usize = 6;
pub const COMPOSER: &str = "composer";

/// The part of the interface that shows chat sessions.
#[derive(Default)]
pub struct Chats {
    pub(super) open: HashMap<SessionRef, Conversation>,
    /// The kept sessions, the one last looked at first.
    pub(super) recent: Vec<SessionRef>,
    pub draft: Draft,
    pub(super) drafts: HashMap<SessionRef, Draft>,
    /// What is being sent, by the number it shows under, until it is known to have arrived.
    pub(super) on_the_way: Vec<(SessionRef, u64, Draft)>,
    /// What is still being made ready to add, by number, and the session it is for.
    pub(super) adding: Vec<(u64, SessionRef)>,
    pub(super) adds: u64,
    /// How many dialogs for questions on the side there were.
    pub(super) asides: u64,
    pub(super) waiting: Vec<Waiting>,
    /// A queued message being taken back to edit, with its pictures.
    editing: Option<(String, Vec<Attachment>)>,
    /// How far back in the sent messages the box is.
    recalled: usize,
    pub(super) suggest: Suggest,
    /// When Ctrl+X was pressed.
    pub(super) chord: Option<f64>,
    /// Pictures sent from here in full, by their small ones.
    pub(super) sent_whole: HashMap<Arc<str>, Arc<str>>,
}

/// A message to send once everything is added to it.
pub(super) struct Waiting {
    pub at: SessionRef,
    /// What was written when send was pressed: something else isn't sent by itself.
    text: String,
    /// The request it answers.
    ask: Option<String>,
}

impl Chats {
    fn is_adding(&self, at: &SessionRef) -> bool {
        self.adding.iter().any(|(_, a)| a == at)
    }

    /// Has something under way that needs its conversation.
    fn is_needed(&self, at: &SessionRef) -> bool {
        self.waiting.iter().any(|w| w.at == *at)
    }

    pub(super) fn looked_at(&mut self, at: &SessionRef) {
        self.recent.retain(|r| r != at);
        self.recent.insert(0, at.clone());
    }

    /// What is written for a session that is on screen without being the current one.
    pub fn draft_of(&self, at: &SessionRef) -> Option<&Draft> {
        self.drafts.get(at)
    }
}

/// The menu open over the message box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    /// The model and all else that a session's button offers.
    Model,
    /// Pages of it.
    OlderModels,
    Effort,
    Mode,
    /// Where to add something to the message from.
    Add,
    /// Those of the new session dialog.
    Place,
    Folder,
    Group,
    NewModel,
    /// What the session has used.
    Usage,
    /// What goes on in the background.
    Tasks,
    /// The sessions that want a look.
    Attention,
    /// The usage limits of every account.
    Limits,
    /// The colours for the title bar.
    Tint,
    /// Those of the settings page.
    Theme,
    Editor,
    Terminal,
    DefaultModel,
    /// That of the dialog that edits a group.
    GroupModel,
}

impl Menu {
    /// The picker that opens it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Model | Self::OlderModels | Self::Effort | Self::Mode => "pick-model",
            Self::Add => "add-files",
            Self::Place => "pick-place",
            Self::Folder => "pick-folder",
            Self::Group => "pick-group",
            Self::NewModel => "pick-new-model",
            Self::Usage => "usage",
            Self::Tasks => "pick-tasks",
            Self::Attention => "attention",
            Self::Limits => "limits",
            Self::Tint => "window-color",
            Self::Theme => "pick-theme",
            Self::Editor => "pick-editor",
            Self::Terminal => "pick-terminal",
            Self::DefaultModel => "pick-default-model",
            Self::GroupModel => "pick-group-model",
        }
    }
}

pub enum ChatMsg {
    /// The outcome of one read, by its number.
    Loaded(u64, Result<Loaded>),
    Image(String, Value),
    /// A call failed: worth a line in the conversation.
    Failed(String),
    /// What came of something the user asked Mandor to do.
    Said(String),
    /// Mandor has the message shown as being sent under this number.
    Sent(u64),
    /// A message that didn't go out goes back into the box.
    NotSent(u64, Draft, String),
    /// A call to an MCP server went out under this name, or didn't.
    ServerCall(String, Result<String>),
    /// The question of that dialog went out under this name, or didn't.
    Aside(u64, Result<String, String>),
    /// A queued message's pictures, before it is taken back.
    Editing(String, Vec<Attachment>),
    /// What came of sending this unsent message.
    Resent(String, Result<()>),
    /// An unsent message that was taken back to edit.
    TakenBack(Draft),
}

pub(super) fn with_profile(at: &SessionRef, mut args: Value) -> Value {
    if let Some(profile) = &at.place.profile {
        args["profileId"] = json!(profile);
    }
    args
}

/// The transcript, the snapshot of a session that is running, and what was never sent.
async fn opened(api: &Api, at: &SessionRef) -> Result<(Value, Option<Value>, Value)> {
    let machine = at.place.machine.as_ref();
    let id = json!({ "id": at.id });
    let args = with_profile(at, id.clone());
    match api.invoke_on(machine, "chat_open", args.clone()).await {
        Ok(mut both) => {
            let snapshot = Some(both["snapshot"].take()).filter(|s| !s.is_null());
            return Ok((both["history"].take(), snapshot, both["unsent"].take()));
        }
        // An older Mandor has only the two apart.
        Err(e) if e.to_string().contains("unknown command") => {}
        Err(e) => return Err(e),
    }
    let history = api.invoke_on(machine, "chat_history", args).await?;
    let snapshot = match api.invoke_on(machine, "chat_snapshot", id).await {
        Err(e) if e.is::<Unreadable>() => return Err(e),
        // It isn't running.
        snapshot => snapshot.ok(),
    };
    Ok((history, snapshot, Value::Null))
}

/// The full pictures of a message that waits, or was never sent.
async fn pictures_of(api: &Api, at: &SessionRef, uuid: &str) -> Result<Vec<Attachment>> {
    let args = json!({ "id": at.id, "uuid": uuid });
    let machine = at.place.machine.as_ref();
    let images = api.invoke_on(machine, "chat_queued_images", args).await?;
    let image = |i: &Value| {
        let media_type = i["media_type"].as_str()?;
        Some(Attachment::new(media_type, i["data"].as_str()?))
    };
    let images = images.as_array().into_iter().flatten();
    Ok(images.filter_map(image).collect())
}

async fn read(api: &Api, at: &SessionRef, cwd: &str, now_ms: u64) -> Result<Loaded> {
    let (history, snapshot, unsent) = opened(api, at).await?;
    let mut model = ChatModel::new(cwd, now_ms);
    model.load_history(history.as_array().map_or(&[], Vec::as_slice));
    if let Some(snapshot) = &snapshot {
        model.load_snapshot(snapshot);
    }
    model.set_unsent(&unsent);
    Ok(Loaded {
        model,
        running: snapshot.is_some(),
    })
}

pub(super) fn attachments(images: &[Attachment]) -> Vec<Value> {
    let image = |i: &Attachment| {
        json!({
            "media_type": i.media_type,
            "data": &*i.data,
            "thumb": &*i.thumb,
        })
    };
    images.iter().map(image).collect()
}

impl Link {
    pub(super) fn chat(&self, at: &SessionRef, msg: ChatMsg) {
        self.post(Msg::Chat(at.clone(), Box::new(msg)));
    }

    /// Runs `work` off the window's thread.
    pub(super) fn work(&self, work: impl AsyncFnOnce(&Link, &Api) + Send + 'static) {
        let Some(api) = self.api.clone() else { return };
        let link = self.clone();
        crate::task::run(async move || work(&link, &api).await);
    }

    /// A change to a session, whose failure shows in its conversation.
    fn on_chat(&self, at: &SessionRef, command: &'static str, mut args: Value) {
        let at = at.clone();
        args["id"] = json!(at.id);
        self.work(async move |link, api| {
            if let Err(e) = api
                .invoke_on(at.place.machine.as_ref(), command, args)
                .await
            {
                link.chat(&at, ChatMsg::Failed(format!("{e:#}")));
            }
        });
    }
}

impl App {
    pub fn conversation(&self) -> Option<&Conversation> {
        self.conversation_of(self.current.as_ref()?)
    }

    pub fn conversation_mut(&mut self) -> Option<&mut Conversation> {
        self.chats.open.get_mut(self.current.as_ref()?)
    }

    pub fn conversation_of(&self, at: &SessionRef) -> Option<&Conversation> {
        self.chats.open.get(at)
    }

    pub fn conversation_of_mut(&mut self, at: &SessionRef) -> Option<&mut Conversation> {
        self.chats.open.get_mut(at)
    }

    pub fn draft_text(&mut self) -> &mut TextEdit {
        &mut self.chats.draft.text
    }

    /// For made-up content.
    pub fn put_conversation(&mut self, at: SessionRef, c: Conversation) {
        self.chats.open.insert(at, c);
    }

    /// Puts this in the message box, which keeps the keyboard if it had it, and returns what
    /// was in there.
    pub(super) fn put_draft(&mut self, mut draft: Draft) -> Draft {
        draft.text.focused = self.chats.draft.text.focused;
        std::mem::replace(&mut self.chats.draft, draft)
    }

    /// What is written for a session, in the box or kept for when it is shown.
    pub(super) fn draft_for(&mut self, at: SessionRef) -> &mut Draft {
        if self.current.as_ref() == Some(&at) {
            &mut self.chats.draft
        } else {
            self.chats.drafts.entry(at).or_default()
        }
    }

    pub(super) fn swap_draft(&mut self, from: Option<SessionRef>) {
        self.menu = None;
        self.chats.recalled = 0;
        let old = self.put_draft(Draft::default());
        match from {
            _ if old.is_empty() => {}
            Some(from) => drop(self.chats.drafts.insert(from, old)),
            None => {}
        }
        let current = self.current.as_ref();
        let kept = current.and_then(|at| self.chats.drafts.remove(at));
        let mut kept = kept.unwrap_or_default();
        kept.decode(self.pictures.as_deref());
        self.put_draft(kept);
    }

    pub(super) fn show_session(&mut self) {
        if self.link.api.is_none() {
            return;
        }
        // The current one last, as it was looked at last.
        let mut panes = self.panes().to_vec();
        panes.sort_by_key(|at| self.current.as_ref() == Some(at));
        let known = |at: &SessionRef| {
            let (_, s) = find(&self.sections, at)?;
            Some((at.clone(), s.kind == "terminal", s.live))
        };
        let panes: Vec<_> = panes.iter().filter_map(known).collect();
        if panes.is_empty() {
            return;
        }
        for (at, ..) in &panes {
            self.chats.looked_at(at);
        }
        let kept = KEPT.min(self.chats.recent.len());
        for old in self.chats.recent.split_off(kept) {
            if self.chats.is_needed(&old) {
                self.chats.recent.push(old);
                continue;
            }
            self.chats.open.remove(&old);
            self.terminals.open.remove(&old);
        }
        for (at, terminal, live) in panes {
            if terminal {
                self.chats.open.remove(&at);
                self.show_terminal(&at, live);
            } else {
                self.terminals.open.remove(&at);
                let conversation = self.chats.open.entry(at).or_default();
                if matches!(conversation.load, Load::Failed(_)) {
                    conversation.reload();
                }
            }
        }
        self.show_streams();
    }

    /// Tells the server which sessions' events to send. Its reply starts the reading of those
    /// that haven't been read, so that no event falls between the two.
    pub(super) fn show_streams(&self) {
        let Some(api) = &self.link.api else { return };
        let (here, away): (Vec<_>, Vec<_>) = self
            .chats
            .recent
            .iter()
            .partition(|at| at.place.machine.is_none());
        api.show(here.iter().map(|at| at.id.as_str()));
        let away = away
            .iter()
            .filter_map(|at| Some((at.place.machine.as_deref()?, at.id.as_str())));
        api.watch_machines(&self.machine_ids(), away);
    }

    /// Reads a conversation once more that couldn't be read.
    pub fn read_again(&mut self, at: &SessionRef) {
        if let Some(c) = self.chats.open.get_mut(at) {
            c.reload();
        }
        self.show_streams();
    }

    /// The socket to where these are is new: nothing was sent since the last one closed.
    pub(super) fn reconnect_chats(&mut self, there: &impl Fn(&SessionRef) -> bool) {
        let panes = self.panes().to_vec();
        let needed: Vec<_> = self.chats.waiting.iter().map(|w| w.at.clone()).collect();
        let stays = |at: &SessionRef| panes.contains(at) || needed.contains(at) || !there(at);
        self.chats.recent.retain(stays);
        self.chats.open.retain(|at, _| stays(at));
        for (_, c) in self.chats.open.iter_mut().filter(|(at, _)| there(at)) {
            c.reload();
        }
        self.show_streams();
    }

    /// The server now sends these sessions' events.
    pub(super) fn streams_shown(&mut self, machine: Option<&str>, ids: &[&str]) {
        let now = self.now_ms();
        let mut read_now = Vec::new();
        for (at, c) in &mut self.chats.open {
            let there = at.place.machine.as_deref() == machine;
            if c.load == Load::Asked && there && ids.contains(&at.id.as_str()) {
                c.load = Load::Reading;
                read_now.push((at.clone(), c.reads));
            }
        }
        for (at, n) in read_now {
            let cwd = find(&self.sections, &at).map_or(String::new(), |(_, s)| s.cwd.clone());
            self.link.work(async move |link, api| {
                let loaded = read(api, &at, &cwd, now).await;
                link.chat(&at, ChatMsg::Loaded(n, loaded));
            });
        }
    }

    fn refs(&self, machine: Option<&str>, id: &str) -> Option<SessionRef> {
        let is = |at: &&SessionRef| at.id == id && at.place.machine.as_deref() == machine;
        self.chats.open.keys().find(is).cloned()
    }

    pub(super) fn chat_events(&mut self, machine: Option<&str>, p: &Value) -> bool {
        let now = self.now_ms();
        let Some(at) = p["id"].as_str().and_then(|id| self.refs(machine, id)) else {
            return false;
        };
        let c = self.chats.open.get_mut(&at).unwrap();
        c.receive(p["events"].as_array().map_or(&[], Vec::as_slice), now);
        self.act_on_signals(&at);
        self.on_screen(&at)
    }

    /// claude started or stopped behind a session.
    pub(super) fn chat_process(&mut self, machine: Option<&str>, p: &Value, up: bool) -> bool {
        let Some(at) = p["id"].as_str().and_then(|id| self.refs(machine, id)) else {
            return false;
        };
        let c = self.chats.open.get_mut(&at).unwrap();
        if up {
            c.reload();
            self.show_streams();
            return false;
        }
        c.running = false;
        c.model.ended(&p["unsent"]);
        self.on_screen(&at)
    }

    pub(super) fn chat_unsent(&mut self, machine: Option<&str>, p: &Value) -> bool {
        let Some(at) = p["id"].as_str().and_then(|id| self.refs(machine, id)) else {
            return false;
        };
        let c = self.chats.open.get_mut(&at).unwrap();
        c.take_unsent(&p["unsent"]);
        self.on_screen(&at)
    }

    fn act_on_signals(&mut self, at: &SessionRef) {
        let Some(c) = self.chats.open.get_mut(at) else {
            return;
        };
        for signal in std::mem::take(&mut c.model.signals) {
            match signal {
                Signal::TurnEnded => self.refresh_details(at),
                Signal::Moved => self.locate(at),
                Signal::Withdrawn { uuid, text } => {
                    let editing = self.chats.editing.take_if(|(id, _)| *id == uuid);
                    let (Some((_, images)), Some(text)) = (editing, text) else {
                        continue;
                    };
                    let draft = &mut self.chats.draft;
                    let typed = std::mem::take(&mut draft.text.text);
                    let both = [text, typed].map(|t| t.trim().to_owned());
                    let both: Vec<_> = both.into_iter().filter(|t| !t.is_empty()).collect();
                    draft.text.replace_text(both.join("\n"));
                    let end = draft.text.text.len();
                    draft.text.set_caret(end);
                    draft.images.splice(0..0, images);
                    draft.decode(self.pictures.as_deref());
                }
                Signal::Answer { request, response } => {
                    let Some(c) = self.chats.open.get_mut(at) else {
                        return;
                    };
                    let login = c.servers.login.is_some();
                    let over = c.servers.answered(&request, &response);
                    self.after_servers(at, over, login);
                    self.aside_answered(at, &request, &response);
                }
            }
        }
    }

    /// What changes with a turn but isn't in its events: the context used and the branch.
    fn refresh_details(&self, at: &SessionRef) {
        let Some(c) = self.chats.open.get(at).filter(|c| c.running) else {
            return;
        };
        self.control(at, json!({ "subtype": "get_context_usage" }));
        if c.model.info.effort.is_empty() {
            self.control(at, json!({ "subtype": "get_settings" }));
        }
        if !c.model.info.servers_known {
            self.control(at, json!({ "subtype": "mcp_status" }));
        }
        self.locate(at);
    }

    pub(super) fn locate(&self, at: &SessionRef) {
        let Some((_, session)) = find(&self.sections, at) else {
            return;
        };
        let args = json!({ "id": at.id, "cwd": session.cwd });
        // Only a running chat knows its own folder. For the others `chat_location` answers the
        // folder they were started from, even if they moved into a worktree.
        let chat_runs = session.live && session.kind == "chat";
        let of_worktree = (!chat_runs).then(|| profiled(&at.place, json!({ "id": at.id })));
        let at = at.clone();
        self.link.work(async move |link, api| {
            let machine = at.place.machine.as_ref();
            let mut found = Value::Null;
            let mut folder = "path";
            if let Some(args) = of_worktree {
                let worktree = api.invoke_on(machine, "session_worktree", args).await;
                found = worktree.unwrap_or_default();
            }
            if found.is_null() {
                // An older Mandor can't tell; the session's folder will do.
                let Ok(location) = api.invoke_on(machine, "chat_location", args).await else {
                    return;
                };
                (found, folder) = (location, "cwd");
            }
            let text = |key: &str| found[key].as_str().unwrap_or_default().to_owned();
            let location = Location {
                cwd: text(folder),
                branch: text("branch"),
            };
            link.post(Msg::Located(at, location));
        });
    }

    pub(super) fn chat_msg(&mut self, at: SessionRef, msg: ChatMsg) -> bool {
        let ended = match &msg {
            ChatMsg::Sent(id) | ChatMsg::NotSent(id, ..) => Some(*id),
            _ => None,
        };
        let Some(id) = ended else {
            return self.take_chat_msg(at, msg);
        };
        let way = &mut self.chats.on_the_way;
        if let Some(i) = way.iter().position(|(a, n, _)| *a == at && *n == id) {
            way.remove(i);
        }
        let changed = self.take_chat_msg(at, msg);
        self.keep_drafts();
        changed
    }

    fn take_chat_msg(&mut self, at: SessionRef, msg: ChatMsg) -> bool {
        let now = self.now_ms();
        let on_screen = self.on_screen(&at);
        let Some(c) = self.chats.open.get_mut(&at) else {
            if let ChatMsg::NotSent(_, draft, _) | ChatMsg::TakenBack(draft) = msg {
                self.draft_for(at).put_before(draft);
            }
            return false;
        };
        match msg {
            ChatMsg::Loaded(n, _) if n != c.reads => return false,
            ChatMsg::Loaded(_, Ok(loaded)) => {
                c.finish(loaded, now);
                self.act_on_signals(&at);
                self.refresh_details(&at);
                self.locate(&at);
            }
            ChatMsg::Loaded(_, Err(e)) => c.load = Load::Failed(format!("{e:#}")),
            ChatMsg::Image(key, image) => {
                let data = image["data"].as_str();
                let cache = self.pictures.as_deref();
                if data.and_then(|data| c.image(cache, &key, data)).is_none() {
                    c.missing.insert(key);
                }
            }
            ChatMsg::ServerCall(server, sent) => {
                let login = c.servers.login.is_some();
                if let Err(e) = &sent {
                    c.model.now_ms = now;
                    c.model.say(&format!("{e:#}"), true);
                }
                let over = c.servers.sent(&server, sent.ok());
                self.after_servers(&at, over, login);
            }
            ChatMsg::Said(words) => {
                c.model.now_ms = now;
                c.model.say(&words, false);
            }
            ChatMsg::Failed(why) => {
                c.retry();
                c.model.now_ms = now;
                c.model.say(&why, true);
            }
            ChatMsg::Sent(id) => c.arrived(id),
            ChatMsg::NotSent(id, draft, why) => {
                c.not_sent(id);
                c.model.now_ms = now;
                c.model.say(&why, true);
                self.draft_for(at).put_before(draft);
            }
            ChatMsg::Resent(uuid, sent) => {
                c.resending.remove(&uuid);
                if let Err(e) = sent {
                    c.model.now_ms = now;
                    c.model.say(&format!("{e:#}"), true);
                }
            }
            ChatMsg::TakenBack(mut draft) => {
                draft.decode(self.pictures.as_deref());
                self.draft_for(at).put_before(draft);
                self.keep_drafts();
            }
            ChatMsg::Aside(number, sent) => self.aside_sent(number, sent),
            ChatMsg::Editing(uuid, images) => {
                self.chats.editing = Some((uuid.clone(), images));
                let request = json!({ "subtype": "cancel_async_message", "message_uuid": uuid });
                self.control(&at, request);
            }
        }
        on_screen
    }

    pub(super) fn say_failed(&mut self, at: &SessionRef, whys: &[String]) {
        let now = self.now_ms();
        if let Some(c) = self.chats.open.get_mut(at) {
            c.model.now_ms = now;
            for why in whys {
                c.model.say(why, true);
            }
        }
    }

    pub(super) fn control(&self, at: &SessionRef, request: Value) {
        self.link
            .on_chat(at, "chat_control", json!({ "request": request }));
    }

    fn control_current(&self, request: Value) {
        if let Some(at) = &self.current {
            self.control(at, request);
        }
    }

    pub fn toggle_row(&mut self, row: &str) {
        if let Some(c) = self.conversation_mut() {
            c.toggle(row);
        }
    }

    pub fn set_at_bottom(&mut self, at: &SessionRef, at_bottom: bool) {
        if let Some(c) = self.conversation_of_mut(at) {
            c.at_bottom = at_bottom;
        }
    }

    /// Brings the user's own message before or after this place to the top of the view, or the
    /// conversation's start or end where there is none.
    pub fn go_to_own(&self, at: &SessionRef, back: bool, tx: &mut Tx) {
        let Some(c) = self.conversation_of(at) else {
            return;
        };
        let start = || c.model.entries.first().filter(|_| back).map(|e| e.id);
        match c.own_message(back).or_else(start) {
            Some(id) => {
                tx.scroll_key_to(format!("{}/rows/entry-{id}", transcript_key(at)), ROW_TOP)
            }
            None => tx.scroll_to_bottom(transcript_key(at)),
        }
    }

    /// Fetches the picture a tool call returned.
    pub fn want_result(&mut self, tool_use: &str) {
        if let Some(at) = self.current.clone() {
            self.want_image(&at, tool_use, json!({ "toolUseId": tool_use }));
        }
    }

    /// Fetches a picture the transcript holds, once, to be known as `key`.
    pub(super) fn want_image(&mut self, at: &SessionRef, key: &str, which: Value) {
        let Some(c) = self.chats.open.get_mut(at) else {
            return;
        };
        if !c.wanted.insert(key.to_owned()) {
            return;
        }
        let (at, key) = (at.clone(), key.to_owned());
        self.link.work(async move |link, api| {
            let mut args = with_profile(&at, which);
            args["id"] = json!(at.id);
            match api
                .invoke_on(at.place.machine.as_ref(), "chat_image", args)
                .await
            {
                Ok(image) => link.chat(&at, ChatMsg::Image(key, image)),
                Err(e) => {
                    log::warn!("{e:#}");
                    link.chat(&at, ChatMsg::Image(key, Value::Null));
                }
            }
        });
    }

    pub fn is_busy(&self) -> bool {
        self.conversation().is_some_and(|c| c.model.busy)
    }

    /// Sends what is in the box: a message, a shell command (`!ls`), or what to do instead of
    /// the thing claude asks to do. While something is still being added, it waits for that.
    pub fn send(&mut self, tx: &mut Tx) {
        let Some(at) = self.current.clone() else {
            return;
        };
        self.chats.draft.text.finish_composition();
        let ask = self.first_ask(&at);
        if self.chats.is_adding(&at) && !is_own_command(&self.chats.draft.text.text) {
            let nothing = ask.is_none() && self.chats.draft.shell_command().as_deref() == Some("");
            if !nothing && self.link.can_write() && self.chats.open.contains_key(&at) {
                let text = self.chats.draft.text.text.clone();
                self.chats.waiting.retain(|w| w.at != at);
                self.chats.waiting.push(Waiting { at, text, ask });
            }
            return;
        }
        if self.send_draft(&at, ask) {
            tx.scroll_to_bottom(transcript_key(&at));
        }
        // With the question already asked, a phone's keyboard would only cover the answer.
        if let Some(Dialog::Aside(aside)) = &self.dialog
            && !(self.phone && aside.waits())
        {
            tx.focus_when_shown(ASIDE, false);
        }
        self.keep_drafts();
    }

    /// Whether the message goes by itself once everything is added to it.
    pub fn waits_to_send(&self, at: &SessionRef) -> bool {
        let current = self.current.as_ref() == Some(at);
        let draft = match current {
            true => Some(&self.chats.draft),
            false => self.chats.draft_of(at),
        };
        let written = draft.map_or("", |d| d.text.text.as_str());
        let waits = |w: &Waiting| w.at == *at && w.text == written;
        self.chats.waiting.iter().any(waits)
    }

    /// Whether something is on its way into the message.
    pub fn is_adding(&self, at: &SessionRef) -> bool {
        self.chats.is_adding(at)
    }

    /// Something was added, or `failed` to be: sends the message that waited for the last of it.
    pub(super) fn send_waiting(&mut self, at: &SessionRef, failed: bool) {
        if !failed && self.chats.is_adding(at) {
            return;
        }
        let waits = self.waits_to_send(at);
        let Some(i) = self.chats.waiting.iter().position(|w| w.at == *at) else {
            return;
        };
        let ask = self.chats.waiting.remove(i).ask;
        if !waits {
            return;
        }
        let why = if failed {
            "The message wasn't sent, because not everything could be added to it."
        } else if !self.link.can_write() || !self.chats.open.contains_key(at) {
            "The message wasn't sent, because its session can't be reached."
        } else if ask.is_some() && ask != self.first_ask(at) && self.no_pictures(at) {
            "The answer wasn't sent, because Claude no longer waits for it."
        } else {
            self.send_draft(at, ask);
            return self.keep_drafts();
        };
        self.say_failed(at, &[why.to_owned()]);
        if !self.on_screen(at) {
            self.say_trouble(why.to_owned());
        }
    }

    fn no_pictures(&mut self, at: &SessionRef) -> bool {
        self.draft_for(at.clone()).images.is_empty()
    }

    fn first_ask(&self, at: &SessionRef) -> Option<String> {
        let c = self.chats.open.get(at)?;
        c.model.asks.first().map(|a| a.id.clone())
    }

    /// Takes what is written for a session, to send it.
    fn take_draft(&mut self, at: &SessionRef) -> Draft {
        match self.current.as_ref() == Some(at) {
            true => self.put_draft(Draft::default()),
            false => self.chats.drafts.remove(at).unwrap_or_default(),
        }
    }

    /// Sends what is written for a session, as the answer to `ask` if there is one. Whether it
    /// shows as a message now.
    fn send_draft(&mut self, at: &SessionRef, ask: Option<String>) -> bool {
        let writable = self.link.can_write();
        let draft = self.draft_for(at.clone());
        if draft.is_empty() || !writable {
            return false;
        }
        let text = draft.message();
        let command = draft.shell_command();
        let pictures = !draft.images.is_empty();
        if !self.chats.open.contains_key(at) {
            return false;
        }
        if self.own_command(&text) {
            self.take_draft(at);
            return false;
        }
        if ask.is_some() && !pictures {
            self.take_draft(at);
            self.answer_instead(at, text);
            return false;
        }
        if command.as_deref() == Some("") {
            return false;
        }
        let Some(c) = self.chats.open.get_mut(at) else {
            return false;
        };
        if text == "/clear" || text.starts_with("/clear ") {
            c.model.say(
                "/clear isn't supported in chat sessions yet. Start a new session instead.",
                false,
            );
            return false;
        }
        let running = c.running;
        let draft = self.take_draft(at);
        for i in &draft.images {
            self.chats
                .sent_whole
                .insert(i.thumb.clone(), i.data.clone());
        }
        self.chats.recalled = 0;
        let thumbs = draft.images.iter().map(|i| Some(i.thumb.to_string()));
        let shown = command.as_deref().map_or_else(|| text.clone(), shell_words);
        let Some(sending) = self
            .conversation_of_mut(at)
            .map(|c| c.show_sending(shown, thumbs.collect()))
        else {
            return false;
        };
        let on_the_way = (at.clone(), sending, draft.clone());
        self.chats.on_the_way.push(on_the_way);
        let at = at.clone();
        self.link.work(async move |link, api| {
            let machine = at.place.machine.as_ref();
            let sent = async || -> Result<()> {
                if !running {
                    let args = with_profile(&at, json!({ "id": at.id }));
                    api.invoke_on(machine, "session_resume", args).await?;
                }
                let (what, args) = match command {
                    Some(command) => ("chat_bash", json!({ "id": at.id, "command": command })),
                    None => {
                        let images = attachments(&draft.images);
                        let args = json!({ "id": at.id, "text": text, "images": images });
                        ("chat_send", args)
                    }
                };
                api.invoke_on(machine, what, args).await?;
                Ok(())
            };
            let told = match sent().await {
                Ok(()) => ChatMsg::Sent(sending),
                Err(e) => ChatMsg::NotSent(sending, draft, format!("{e:#}")),
            };
            link.chat(&at, told);
        });
        true
    }

    pub fn stop(&mut self) {
        self.control_current(json!({ "subtype": "interrupt" }));
    }

    /// Has claude stop and take the queued messages now, or only this one.
    pub fn send_now(&mut self, uuid: Option<&str>) {
        let mut request = json!({ "subtype": "interrupt", "send_now": true });
        if let Some(uuid) = uuid {
            request["message_uuid"] = json!(uuid);
        }
        self.control_current(request);
    }

    /// Takes a queued message back into the box.
    pub fn edit_queued(&mut self, uuid: &str) {
        let Some(at) = self.current.clone() else {
            return;
        };
        let uuid = uuid.to_owned();
        self.link.work(async move |link, api| {
            let images = pictures_of(api, &at, &uuid).await.unwrap_or_default();
            link.chat(&at, ChatMsg::Editing(uuid, images));
        });
    }

    /// Sends a message after all that claude never got, starting the session if needed.
    pub fn send_unsent(&mut self, uuid: &str) {
        let Some(at) = self.current.clone() else {
            return;
        };
        let new = |c: &mut Conversation| c.resending.insert(uuid.to_owned());
        if !self.conversation_mut().is_some_and(new) {
            return;
        }
        let uuid = uuid.to_owned();
        self.link.work(async move |link, api| {
            let args = with_profile(&at, json!({ "id": at.id, "uuid": uuid }));
            let machine = at.place.machine.as_ref();
            let sent = api.invoke_on(machine, "chat_unsent_send", args).await;
            link.chat(&at, ChatMsg::Resent(uuid, sent.map(drop)));
        });
    }

    pub fn remove_unsent(&mut self, uuid: &str) {
        let here = self.conversation_mut();
        if here.is_some_and(|c| c.model.take_unsent_here(uuid).is_some()) {
            return;
        }
        if let Some(at) = &self.current {
            let args = with_profile(at, json!({ "uuid": uuid }));
            self.link.on_chat(at, "chat_unsent_remove", args);
        }
    }

    /// Takes a message that claude never got back into the box.
    pub fn edit_unsent(&mut self, uuid: &str) {
        let Some(at) = self.current.clone() else {
            return;
        };
        let here = self.conversation_mut();
        if let Some(Kind::User { text, images }) = here.and_then(|c| c.model.take_unsent_here(uuid))
        {
            let mut draft = Draft::default();
            draft.text.replace_text(text);
            self.chats.draft.put_before(draft);
            self.keep_drafts();
            if !images.is_empty() {
                self.say_failed(
                    &at,
                    &["Its pictures were lost when the session stopped".into()],
                );
            }
            return;
        }
        let words = self.conversation().and_then(|c| c.model.unsent_text(uuid));
        let Some(words) = words.map(str::to_owned) else {
            return;
        };
        let uuid = uuid.to_owned();
        self.link.work(async move |link, api| {
            let machine = at.place.machine.as_ref();
            // Not taken back without its pictures: they are nowhere else.
            let back = async || -> Result<Draft> {
                let images = pictures_of(api, &at, &uuid).await?;
                let mut draft = Draft {
                    images,
                    ..Draft::default()
                };
                draft.text.replace_text(words);
                let args = with_profile(&at, json!({ "id": at.id, "uuid": uuid }));
                api.invoke_on(machine, "chat_unsent_remove", args).await?;
                Ok(draft)
            };
            let told = match back().await {
                Ok(draft) => ChatMsg::TakenBack(draft),
                Err(e) => ChatMsg::Failed(format!("{e:#}")),
            };
            link.chat(&at, told);
        });
    }

    fn respond(&mut self, response: Value) {
        if let Some(at) = self.current.clone() {
            self.respond_in(&at, response);
        }
    }

    fn respond_in(&mut self, at: &SessionRef, response: Value) {
        let readonly = self.link.api.as_ref().is_some_and(Api::readonly);
        let Some(ask) = self
            .conversation_of_mut(at)
            .and_then(|c| c.model.asks.first_mut())
            .filter(|a| !a.answering)
        else {
            return;
        };
        ask.answering = !readonly;
        let args = json!({ "requestId": ask.id, "response": response });
        self.link.on_chat(at, "chat_permission", args);
    }

    pub fn reply(&mut self, with: Reply) {
        let ask = self.conversation().and_then(|c| c.model.asks.first());
        if let Some(response) = ask.map(|ask| reply(ask, with)) {
            self.respond(response);
        }
    }

    pub fn flip_plan(&mut self) {
        let found = self.find.take().is_some();
        let Some(c) = self.conversation_mut() else {
            return;
        };
        // Looking for something had only covered it.
        if !(found && c.plan().is_some_and(|(.., shown)| shown)) {
            c.flip_plan();
        }
    }

    /// Sends the answers to claude's questions once all are given.
    pub fn send_answers(&mut self) {
        if let Some(response) = self.conversation().and_then(Conversation::answered) {
            self.respond(response);
        }
    }

    /// A single question needs no more than its answer.
    fn send_only_answer(&mut self) {
        if self
            .conversation()
            .is_some_and(|c| c.questions().len() == 1)
        {
            self.send_answers();
        }
    }

    fn answer_instead(&mut self, at: &SessionRef, text: String) {
        let Some(c) = self.conversation_of_mut(at) else {
            return;
        };
        let Some(ask) = c.model.asks.first() else {
            return;
        };
        let response = match &ask.kind {
            AskKind::Questions(all) => {
                let only = all.len() == 1;
                c.write_answer(text);
                only.then(|| c.answered()).flatten()
            }
            _ => Some(reply(ask, Reply::Instead(text))),
        };
        if let Some(response) = response {
            self.respond_in(at, response);
        }
    }

    pub fn pick(&mut self, question: usize, option: usize) {
        let Some(c) = self.conversation_mut() else {
            return;
        };
        c.pick(question, option);
        if !c.questions().get(question).is_some_and(|q| q.several) {
            self.send_only_answer();
        }
    }

    pub fn forget_own_answer(&mut self, question: usize) {
        if let Some(c) = self.conversation_mut() {
            c.forget_own(question);
        }
    }

    pub fn set_mode(&mut self, mode: &str) {
        if let Some(c) = self.conversation_mut() {
            mode.clone_into(&mut c.model.info.mode);
        }
        self.control_current(json!({ "subtype": "set_permission_mode", "mode": mode }));
    }

    pub fn set_model(&mut self, model: &str) {
        if let Some(c) = self.conversation_mut() {
            model.clone_into(&mut c.model.info.model);
            // Another model can have another default.
            c.model.info.effort.clear();
        }
        self.control_current(json!({ "subtype": "set_model", "model": model }));
        self.control_current(json!({ "subtype": "get_settings" }));
    }

    pub fn set_effort(&mut self, effort: &str) {
        let mut settings = json!({ "effortLevel": effort });
        if let Some(c) = self.conversation_mut() {
            effort.clone_into(&mut c.model.info.effort);
            // Another effort alone turns it off.
            if c.model.info.ultracode {
                settings["ultracode"] = true.into();
            }
        }
        self.flag_settings(&settings);
    }

    pub fn toggle_ultracode(&mut self) {
        let Some(c) = self.conversation_mut() else {
            return;
        };
        let on = !c.model.info.ultracode;
        c.model.info.ultracode = on;
        self.flag_settings(&json!({ "ultracode": on }));
        // It may not be allowed.
        self.control_current(json!({ "subtype": "get_settings" }));
    }

    fn flag_settings(&self, settings: &serde_json::Value) {
        self.control_current(json!({ "subtype": "apply_flag_settings", "settings": settings }));
    }

    pub fn choose(&mut self, value: &str) {
        match self.menu.take() {
            Some(Menu::Mode) => self.set_mode(value),
            Some(Menu::Model | Menu::OlderModels) => self.set_model(value),
            Some(Menu::Effort) => self.set_effort(value),
            _ => {}
        }
    }

    pub fn detach(&mut self, i: usize) {
        if i < self.chats.draft.images.len() {
            self.chats.draft.images.remove(i);
        }
    }

    /// Up in an empty box takes back the last queued message, or else goes through the
    /// messages sent before; Down comes back.
    pub fn recall(&mut self, step: isize) -> bool {
        let Some(c) = self.conversation() else {
            return false;
        };
        let typed = &self.chats.draft.text.text;
        let at = self.chats.recalled;
        let shown = at.checked_sub(1).and_then(|i| sent(&c.model).nth(i));
        let untouched = if at == 0 {
            typed.is_empty()
        } else {
            shown == Some(typed)
        };
        if !untouched {
            self.chats.recalled = 0;
            return false;
        }
        if at == 0
            && step > 0
            && let Some(uuid) = c.model.last_queued().map(str::to_owned)
        {
            self.edit_queued(&uuid);
            return true;
        }
        let Some(to) = at.checked_add_signed(step) else {
            return false;
        };
        let text = match to {
            0 => String::new(),
            n => match sent(&c.model).nth(n - 1) {
                Some(text) => text.to_owned(),
                None => return true,
            },
        };
        self.chats.recalled = to;
        let end = text.len();
        self.chats.draft.text.replace_text(text);
        self.chats.draft.text.set_caret(end);
        true
    }

    /// What claude suggests to write, while the box is empty.
    pub fn suggested(&self) -> Option<&str> {
        let model = &self.conversation()?.model;
        let free = !model.busy && model.asks.is_empty() && self.chats.draft.is_empty();
        (free && !model.suggestion.is_empty()).then_some(&model.suggestion)
    }

    /// Writes what claude suggests into the empty box.
    pub fn take_suggestion(&mut self) -> bool {
        let Some(suggestion) = self.suggested().map(str::to_owned) else {
            return false;
        };
        let end = suggestion.len();
        self.chats.draft.text.replace_text(suggestion);
        self.chats.draft.text.set_caret(end);
        true
    }

    /// The folder a session works in.
    pub fn folder_of(&self, at: &SessionRef) -> &str {
        let now = self.locations.get(at).map(|l| l.cwd.as_str());
        let saved = || find(&self.sections, at).map_or("", |(_, s)| s.cwd.as_str());
        now.filter(|cwd| !cwd.is_empty()).unwrap_or_else(saved)
    }

    /// The git branch in that folder, or nothing.
    pub fn branch_of(&self, at: &SessionRef) -> &str {
        self.locations.get(at).map_or("", |l| &l.branch)
    }

    /// The computer and profile a session is on.
    pub fn place_name(&self, at: &SessionRef) -> String {
        self.section_name(&at.place)
    }

    /// The account to tell the limits of: that of the session on screen, or else the one that
    /// has least left. With its name if there are several.
    pub fn limits(&self) -> Option<(Account, String)> {
        let now = self.now_ms();
        let other_page = self.settings.is_some() || self.start.page || self.shown == Shown::List;
        let at = self.current.as_ref().filter(|_| !other_page);
        let own = at.and_then(|at| self.account_of(&at.place));
        let known = known_accounts(&self.sections, now);
        let only = known.len() < 2;
        let least = |a: &Account, b: &Account| a.fullest(now).total_cmp(&b.fullest(now));
        let is_own = own.is_some() || at.is_none();
        let account = own.or_else(|| known.into_iter().max_by(least))?;
        let name = match only && is_own {
            true => String::new(),
            false => self.section_name(&account.places[0]),
        };
        Some((account, name))
    }

    /// The claude account that the sessions of a place use, once its limits were told.
    fn account_of(&self, place: &Place) -> Option<Account> {
        let mut all = accounts(&self.sections, self.now_ms()).into_iter();
        all.find(|a| a.places.contains(place))
    }

    /// How much is used of the limits of the account of a session.
    pub fn limits_of(&self, at: &SessionRef) -> Limits {
        let account = self.account_of(&at.place);
        account.map_or_else(Limits::default, |a| a.limits)
    }

    /// What a list of sessions is called.
    pub fn section_name(&self, place: &Place) -> String {
        let section = self.sections.iter().find(|s| s.place == *place);
        let heading = section.and_then(|s| s.heading.as_ref());
        heading.map_or_else(|| self.own_name(), |h| h.name.clone())
    }

    /// What the computer is called whose Mandor this talks to.
    pub fn own_name(&self) -> String {
        match self.phone {
            true => self.main_name(),
            false => "This computer".into(),
        }
    }
}

/// A folder with the home folder as `~`, whoever's home it is.
pub fn short_path(path: &str) -> String {
    for homes in ["/home/", "/Users/"] {
        if let Some(rest) = path.strip_prefix(homes) {
            return match rest.split_once('/') {
                Some((_, inside)) => format!("~/{inside}"),
                None => "~".into(),
            };
        }
    }
    path.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;
    use rune::TextEdit;

    fn draft(text: &str) -> Draft {
        Draft {
            text: TextEdit::new(text),
            ..Draft::default()
        }
    }

    #[test]
    fn a_message_that_was_not_sent_is_never_lost() {
        let mut app = demo::app();
        let at = app.current.clone().unwrap();
        let not_sent = |text: &str| ChatMsg::NotSent(0, draft(text), "no".into());
        app.chat_msg(at.clone(), not_sent("first"));
        assert_eq!(app.chats.draft.text.text, "first");
        app.put_draft(draft("newer"));
        app.chat_msg(at.clone(), not_sent("second"));
        assert_eq!(app.chats.draft.text.text, "second\n\nnewer");
        let closed = demo::here("closed");
        app.chats.drafts.insert(closed.clone(), draft("newer"));
        app.chat_msg(closed.clone(), not_sent("third"));
        assert_eq!(app.chats.drafts[&closed].text.text, "third\n\nnewer");
    }

    #[test]
    fn a_new_number_shows_in_every_session_of_the_account() {
        let mut app = demo::two_accounts();
        let five = |app: &App, at: &SessionRef| {
            let limits = app.limits_of(at);
            limits.five_hour.map(|w| w.brief(app.now_ms()))
        };
        let (own, quiet, other) = (
            demo::here("stream"),
            demo::here("keys"),
            app.split[1].clone(),
        );
        assert_eq!(five(&app, &own).as_deref(), Some("51%"));
        let at = |minutes: u64| app.now_ms() + minutes * 60_000;
        let news = |percent: u64, read_at: u64| {
            serde_json::json!({ "profileId": "", "limits": {
                "fiveHour": { "percent": percent, "resetsAt": at(130), "readAt": read_at } } })
        };
        let (more, less) = (news(52, at(0)), news(7, at(1)));
        assert!(app.on_event(None, "limits", &more));
        assert!(!app.on_event(None, "limits", &more), "nothing new");
        for at in [&own, &quiet] {
            assert_eq!(five(&app, at).as_deref(), Some("52%"));
        }
        assert_eq!(five(&app, &other).as_deref(), Some("–"));
        app.on_event(None, "limits", &less);
        assert_eq!(five(&app, &quiet).as_deref(), Some("7%"), "it can go down");
        let gone = serde_json::json!({ "profileId": "", "limits": null });
        assert!(app.on_event(None, "limits", &gone));
        assert_eq!(app.limits_of(&own), Limits::default());
    }

    #[test]
    fn a_phone_names_the_account_unless_it_is_the_only_one() {
        let mut app = demo::with_limits(demo::app(), 73.0);
        app.shown = Shown::Session;
        assert_eq!(app.limits().unwrap().1, "");
        app.current = Some(demo::two_accounts().split[1].clone());
        assert_ne!(app.limits().unwrap().1, "", "not those of this session");
        let mut two = demo::two_accounts();
        two.shown = Shown::Session;
        two.current = Some(two.split[1].clone());
        let (account, name) = two.limits().unwrap();
        assert_eq!(
            (account.fullest(two.now_ms()), &*name),
            (34.0, "Studio Mac")
        );
    }

    #[test]
    fn only_a_conversation_has_an_end_to_go_to() {
        let app = demo::app();
        let at = app.current.clone().unwrap();
        let env = rune::Env::new(true, 1.0);
        let mut rt = rune::Runtime::new(app, crate::views::root, (1240.0, 1500.0), env);
        rt.frame(0.0);
        rt.state.set_at_bottom(&at, false);
        rt.invalidate();
        rt.frame(0.02);
        assert!(rt.find("jump").is_some());
        rt.state.chats.open.get_mut(&at).unwrap().model = ChatModel::new("", 0);
        rt.invalidate();
        rt.frame(0.02);
        assert!(rt.find("jump").is_none());
    }

    #[test]
    fn a_phone_takes_a_suggestion_and_adds_photos_by_touch() {
        let mut app = demo::app();
        app.on_phone();
        app.shown = crate::app::Shown::Session;
        let at = app.current.clone().unwrap();
        let model = &mut app.chats.open.get_mut(&at).unwrap().model;
        (model.busy, model.suggestion) = (false, "Run the tests".into());
        let env = rune::Env::new(true, 1.0);
        let mut rt = rune::Runtime::new(app, crate::views::root, (393.0, 800.0), env);
        rt.frame(0.0);
        rt.click("take-suggestion");
        rt.frame(0.02);
        assert_eq!(rt.state.chats.draft.text.text, "Run the tests");
        assert!(rt.find("take-suggestion").is_none());
        rt.click(Menu::Add.key());
        rt.frame(0.02);
        assert!(rt.find("add-Files").is_some());
        assert!(rt.find("add-Camera").is_none(), "without one");
        rt.click("add-Photos");
        rt.frame(0.02);
        assert!(rt.state.menu.is_none());
    }

    #[test]
    fn a_phones_camera_adds_a_picture_to_the_session_it_was_opened_for() {
        struct Fake;
        impl crate::app::Camera for Fake {
            fn shoot(&self, taken: crate::app::Taken) {
                taken(Err("No camera today".into()));
            }
        }
        let mut app = demo::app();
        app.on_phone();
        app.on_camera(&Fake);
        app.shown = crate::app::Shown::Session;
        let at = app.current.clone().unwrap();
        let env = rune::Env::new(true, 1.0);
        let mut rt = rune::Runtime::new(app, crate::views::root, (393.0, 800.0), env);
        rt.frame(0.0);
        rt.click(Menu::Add.key());
        rt.frame(0.02);
        rt.click("add-Camera");
        assert!(rt.state.menu.is_none());
        let app = &mut rt.state;
        app.shot(at.clone(), Err("No camera today".into()));
        assert_eq!(app.said().unwrap().words, "No camera today");
        app.current = None;
        app.shot(at.clone(), Ok(vec![0; 4]));
        assert_eq!(app.chats.adding.last().unwrap().1, at);
    }

    #[test]
    fn an_unsent_message_comes_back_into_the_box_with_its_picture() {
        let mut app = crate::demo::unsent();
        let at = app.current.clone().unwrap();
        app.chats.draft.text.replace_text("written since");
        let mut back = Draft {
            images: vec![Attachment::new("image/png", "ZnVsbA==")],
            ..Draft::default()
        };
        back.text.replace_text("never sent");
        app.chat_msg(at.clone(), ChatMsg::TakenBack(back));
        let draft = &app.chats.draft;
        assert_eq!(draft.text.text, "never sent\n\nwritten since");
        assert_eq!(&*draft.images[0].data, "ZnVsbA==");

        app.conversation_mut().unwrap().resending = ["u1".into()].into();
        app.chat_msg(at, ChatMsg::Resent("u1".into(), Err(anyhow::anyhow!("no"))));
        assert!(app.conversation().unwrap().resending.is_empty());
    }

    #[test]
    fn what_an_older_mandor_lost_is_taken_back_from_here() {
        let mut app = crate::demo::app();
        app.chats.draft = Draft::default();
        let sent = |n: u64, images: Value| {
            json!({"type": "mandor_user", "text": format!("m{n}"), "images": images,
                "queued": n, "uuid": format!("u{n}")})
        };
        let c = app.conversation_mut().unwrap();
        let all = [
            sent(1, json!([])),
            sent(2, json!([null])),
            sent(3, json!([])),
        ];
        c.model.apply_events(&all);
        c.model.ended(&Value::Null);
        app.edit_unsent("u2");
        assert_eq!(app.chats.draft.text.text, "m2");
        app.remove_unsent("u1");
        let left = &app.conversation().unwrap().model;
        assert_eq!(left.unsent.len(), 1);
        assert_eq!(left.unsent_text("u3"), Some("m3"));
        let last = left.entries.last().and_then(|e| match &e.kind {
            Kind::Note { text, .. } => Some(text.as_str()),
            _ => None,
        });
        assert!(last.is_some_and(|n| n.contains("pictures were lost")));
    }

    /// What is on screen of a session that was opened with these answers.
    fn open_with(answers: Vec<&'static str>) -> Conversation {
        let (base, _asked) = crate::api::tests::answering(answers.leak());
        let api = Api::new(base, "t".into(), false);
        let at = crate::demo::here("stream");
        let loaded = futures::executor::block_on(read(&api, &at, "/w", 0));
        let mut app = crate::demo::app();
        let mut c = Conversation::default();
        c.load = Load::Reading;
        let number = c.reads;
        app.put_conversation(at.clone(), c);
        app.chat_msg(at.clone(), ChatMsg::Loaded(number, loaded));
        app.chats.open.remove(&at).unwrap()
    }

    #[test]
    fn a_long_conversation_opens_whole_and_one_that_can_not_be_read_says_so() {
        use crate::api::tests::whole;
        let said = |n: usize| json!({ "type": "user", "message": { "content": format!("{n} {}", "word ".repeat(450)) } });
        let event = |n: usize| {
            let mut ev = said(n);
            ev["seq"] = json!(n + 1);
            ev
        };
        let history: Vec<_> = (0..600).map(said).collect();
        let events: Vec<_> = (0..5000).map(event).collect();
        let long = json!({ "history": history, "unsent": [],
            "snapshot": { "events": events, "busy": false } });
        let long = long.to_string();
        assert!(long.len() > 11 << 20);
        let c = open_with(vec![whole(&long)]);
        assert_eq!((&c.load, c.model.entries.len()), (&Load::Ready, 5600));

        let unknown =
            "400 Bad\r\nContent-Length: 38\r\n\r\n{\"error\":\"unknown command: chat_open\"}";
        for answers in [
            vec![whole(&long[..long.len() - 9])],
            vec![whole("<html></html>")],
            // An older Mandor, of which only the end is missing.
            vec![unknown, whole("[]"), whole("{\"events\":[")],
        ] {
            let c = open_with(answers);
            assert!(matches!(c.load, Load::Failed(_)), "{:?}", c.load);
        }

        let new =
            json!({ "history": [], "snapshot": { "events": [], "busy": false }, "unsent": [] });
        let c = open_with(vec![whole(&new.to_string())]);
        assert!(c.load == Load::Ready && c.is_empty());
    }

    #[test]
    fn a_session_opens_with_one_request_or_two_at_an_older_mandor() {
        const BOTH: &str =
            "200 OK\r\nContent-Length: 40\r\n\r\n{\"history\":[1],\"snapshot\":{\"busy\":true}}";
        const STOPPED: &str =
            "200 OK\r\nContent-Length: 31\r\n\r\n{\"history\":[1],\"snapshot\":null}";
        const UNKNOWN: &str =
            "400 Bad\r\nContent-Length: 38\r\n\r\n{\"error\":\"unknown command: chat_open\"}";
        const FAILED: &str = "400 Bad\r\nContent-Length: 19\r\n\r\n{\"error\":\"no disk\"}";
        const HISTORY: &str = "200 OK\r\nContent-Length: 3\r\n\r\n[1]";
        const BUSY: &str = "200 OK\r\nContent-Length: 13\r\n\r\n{\"busy\":true}";
        let cases: [(&'static [&'static str], &[&str], Option<bool>); 5] = [
            (&[BOTH], &["chat_open"], Some(true)),
            (&[STOPPED], &["chat_open"], Some(false)),
            (
                &[UNKNOWN, HISTORY, BUSY],
                &["chat_open", "chat_history", "chat_snapshot"],
                Some(true),
            ),
            (
                &[UNKNOWN, HISTORY, FAILED],
                &["chat_open", "chat_history", "chat_snapshot"],
                Some(false),
            ),
            (&[FAILED], &["chat_open"], None),
        ];
        for (answers, commands, running) in cases {
            let (base, asked) = crate::api::tests::answering(answers);
            let api = Api::new(base, "t".into(), false);
            let got = futures::executor::block_on(opened(&api, &crate::demo::here("a"))).ok();
            assert_eq!(got.as_ref().map(|(_, s, _)| s.is_some()), running);
            assert!(got.is_none_or(|(history, ..)| history == json!([1])));
            let asked: Vec<_> = asked.iter().collect();
            assert_eq!(asked.len(), commands.len());
            for (request, command) in asked.iter().zip(commands) {
                assert!(request.starts_with(&format!("post /api/invoke/{command} ")));
            }
        }
    }
}
