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
use crate::chat::{Ask, AskKind, ChatModel, Kind, Question};
use crate::pictures::quote_paths;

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

#[derive(Default)]
pub struct Conversation {
    pub model: ChatModel,
    pub load: Load,
    /// Counts the reads, so an overtaken one is recognised.
    pub reads: u64,
    /// claude is running, so controls reach it.
    pub running: bool,
    pub location: Location,
    pub at_bottom: bool,
    /// The row at the top of the view.
    pub first_row: usize,
    pub answer: Answer,
    /// Rows the user has folded or unfolded, against how they start out.
    toggled: HashSet<String>,
    /// Events that came while the conversation was being read.
    early: Vec<Value>,
    pub pictures: Pictures,
    /// The last entry looked through for pictures.
    looked_through: u64,
    /// Pictures asked for, so each is asked for once.
    pub wanted: HashSet<String>,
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

/// Sources of the pictures `![...](/on/this/computer.png)` in a reply, as written.
fn local_pictures(text: &str) -> Vec<String> {
    let starts = text.match_indices("](/").filter(|(at, _)| {
        let label = text[..*at].rfind('[');
        label.is_some_and(|l| text[..l].ends_with('!'))
    });
    let source = |(at, _): (usize, &str)| {
        let rest = &text[at + 2..];
        let end = rest.find([')', ' ', '\n']);
        end.map(|end| rest[..end].to_owned())
    };
    starts.filter_map(source).collect()
}

/// What was read of a session, off the window's thread.
pub struct Loaded {
    pub model: ChatModel,
    pub running: bool,
}

impl Conversation {
    pub fn ready(model: ChatModel) -> Self {
        Self {
            model,
            load: Load::Ready,
            running: true,
            at_bottom: true,
            ..Self::default()
        }
    }

    pub fn reload(&mut self) {
        self.load = Load::Asked;
        self.reads += 1;
        self.early.clear();
    }

    pub fn finish(&mut self, loaded: Loaded, now_ms: u64) {
        self.model = loaded.model;
        self.running = loaded.running;
        self.looked_through = 0;
        self.load = Load::Ready;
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
    pub fn new_pictures(&mut self) -> Vec<String> {
        let mut found = Vec::new();
        for e in &self.model.entries {
            let Kind::Reply { text, streaming } = &e.kind else {
                continue;
            };
            if *streaming {
                break;
            }
            if e.id > self.looked_through {
                found.extend(local_pictures(text));
                self.looked_through = e.id;
            }
        }
        found
    }

    fn keep_answer(&mut self) {
        let current = self.model.asks.first().map(|a| a.id.as_str());
        if current != Some(&self.answer.ask) {
            self.answer = Answer {
                ask: current.unwrap_or_default().to_owned(),
                ..Answer::default()
            };
        }
    }

    /// The question on screen of the ones asked together, with its place among them.
    pub fn question(&self) -> Option<(&Question, usize, usize)> {
        let AskKind::Questions(all) = &self.model.asks.first()?.kind else {
            return None;
        };
        let i = self.answer.given.len();
        Some((all.get(i)?, i, all.len()))
    }
}

/// The answers given so far to a set of questions, one question at a time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    ask: String,
    given: Vec<String>,
    pub picked: BTreeSet<usize>,
}

impl Conversation {
    pub fn pick(&mut self, option: usize) {
        if !self.answer.picked.remove(&option) {
            self.answer.picked.insert(option);
        }
    }

    /// Answers the question on screen, and returns the permission response once it was the
    /// last one.
    pub fn answer(&mut self, text: String) -> Option<Value> {
        let (_, i, n) = self.question()?;
        self.answer.given.push(text);
        self.answer.picked.clear();
        if i + 1 < n {
            return None;
        }
        let ask = self.model.asks.first()?;
        let AskKind::Questions(all) = &ask.kind else {
            return None;
        };
        let questions = all.iter().map(|q| q.text.clone());
        let given = questions.zip(self.answer.given.iter().cloned().map(Value::from));
        let mut input = ask.input.clone();
        input["answers"] = Value::Object(given.collect());
        Some(json!({ "behavior": "allow", "updatedInput": input }))
    }

    /// An answer didn't arrive: ask again.
    pub fn retry(&mut self) {
        self.answer.given.clear();
        for ask in &mut self.model.asks {
            ask.answering = false;
        }
    }

    /// The picked options as one answer.
    pub fn picked(&self) -> Option<String> {
        let (question, ..) = self.question()?;
        let label = |i: &usize| question.options.get(*i).map(|(label, _)| label.as_str());
        let labels: Vec<_> = self.answer.picked.iter().filter_map(label).collect();
        (!labels.is_empty()).then(|| labels.join(", "))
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

fn decode(cache: &ImageCache, data: &str) -> Option<Image> {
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
    pub fn shell_command(&self) -> Option<&str> {
        let text = self.text.text.trim_start();
        text.strip_prefix('!').map(str::trim)
    }

    pub fn is_empty(&self) -> bool {
        self.text.text.trim().is_empty() && self.images.is_empty() && self.files.is_empty()
    }

    /// The text to send.
    pub fn message(&self) -> String {
        let text = self.text.text.trim();
        let files = quote_paths(&self.files);
        let both = [text, &files].into_iter().filter(|t| !t.is_empty());
        both.collect::<Vec<_>>().join("\n")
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
    fn pictures_in_replies_are_found_once() {
        let text = "See ![a](/tmp/a.png) and ![b](/tmp/b.png \"B\"), not [c](/tmp/c.png) or ![d](https://x/d.png)";
        assert_eq!(local_pictures(text), ["/tmp/a.png", "/tmp/b.png"]);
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

    fn sent_texts(c: &Conversation) -> Vec<&str> {
        sent(&c.model).collect()
    }

    #[test]
    fn questions_are_answered_one_at_a_time() {
        let option = |l: &str| json!({"label": l, "description": ""});
        let mut c = asking(
            "AskUserQuestion",
            json!({"questions": [
                {"question": "Which?", "multiSelect": true, "options": [option("A"), option("B"), option("C")]},
                {"question": "Why?", "options": [option("X")]},
            ]}),
        );
        assert_eq!(c.question().unwrap().1, 0);
        assert_eq!(c.picked(), None);
        c.pick(2);
        c.pick(0);
        c.pick(1);
        c.pick(1);
        let picked = c.picked().unwrap();
        assert_eq!(c.answer(picked), None);
        assert_eq!((c.question().unwrap().1, c.picked()), (1, None));
        let response = c.answer("because".into()).unwrap();
        assert_eq!(
            response["updatedInput"]["answers"],
            json!({"Which?": "A, C", "Why?": "because"})
        );
        assert_eq!(response["behavior"], "allow");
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
