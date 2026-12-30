//! An open chat session: its conversation, what is unfolded in it, and what the user is
//! writing. `App` keeps the last few, so switching back shows them at once.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use base64::Engine as _;
use rune::edit::TextEdit;
use rune::{Image, ImageCache};
use serde_json::{Value, json};

use crate::chat::mcp::Work;
use crate::chat::text::shell_words;
use crate::chat::{Ask, AskKind, ChatModel, Entry, Kind, Question};
use crate::pictures::quote_paths;
use crate::typing::typed;

/// A change bigger than this stays folded until it is asked for.
const SMALL_DIFF: usize = 14;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Load {
    /// Waiting for the server to say that it sends this session's events.
    #[default]
    Asked,
    Reading,
    Ready,
    Failed(String),
}

/// The folder a session works in, and its git branch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Location {
    pub cwd: String,
    pub branch: String,
}

/// A message on its way to Mandor.
pub struct Sending {
    pub id: u64,
    pub kind: Kind,
    /// Mandor has it, so the conversation has it too when it is read again.
    arrived: bool,
}

#[derive(Default)]
pub struct Conversation {
    pub model: ChatModel,
    pub load: Load,
    /// Counts the reads, so an overtaken one is recognised.
    pub reads: u64,
    /// claude is running, so controls reach it.
    pub running: bool,
    /// Sent, but Mandor hasn't told of them yet.
    pub sending: Vec<Sending>,
    next_sending: u64,
    /// Those of the unsent messages that the user sends after all, by uuid.
    pub resending: HashSet<String>,
    pub at_bottom: bool,
    /// The row at the top of the view.
    pub first_row: usize,
    pub answer: Answer,
    /// Rows the user has folded or unfolded, against how they start out.
    toggled: HashSet<String>,
    /// The plan the user has put aside to see the conversation, by its request.
    plan_aside: Option<String>,
    /// Events that came while the conversation was being read.
    early: Vec<Value>,
    /// The list of unsent messages, if it changed meanwhile.
    early_unsent: Option<Value>,
    pub pictures: Pictures,
    /// The last entry looked through for pictures.
    looked_through: u64,
    /// Pictures asked for, so each is asked for once.
    pub wanted: HashSet<String>,
    /// Those that can't be had.
    pub missing: HashSet<String>,
    /// What is being done to its MCP servers.
    pub servers: Work,
}

/// Decoded pictures of a conversation, by name.
#[derive(Clone, Default)]
pub struct Pictures(Rc<RefCell<HashMap<String, Image>>>);

impl Pictures {
    pub fn get(&self, key: &str) -> Option<Image> {
        self.0.borrow().get(key).cloned()
    }
}

/// The path a picture's source in a reply stands for, if it is on the session's computer.
fn picture_path(source: &str) -> Option<String> {
    let path = source.strip_prefix("file://").unwrap_or(source);
    if !path.starts_with('/') || path.starts_with("//") {
        return None;
    }
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let [first, more @ ..] = rest {
        let code = (*first == b'%').then(|| path.get(path.len() - more.len()..)?.get(..2));
        match code.flatten().map(|c| u8::from_str_radix(c, 16)) {
            Some(Ok(byte)) => {
                bytes.push(byte);
                rest = &more[2..];
            }
            _ => {
                bytes.push(*first);
                rest = more;
            }
        }
    }
    Some(String::from_utf8(bytes).unwrap_or_else(|_| path.to_owned()))
}

/// Sources of the pictures `![...](/on/its/computer.png)` in a reply, as written.
pub fn local_pictures(text: &str) -> Vec<String> {
    let starts = text.match_indices("](").filter(|(at, _)| {
        let label = text[..*at].rfind('[');
        label.is_some_and(|l| text[..l].ends_with('!'))
    });
    let source = |(at, _): (usize, &str)| {
        let rest = &text[at + 2..];
        let end = rest.find([')', ' ', '\n']);
        end.map(|end| rest[..end].to_owned())
    };
    let here = |source: &String| picture_path(source).is_some();
    starts.filter_map(source).filter(here).collect()
}

/// Names a block of code as something that can be toggled.
pub fn unwrap_row(entry: u64, block: impl std::fmt::Display) -> String {
    format!("unwrap-{entry}-{block}")
}

/// How far back a message can be that was sent just before the conversation was read.
const LATE: usize = 20;

/// What was read of a session, off the window's thread.
pub struct Loaded {
    pub model: ChatModel,
    pub running: bool,
}

impl Conversation {
    pub fn ready(model: ChatModel) -> Self {
        let mut c = Self {
            model,
            load: Load::Ready,
            running: true,
            at_bottom: true,
            ..Self::default()
        };
        c.keep_answer();
        c
    }

    /// The user's own message before (`back`) or after the top of the view.
    pub fn own_message(&self, back: bool) -> Option<u64> {
        let own = |e: &&Entry| matches!(e.kind, Kind::User { .. });
        let entries = &self.model.entries;
        let top = self.first_row.min(entries.len());
        let found = match back {
            true => entries[..top].iter().rev().find(own),
            false => entries[top..].iter().skip(1).find(own),
        };
        found.map(|e| e.id)
    }

    pub fn is_empty(&self) -> bool {
        let m = &self.model;
        let waits = !(m.queued.is_empty() && m.unsent.is_empty() && self.sending.is_empty());
        m.entries.is_empty() && !waits && !m.busy
    }

    /// Shows a message from now on, although Mandor doesn't have it yet.
    pub fn show_sending(&mut self, text: String, images: Vec<Option<String>>) -> u64 {
        self.next_sending += 1;
        self.sending.push(Sending {
            id: self.next_sending,
            kind: Kind::User { text, images },
            arrived: false,
        });
        self.next_sending
    }

    /// Mandor has it. It stays until Mandor tells of it, which can take a moment longer.
    pub fn arrived(&mut self, id: u64) {
        for s in self.sending.iter_mut().filter(|s| s.id == id) {
            s.arrived = true;
        }
    }

    pub fn not_sent(&mut self, id: u64) {
        self.sending.retain(|s| s.id != id);
    }

    /// Mandor told of a message with these words, so that one shows for real.
    fn told(&mut self, words: &str) {
        let said = |s: &Sending| s.kind.said().unwrap_or_default() == words;
        if let Some(i) = self.sending.iter().position(said) {
            self.sending.remove(i);
        }
    }

    pub fn reload(&mut self) {
        self.load = Load::Asked;
        self.reads += 1;
        self.early.clear();
        self.early_unsent = None;
    }

    /// Mandor's list of what was never sent changed.
    pub fn take_unsent(&mut self, unsent: &Value) {
        if self.load == Load::Ready {
            self.model.set_unsent(unsent);
        } else {
            self.early_unsent = Some(unsent.clone());
        }
    }

    pub fn finish(&mut self, loaded: Loaded, now_ms: u64) {
        self.model = loaded.model;
        self.running = loaded.running;
        self.sending.retain(|s| !s.arrived);
        // The answer to one that did arrive can still be on its way, or lost.
        let last = self.model.entries.iter().rev().take(LATE);
        let last = last.map(|e| &e.kind);
        let last = last.chain(self.model.queued.iter().map(|q| &q.kind));
        let sent = last.filter(|k| matches!(k, Kind::User { .. }));
        let sent: Vec<_> = sent.filter_map(|k| k.said().map(str::to_owned)).collect();
        for words in sent {
            self.told(&words);
        }
        self.looked_through = 0;
        self.load = Load::Ready;
        if let Some(unsent) = self.early_unsent.take() {
            self.model.set_unsent(&unsent);
        }
        let early = std::mem::take(&mut self.early);
        // Pieces of a message that has since been read whole would show twice.
        let whole: Vec<_> = early.into_iter().filter(|e| !e["seq"].is_null()).collect();
        self.receive(&whole, now_ms);
        self.keep_answer();
    }

    pub fn receive(&mut self, events: &[Value], now_ms: u64) {
        if self.load == Load::Ready {
            self.model.now_ms = now_ms;
            self.model.apply_events(events);
            for ev in events {
                match ev["type"].as_str() {
                    Some("mandor_user") => self.told(ev["text"].as_str().unwrap_or_default()),
                    Some("mandor_bash") => {
                        self.told(&shell_words(ev["command"].as_str().unwrap_or_default()));
                    }
                    _ => {}
                }
            }
            self.keep_answer();
        } else {
            self.early.extend_from_slice(events);
        }
    }

    pub fn toggle(&mut self, row: &str) {
        if !self.toggled.remove(row) {
            self.toggled.insert(row.to_owned());
        }
    }

    pub fn is_open(&self, row: &str, at_first: bool) -> bool {
        self.toggled.contains(row) != at_first
    }

    /// The blocks of code in an entry whose long lines aren't wrapped.
    pub fn unwrapped(&self, entry: u64) -> Vec<usize> {
        let start = unwrap_row(entry, "");
        let blocks = self.toggled.iter().filter_map(|t| t.strip_prefix(&start));
        let mut blocks: Vec<usize> = blocks.filter_map(|n| n.parse().ok()).collect();
        blocks.sort_unstable();
        blocks
    }

    /// Small changes show as soon as their run of tools is unfolded.
    pub fn opens_small(lines: usize) -> bool {
        lines <= SMALL_DIFF
    }

    pub fn image(&self, cache: Option<&ImageCache>, key: &str, data: &str) -> Option<Image> {
        if let Some(image) = self.pictures.get(key) {
            return Some(image);
        }
        let image = decode(cache?, data)?;
        let mut all = self.pictures.0.borrow_mut();
        all.insert(key.to_owned(), image.clone());
        Some(image)
    }

    /// Paths of pictures in replies that weren't looked at before.
    /// Each as written, with the path it stands for.
    pub fn new_pictures(&mut self) -> Vec<(String, String)> {
        let mut found = Vec::new();
        for e in &self.model.entries {
            let Kind::Reply { text, streaming } = &e.kind else {
                continue;
            };
            if *streaming {
                break;
            }
            if e.id > self.looked_through {
                let sources = local_pictures(text).into_iter();
                found.extend(sources.filter_map(|s| Some((s.clone(), picture_path(&s)?))));
                self.looked_through = e.id;
            }
        }
        found
    }

    fn keep_answer(&mut self) {
        let ask = self.model.asks.first();
        let current = ask.map_or("", |a| a.id.as_str());
        if current != self.answer.ask {
            let questions = match ask.map(|a| &a.kind) {
                Some(AskKind::Questions(all)) => all.len(),
                _ => 0,
            };
            self.answer = Answer {
                ask: current.to_owned(),
                to: vec![Given::default(); questions],
            };
        }
    }

    /// What claude asks, if these are questions with answers to choose from.
    pub fn questions(&self) -> &[Question] {
        match self.model.asks.first().map(|a| &a.kind) {
            Some(AskKind::Questions(all)) => all,
            _ => &[],
        }
    }
}

/// The answers so far to the questions asked together. They can change until they are sent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    ask: String,
    to: Vec<Given>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Given {
    pub picked: BTreeSet<usize>,
    /// In the user's own words.
    pub own: Option<String>,
}

impl Conversation {
    /// The plan that waits for an answer, by its request, and whether it is what the pane shows.
    pub fn plan(&self) -> Option<(&str, &Arc<str>, bool)> {
        let ask = self.model.asks.first()?;
        let AskKind::Plan(plan) = &ask.kind else {
            return None;
        };
        Some((&ask.id, plan, self.plan_aside.as_ref() != Some(&ask.id)))
    }

    /// Changes between the plan and the conversation.
    pub fn flip_plan(&mut self) {
        let shown = self.plan().filter(|(.., shown)| *shown);
        self.plan_aside = shown.map(|(id, ..)| id.to_owned());
    }

    pub fn given(&self, question: usize) -> Option<&Given> {
        self.answer.to.get(question)
    }

    pub fn pick(&mut self, question: usize, option: usize) {
        let several = self.questions().get(question).is_some_and(|q| q.several);
        let Some(given) = self.answer.to.get_mut(question) else {
            return;
        };
        if !several {
            *given = Given {
                picked: [option].into(),
                own: None,
            };
        } else if !given.picked.remove(&option) {
            given.picked.insert(option);
        }
    }

    /// Takes an answer in the user's own words back.
    pub fn forget_own(&mut self, question: usize) {
        if let Some(given) = self.answer.to.get_mut(question) {
            given.own = None;
        }
    }

    /// The question that what is written answers: the first without an answer, or the last.
    pub fn written_to(&self) -> usize {
        let all = 0..self.answer.to.len();
        let open = all.clone().find(|i| self.answer_to(*i).is_none());
        open.or(all.last()).unwrap_or(0)
    }

    pub fn write_answer(&mut self, text: String) {
        let i = self.written_to();
        let several = self.questions().get(i).is_some_and(|q| q.several);
        if let Some(given) = self.answer.to.get_mut(i) {
            if !several {
                given.picked.clear();
            }
            given.own = Some(text);
        }
    }

    pub fn has_answer(&self, question: usize) -> bool {
        self.answer_to(question).is_some()
    }

    fn answer_to(&self, question: usize) -> Option<String> {
        let (q, given) = (self.questions().get(question)?, self.given(question)?);
        let label = |i: &usize| q.options.get(*i).map(|(label, _)| label.as_str());
        let picked = given.picked.iter().filter_map(label);
        let all: Vec<_> = picked.chain(given.own.as_deref()).collect();
        (!all.is_empty()).then(|| all.join(", "))
    }

    /// The permission response, once every question has an answer.
    pub fn answered(&self) -> Option<Value> {
        let questions = self.questions();
        let given = questions.iter().enumerate();
        let given = given.map(|(i, q)| Some((q.text.clone(), self.answer_to(i)?.into())));
        let given: Option<serde_json::Map<String, Value>> = given.collect();
        let mut input = self.model.asks.first()?.input.clone();
        input["answers"] = Value::Object(given.filter(|g| !g.is_empty())?);
        Some(json!({ "behavior": "allow", "updatedInput": input }))
    }

    /// An answer didn't arrive: ask again.
    pub fn retry(&mut self) {
        for ask in &mut self.model.asks {
            ask.answering = false;
        }
    }
}

/// Everything that can be answered to a request besides picking options.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Once,
    Always,
    No,
    /// What to do instead.
    Instead(String),
}

pub fn reply(ask: &Ask, reply: Reply) -> Value {
    let deny = |message: &str| json!({ "behavior": "deny", "message": message });
    match reply {
        Reply::Once => json!({ "behavior": "allow", "updatedInput": ask.input }),
        Reply::Always => json!({
            "behavior": "allow",
            "updatedInput": ask.input,
            "updatedPermissions": ask.rules,
        }),
        Reply::Instead(text) => deny(&text),
        Reply::No => deny(match ask.kind {
            AskKind::Questions(_) => "The user skipped the question.",
            AskKind::Plan(_) => "The user wants to keep planning.",
            AskKind::Tool(_) => "The user denied this.",
        }),
    }
}

/// A picture to send along with a message.
#[derive(Clone)]
pub struct Attachment {
    pub media_type: String,
    /// In base64.
    pub data: Arc<str>,
    /// A small one as a data URL, which the conversation keeps.
    pub thumb: Arc<str>,
    pub image: Option<Image>,
}

impl Attachment {
    pub fn new(media_type: &str, data: &str) -> Self {
        Self {
            media_type: media_type.into(),
            data: data.into(),
            thumb: format!("data:{media_type};base64,{data}").into(),
            image: None,
        }
    }
}

pub fn decode(cache: &ImageCache, data: &str) -> Option<Image> {
    let encoded = data.rsplit(',').next().unwrap_or(data);
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded);
    Some(cache.load(bytes.ok()?))
}

/// What the user is writing.
#[derive(Clone, Default)]
pub struct Draft {
    pub text: TextEdit,
    pub images: Vec<Attachment>,
    /// Paths on the session's computer, which go into the text.
    pub files: Vec<String>,
}

impl Draft {
    /// The command after a `!`, for the shell instead of claude.
    pub fn shell_command(&self) -> Option<String> {
        let text = typed(&self.text);
        let command = text.trim_start().strip_prefix('!')?;
        Some(command.trim().to_owned())
    }

    pub fn is_empty(&self) -> bool {
        typed(&self.text).trim().is_empty() && self.images.is_empty() && self.files.is_empty()
    }

    /// The text to send.
    pub fn message(&self) -> String {
        let text = typed(&self.text);
        let text = text.trim();
        let files = quote_paths(&self.files);
        let both = [text, &files].into_iter().filter(|t| !t.is_empty());
        both.collect::<Vec<_>>().join("\n")
    }

    /// Puts what was written `earlier` before this.
    pub fn put_before(&mut self, earlier: Self) {
        let text = &earlier.text.text;
        if self.text.text.trim().is_empty() {
            self.text.set_selection(0, self.text.text.len());
            self.text.insert(text);
        } else if !text.trim().is_empty() {
            let (anchor, focus) = (self.text.anchor, self.text.focus);
            let before = format!("{text}\n\n");
            self.text.insert_text_at(0, &before);
            self.text
                .set_selection(anchor + before.len(), focus + before.len());
        }
        self.images.splice(0..0, earlier.images);
        self.files.splice(0..0, earlier.files);
    }

    /// Makes the pictures ready to show.
    pub fn decode(&mut self, cache: Option<&ImageCache>) {
        for i in &mut self.images {
            if i.image.is_none() {
                i.image = cache.and_then(|cache| decode(cache, &i.thumb));
            }
        }
    }
}

/// The messages the user sent, the newest first, for going back to them.
pub fn sent(model: &ChatModel) -> impl Iterator<Item = &str> {
    model.entries.iter().rev().filter_map(|e| match &e.kind {
        Kind::User { text, .. } if !text.is_empty() => Some(text.as_str()),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asking(tool: &str, input: Value) -> Conversation {
        let mut c = Conversation::ready(ChatModel::new("", 0));
        let ask = json!({"seq": 1, "type": "control_request", "request_id": "r", "request": {
            "subtype": "can_use_tool", "tool_name": tool, "input": input,
            "permission_suggestions": [{"type": "addRules"}]}});
        c.receive(&[ask], 0);
        c
    }

    #[test]
    fn what_was_not_sent_goes_before_what_was_written_since() {
        let draft = |text: &str, file: &str| Draft {
            text: TextEdit::new(text),
            files: vec![file.into()],
            ..Draft::default()
        };
        let mut d = draft("later", "b");
        d.text.set_caret(2);
        d.put_before(draft("first", "a"));
        assert_eq!(d.text.text, "first\n\nlater");
        assert_eq!(d.text.range(), (9, 9));
        assert_eq!(d.files, ["a", "b"]);
        let mut empty = Draft::default();
        empty.put_before(draft("first", "a"));
        assert_eq!(empty.text.text, "first");
        assert_eq!(empty.text.range(), (5, 5));
        empty.put_before(Draft::default());
        assert_eq!(empty.text.text, "first");
    }

    #[test]
    fn a_sent_message_shows_until_mandor_tells_of_it() {
        let read = |events: &[Value]| {
            let mut model = ChatModel::default();
            model.apply_events(events);
            let running = true;
            Loaded { model, running }
        };
        let user = |text: &str| json!({"type": "mandor_user", "text": text, "seq": 1});
        let left = |c: &Conversation| c.sending.iter().map(|s| s.id).collect::<Vec<_>>();

        let mut c = Conversation::ready(ChatModel::default());
        let first = c.show_sending("same".into(), Vec::new());
        let second = c.show_sending("same".into(), Vec::new());
        let shell = c.show_sending(shell_words("ls"), Vec::new());
        assert!(!c.is_empty());
        c.arrived(first);
        assert_eq!(left(&c), [first, second, shell], "not told of yet");
        c.receive(&[user("same")], 0);
        assert_eq!(left(&c), [second, shell]);
        c.receive(
            &[json!({"type": "mandor_bash", "command": "ls", "seq": 2})],
            0,
        );
        assert_eq!(left(&c), [second]);
        c.not_sent(second);
        assert!(left(&c).is_empty());

        // The connection broke before Mandor told of them.
        let known = c.show_sending("known".into(), Vec::new());
        let arrived = c.show_sending("arrived".into(), Vec::new());
        let slow = c.show_sending("slow".into(), Vec::new());
        c.arrived(arrived);
        c.finish(read(&[user("known")]), 0);
        assert_eq!(left(&c), [slow], "{known} was read");
    }

    #[test]
    fn pictures_in_replies_are_found_once() {
        let text = "See ![a](/tmp/a.png) and ![b](/tmp/b.png \"B\"), not [c](/tmp/c.png) or ![d](https://x/d.png)";
        assert_eq!(local_pictures(text), ["/tmp/a.png", "/tmp/b.png"]);
        let path = |source| picture_path(source).unwrap_or_default();
        assert_eq!(path("file:///tmp/my%20plot.png"), "/tmp/my plot.png");
        assert_eq!(path("/tmp/caf%C3%A9-100%.png"), "/tmp/caf\u{e9}-100%.png");
        assert_eq!(path("//example.com/a.png"), "");
        let mut model = ChatModel::new("/tmp", 0);
        let said =
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}});
        model.apply_events(&[said]);
        let mut c = Conversation::ready(model);
        assert_eq!(c.new_pictures().len(), 2);
        assert!(c.new_pictures().is_empty());
    }

    #[test]
    fn events_during_a_read_are_kept_and_not_repeated() {
        let mut c = Conversation::default();
        let sent = |seq: u64, text: &str| json!({"seq": seq, "type": "mandor_user", "text": text});
        c.receive(&[sent(1, "a"), sent(2, "b")], 0);
        c.receive(&[json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": "m"}}})], 0);
        assert!(c.model.entries.is_empty());
        let mut model = ChatModel::new("", 0);
        model.load_snapshot(&json!({"init": null, "busy": true, "events": [sent(1, "a")]}));
        c.finish(
            Loaded {
                model,
                running: true,
            },
            0,
        );
        assert_eq!(sent_texts(&c), ["b", "a"]);
    }

    #[test]
    fn unsent_messages_that_change_during_a_read_are_the_newer_ones() {
        let unsent = |uuid: &str| json!([{"uuid": uuid, "text": uuid, "images": [], "at": 1}]);
        let mut c = Conversation::default();
        c.take_unsent(&unsent("removed"));
        c.take_unsent(&unsent("left"));
        let mut model = ChatModel::new("", 0);
        model.set_unsent(&unsent("read"));
        let running = false;
        c.finish(Loaded { model, running }, 0);
        assert_eq!(c.model.unsent_text("left"), Some("left"));
        assert_eq!(c.model.unsent.len(), 1);
        assert!(!c.is_empty());
        // Sent while it was read: its event comes later than the list.
        c.reload();
        c.take_unsent(&unsent("sent"));
        c.receive(
            &[json!({"seq": 1, "type": "mandor_user", "text": "sent", "uuid": "sent"})],
            0,
        );
        c.finish(
            Loaded {
                model: ChatModel::new("", 0),
                running,
            },
            0,
        );
        assert!(c.model.unsent.is_empty());
        assert_eq!(sent_texts(&c), ["sent"]);
    }

    fn sent_texts(c: &Conversation) -> Vec<&str> {
        sent(&c.model).collect()
    }

    #[test]
    fn answers_can_change_until_all_are_given() {
        let option = |l: &str| json!({"label": l, "description": ""});
        let mut c = asking(
            "AskUserQuestion",
            json!({"questions": [
                {"question": "Which?", "multiSelect": true, "options": [option("A"), option("B"), option("C")]},
                {"question": "Why?", "options": [option("X"), option("Y")]},
            ]}),
        );
        assert_eq!((c.questions().len(), c.written_to()), (2, 0));
        for option in [2, 0, 1, 1] {
            c.pick(0, option);
        }
        assert_eq!((c.answered(), c.written_to()), (None, 1));
        c.pick(1, 0);
        c.pick(1, 1);
        let answers = |c: &Conversation| c.answered().unwrap()["updatedInput"]["answers"].clone();
        assert_eq!(answers(&c), json!({"Which?": "A, C", "Why?": "Y"}));
        c.write_answer("because".into());
        assert_eq!(answers(&c)["Why?"], "because");
        c.forget_own(1);
        assert_eq!(c.answered(), None);
        c.pick(1, 0);
        assert_eq!(answers(&c)["Why?"], "X");
        assert_eq!(c.answered().unwrap()["behavior"], "allow");
    }

    #[test]
    fn replies_to_a_request() {
        let c = asking("Bash", json!({"command": "ls"}));
        let ask = &c.model.asks[0];
        assert_eq!(
            reply(ask, Reply::Once)["updatedInput"],
            json!({"command": "ls"})
        );
        assert_eq!(
            reply(ask, Reply::Always)["updatedPermissions"],
            json!([{"type": "addRules"}])
        );
        assert_eq!(reply(ask, Reply::No)["message"], "The user denied this.");
        assert_eq!(
            reply(ask, Reply::Instead("use rg".into()))["message"],
            "use rg"
        );
    }

    #[test]
    fn rows_remember_being_toggled_from_either_start() {
        let mut c = Conversation::default();
        assert!(!c.is_open("a", false) && c.is_open("b", true));
        c.toggle("a");
        c.toggle("b");
        assert!(c.is_open("a", false) && !c.is_open("b", true));
        c.toggle("a");
        assert!(!c.is_open("a", false));
    }
}
