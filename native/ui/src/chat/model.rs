//! The conversation: transcript history first, then the snapshot and live `chat-event`s,
//! told apart by `seq`.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

use super::info::Info;
use super::text::{UserText, classify, first_line, printed, shell_words};
use super::tools::{Call, CallState, Detail, Verdict, arg, detail, tool_label};

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Stays the same for as long as the entry is there, and rises down the conversation.
    pub id: u64,
    /// When it was sent, in ms since 1970, if known.
    pub at: Option<u64>,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    User {
        text: String,
        /// A small picture per image, as a data URL, where there is one.
        images: Vec<Option<String>>,
    },
    Peer {
        from: String,
        body: String,
    },
    Reply {
        text: Arc<str>,
        streaming: bool,
    },
    Thought(Thought),
    /// Tool calls one after the other, with the thinking between them.
    Work(Vec<Step>),
    Output(String),
    /// Questions claude asked, each with what was answered.
    Answers(Vec<(String, String)>),
    Note {
        text: String,
        error: bool,
    },
}

impl Kind {
    /// The words of a message, as they were written.
    pub fn said(&self) -> Option<&str> {
        let words: &str = match self {
            Self::User { text, .. } => text,
            Self::Peer { body, .. } => body,
            Self::Reply { text, .. } => text,
            _ => "",
        };
        (!words.is_empty()).then_some(words)
    }
}

/// A message claude hasn't taken in yet. With a `uuid` it can be withdrawn or sent now.
#[derive(Clone, Debug, PartialEq)]
pub struct Queued {
    pub id: u64,
    pub uuid: Option<String>,
    at: Option<u64>,
    /// What it becomes in the conversation once claude has it.
    pub kind: Kind,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Thought {
    pub text: String,
    pub secs: Option<u64>,
    pub live: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Thought(Thought),
    Call(Call),
}

/// Something only the user can answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub id: String,
    pub title: String,
    pub about: String,
    pub kind: AskKind,
    pub input: Value,
    /// Rules that would stop this question from coming back.
    pub rules: Option<Value>,
    /// The tool call it is about.
    call: String,
    pub answering: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AskKind {
    /// What the tool would do, in full.
    Tool(Detail),
    Plan(Arc<str>),
    Questions(Vec<Question>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Question {
    pub text: String,
    pub several: bool,
    /// Each choice, and what it means.
    pub options: Vec<(String, String)>,
}

/// Where a streamed block is drawn: an entry, and the step in it.
#[derive(Clone, Copy, Debug)]
struct Place {
    entry: u64,
    step: Option<usize>,
}

#[derive(Default)]
struct Stream {
    message: String,
    blocks: Vec<Block>,
}

struct Block {
    index: u64,
    text: bool,
    place: Place,
    started: u64,
    /// The finished block has replaced it.
    taken: bool,
}

/// Something claude reported that the app has to act on.
#[derive(Clone, Debug, PartialEq)]
pub enum Signal {
    TurnEnded,
    /// claude is ready, or told that it works in another folder than before.
    Moved,
    /// The queued message was withdrawn, or was already on its way.
    Withdrawn {
        uuid: String,
        text: Option<String>,
    },
    /// An answer to one of the client's own requests.
    Answer {
        request: String,
        response: Value,
    },
}

#[derive(Default)]
pub struct ChatModel {
    pub entries: Vec<Entry>,
    pub queued: Vec<Queued>,
    /// What waited when claude ended, so it was never sent. Those can wait for weeks.
    pub unsent: Vec<Queued>,
    /// An older Mandor doesn't keep those, so they are only here.
    pub unsent_here: bool,
    pub asks: Vec<Ask>,
    pub info: Info,
    pub busy: bool,
    /// When the turn that goes on began.
    since: Option<u64>,
    /// "Compacting" and the like, over what the last tool call says.
    pub doing: Option<String>,
    /// What claude expects to be asked next.
    pub suggestion: String,
    pub signals: Vec<Signal>,
    /// The clock, for how long thinking took.
    pub now_ms: u64,
    pub cwd: String,
    last_seq: u64,
    next_id: u64,
    calls: HashMap<String, Place>,
    asked: Vec<String>,
    stream: Option<Stream>,
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            let part = |p: &Value| match s(&p["type"]) {
                "image" => None,
                "text" => Some(s(&p["text"]).to_owned()),
                other => Some(format!("[{other}]")),
            };
            parts.iter().filter_map(part).collect::<Vec<_>>().join("\n")
        }
        Value::Null => String::new(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

fn typed(text: String) -> Kind {
    let images = Vec::new();
    Kind::User { text, images }
}

/// A message as Mandor tells of it, by the user or from another session.
fn message(m: &Value) -> Kind {
    let images = m["images"].as_array().into_iter().flatten();
    let images: Vec<_> = images.map(|i| i.as_str().map(str::to_owned)).collect();
    match classify(s(&m["text"])) {
        UserText::Peer(from, body) if images.is_empty() => Kind::Peer { from, body },
        _ => Kind::User {
            text: s(&m["text"]).to_owned(),
            images,
        },
    }
}

fn is_image(part: &Value) -> bool {
    part["type"] == "image"
}

/// Days since 1970 of a civil date (Howard Hinnant's `days_from_civil`).
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// A transcript's `2026-12-23T14:45:00.123Z` in ms since 1970.
fn timestamp(t: &str) -> Option<u64> {
    let n = |r: std::ops::Range<usize>| t.get(r)?.parse::<i64>().ok();
    let day = days(n(0..4)?, n(5..7)?, n(8..10)?);
    let secs = day * 86_400 + n(11..13)? * 3_600 + n(14..16)? * 60 + n(17..19)?;
    u64::try_from(secs * 1000).ok()
}

impl ChatModel {
    pub fn new(cwd: &str, now_ms: u64) -> Self {
        Self {
            cwd: cwd.into(),
            now_ms,
            ..Self::default()
        }
    }

    /// Transcript entries from `chat_history`: no `seq`, in order.
    pub fn load_history(&mut self, entries: &[Value]) {
        for ev in entries {
            self.apply(ev, true);
        }
        self.finish_calls();
        self.busy = false;
    }

    pub fn load_snapshot(&mut self, snap: &Value) {
        self.info.init(&snap["init"]);
        self.apply_events(snap["events"].as_array().map_or(&[], Vec::as_slice));
        self.busy = snap["busy"] == true;
        let asked = self.entries.iter().rev().find_map(|e| match e.kind {
            Kind::User { .. } | Kind::Peer { .. } => e.at,
            _ => None,
        });
        self.since = asked.filter(|_| self.busy);
        self.keep_time();
        // Whatever these asked for happened before.
        self.signals.clear();
    }

    /// The snapshot's or a `chat-event`'s events, without the ones already applied.
    /// `stream_event`s have no `seq` and always apply.
    pub fn apply_events(&mut self, events: &[Value]) {
        for ev in events {
            if let Some(seq) = ev["seq"].as_u64() {
                if seq <= self.last_seq {
                    continue;
                }
                self.last_seq = seq;
            }
            self.apply(ev, false);
        }
        self.keep_time();
    }

    fn keep_time(&mut self) {
        if !self.busy {
            self.since = None;
        } else if self.since.is_none() {
            self.since = Some(self.now_ms);
        }
    }

    /// How long the turn has taken, in seconds.
    pub fn busy_secs(&self, now_ms: u64) -> Option<u64> {
        Some(now_ms.saturating_sub(self.since?) / 1000)
    }

    fn push(&mut self, ev: &Value, kind: Kind) -> u64 {
        self.next_id += 1;
        let at = ev["at"].as_u64();
        self.entries.push(Entry {
            id: self.next_id,
            at: at.or_else(|| timestamp(s(&ev["timestamp"]))),
            kind,
        });
        self.next_id
    }

    fn index(&self, id: u64) -> Option<usize> {
        self.entries.binary_search_by_key(&id, |e| e.id).ok()
    }

    fn kind(&mut self, id: u64) -> Option<&mut Kind> {
        let i = self.index(id)?;
        Some(&mut self.entries[i].kind)
    }

    fn note(&mut self, ev: &Value, text: &str, error: bool) {
        let note = Kind::Note {
            text: text.into(),
            error,
        };
        if self.entries.last().map(|e| &e.kind) != Some(&note) {
            self.push(ev, note);
        }
    }

    /// A note of the app's own, such as a call that failed.
    pub fn say(&mut self, text: &str, error: bool) {
        let now = json!({ "at": self.now_ms });
        self.note(&now, text, error);
    }

    /// Mandor's list of what was never sent, instead of the one so far.
    pub fn set_unsent(&mut self, unsent: &Value) {
        let one = |m: &Value| {
            Some(Queued {
                id: m["at"].as_u64()?,
                uuid: Some(m["uuid"].as_str()?.to_owned()),
                at: m["at"].as_u64(),
                kind: message(m),
            })
        };
        let all = unsent.as_array().into_iter().flatten();
        self.unsent = all.filter_map(one).collect();
        self.unsent_here = false;
    }

    /// Something sent to claude: in the conversation at once, or waiting for the turn to end.
    fn add_sent(&mut self, ev: &Value, kind: Kind) {
        if let Some(uuid) = ev["uuid"].as_str() {
            self.unsent.retain(|q| q.uuid.as_deref() != Some(uuid));
        }
        match ev["queued"].as_u64() {
            Some(id) => self.queued.push(Queued {
                id,
                uuid: ev["uuid"].as_str().map(str::to_owned),
                at: ev["at"].as_u64(),
                kind,
            }),
            None => drop(self.push(ev, kind)),
        }
    }

    /// claude took these in: they are part of the conversation now.
    fn deliver(&mut self, taken: impl Fn(&Queued) -> bool) {
        let (now, later) = std::mem::take(&mut self.queued)
            .into_iter()
            .partition(taken);
        self.queued = later;
        for q in now as Vec<Queued> {
            self.push(&json!({ "at": q.at }), q.kind);
        }
    }

    fn user_text(&mut self, ev: &Value, text: &str) {
        match classify(text) {
            UserText::Typed(text) => drop(self.push(ev, typed(text))),
            UserText::Peer(from, body) => drop(self.push(ev, Kind::Peer { from, body })),
            UserText::Output(text) => drop(self.push(ev, Kind::Output(text))),
            UserText::Note(text) => self.note(ev, &text, false),
            UserText::Hidden => {}
        }
    }

    fn apply(&mut self, ev: &Value, history: bool) {
        match s(&ev["type"]) {
            "mandor_user" => {
                self.busy = true;
                self.suggestion.clear();
                self.add_sent(ev, message(ev));
            }
            "mandor_peer" => {
                let (from, body) = (s(&ev["from"]).to_owned(), s(&ev["text"]).to_owned());
                self.push(ev, Kind::Peer { from, body });
            }
            "mandor_delivered" => {
                let ids: Vec<u64> = ev["ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_u64)
                    .collect();
                self.deliver(|q| ids.contains(&q.id));
            }
            "mandor_bash" => {
                self.suggestion.clear();
                self.push(ev, typed(shell_words(s(&ev["command"]))));
            }
            "mandor_bash_output" => {
                match printed(s(&ev["stdout"]), s(&ev["stderr"])) {
                    out if out.is_empty() => self.note(ev, "No output", false),
                    out => drop(self.push(ev, Kind::Output(out))),
                }
                if let Some(code) = ev["code"].as_i64().filter(|c| *c != 0)
                    && ev["timed_out"] != true
                {
                    self.note(ev, &format!("Exit code {code}"), false);
                }
            }
            "user" => self.apply_user(ev),
            "assistant" => self.apply_assistant(ev, history),
            "stream_event" => self.apply_partial(ev),
            "result" => self.apply_result(ev),
            "rate_limit_event" => {
                self.info
                    .set_limits(&ev["rate_limit_info"]["unifiedWindows"]);
            }
            "system" => self.apply_system(ev, history),
            "control_request" if ev["request"]["subtype"] == "can_use_tool" => self.ask(ev),
            "control_cancel_request" => self.resolve(ev, Verdict::Cancelled),
            "mandor_resolved" => {
                let allowed = ev["behavior"] == "allow";
                let verdict = if allowed {
                    Verdict::Allowed
                } else {
                    Verdict::Denied
                };
                self.resolve(ev, verdict);
            }
            "control_response" => self.apply_response(ev),
            "prompt_suggestion" => s(&ev["suggestion"]).trim().clone_into(&mut self.suggestion),
            "conversation_reset" => self.note(ev, "Conversation cleared", false),
            "mandor_stderr" => self.note(ev, s(&ev["text"]), false),
            _ => {}
        }
    }

    fn apply_user(&mut self, ev: &Value) {
        if ev["isMeta"] == true {
            return;
        }
        if ev["isCompactSummary"] == true {
            return self.note(ev, "Conversation compacted", false);
        }
        let content = &ev["message"]["content"];
        // claude injects text of its own as synthetic messages; of those, only the output of
        // a replayed command is shown.
        if ev["isSynthetic"] == true && (ev["isReplay"] != true || content.is_string()) {
            return;
        }
        let parent = !ev["parent_tool_use_id"].is_null();
        if let Some(text) = content.as_str() {
            if !parent {
                self.user_text(ev, text);
            }
            return;
        }
        let blocks = content.as_array().map_or(&[][..], Vec::as_slice);
        let images = if parent {
            0
        } else {
            blocks.iter().filter(|b| is_image(b)).count()
        };
        let mut typed = Vec::new();
        for b in blocks {
            match s(&b["type"]) {
                "tool_result" => {
                    self.call_result(b);
                    self.answers(ev);
                }
                "text" if !parent => match classify(s(&b["text"])) {
                    UserText::Typed(t) if images > 0 => typed.push(t),
                    _ => self.user_text(ev, s(&b["text"])),
                },
                _ => {}
            }
        }
        if images > 0 {
            let text = typed.join("\n");
            let images = vec![None; images];
            self.push(ev, Kind::User { text, images });
        }
    }

    fn apply_assistant(&mut self, ev: &Value, history: bool) {
        let msg = &ev["message"];
        let whole;
        let blocks = match &msg["content"] {
            Value::Array(blocks) => blocks,
            text => {
                whole = vec![json!({ "type": "text", "text": s(text) })];
                &whole
            }
        };
        if let Some(parent) = ev["parent_tool_use_id"].as_str() {
            return self.sub_agent(parent, blocks);
        }
        if !history {
            self.busy = true;
        }
        let id = s(&msg["id"]);
        for b in blocks {
            match s(&b["type"]) {
                "text" => {
                    let text = s(&b["text"]);
                    let drawn = self.take_streamed(id, true);
                    if text.trim().is_empty() {
                        continue;
                    }
                    let reply = Kind::Reply {
                        text: text.into(),
                        streaming: false,
                    };
                    match drawn.and_then(|(place, _)| self.kind(place.entry)) {
                        Some(kind) => *kind = reply,
                        None => drop(self.push(ev, reply)),
                    }
                }
                "thinking" => {
                    let text = s(&b["thinking"]).trim().to_owned();
                    let drawn = self.take_streamed(id, false);
                    let secs = drawn.map(|(_, started)| {
                        (self.now_ms.saturating_sub(started) as f64 / 1000.0).round() as u64
                    });
                    let thought = Thought {
                        secs: secs.filter(|n| *n > 0),
                        live: false,
                        text,
                    };
                    match drawn {
                        Some((place, _)) => self.set_thought(place, thought),
                        None if thought.text.is_empty() => {}
                        None => drop(self.add_thought(ev, thought)),
                    }
                }
                "tool_use" => {
                    let id = s(&b["id"]);
                    if !self.calls.contains_key(id) {
                        let call = Call::new(id, s(&b["name"]), &b["input"], &self.cwd);
                        let place = self.add_step(ev, Step::Call(call));
                        self.calls.insert(id.to_owned(), place);
                    }
                }
                _ => {}
            }
        }
    }

    fn sub_agent(&mut self, parent: &str, blocks: &[Value]) {
        let cwd = self.cwd.clone();
        let Some(call) = self.call(parent) else {
            return;
        };
        for b in blocks {
            match s(&b["type"]) {
                "tool_use" => {
                    let line = format!("{} {}", tool_label(s(&b["name"])), arg(&b["input"], &cwd));
                    call.sub.push(line);
                }
                "text" if !s(&b["text"]).trim().is_empty() => {
                    call.sub.push(first_line(s(&b["text"])).to_owned());
                }
                _ => {}
            }
        }
    }

    /// Joins the tool calls just above, or starts a new run of them.
    fn add_step(&mut self, ev: &Value, step: Step) -> Place {
        if let Some(Entry {
            id,
            kind: Kind::Work(steps),
            ..
        }) = self.entries.last_mut()
        {
            steps.push(step);
            return Place {
                entry: *id,
                step: Some(steps.len() - 1),
            };
        }
        Place {
            entry: self.push(ev, Kind::Work(vec![step])),
            step: Some(0),
        }
    }

    /// On its own line, unless it came between tool calls.
    fn add_thought(&mut self, ev: &Value, thought: Thought) -> Place {
        if matches!(self.entries.last().map(|e| &e.kind), Some(Kind::Work(_))) {
            return self.add_step(ev, Step::Thought(thought));
        }
        Place {
            entry: self.push(ev, Kind::Thought(thought)),
            step: None,
        }
    }

    fn thought(&mut self, place: Place) -> Option<&mut Thought> {
        match (self.kind(place.entry)?, place.step) {
            (Kind::Thought(t), None) => Some(t),
            (Kind::Work(steps), Some(i)) => match steps.get_mut(i)? {
                Step::Thought(t) => Some(t),
                Step::Call(_) => None,
            },
            _ => None,
        }
    }

    /// claude often thinks without saying what; an empty thought isn't shown.
    fn set_thought(&mut self, place: Place, thought: Thought) {
        if thought.text.is_empty()
            && place.step.is_none()
            && let Some(i) = self.index(place.entry)
        {
            self.entries.remove(i);
        } else if let Some(t) = self.thought(place) {
            *t = thought;
        }
    }

    /// Where a finished block was streamed to, and since when, if it was.
    fn take_streamed(&mut self, message: &str, text: bool) -> Option<(Place, u64)> {
        let stream = self.stream.as_mut().filter(|s| s.message == message)?;
        let open = |b: &&mut Block| b.text == text && !b.taken;
        let block = stream.blocks.iter_mut().find(open)?;
        block.taken = true;
        Some((block.place, block.started))
    }

    fn apply_partial(&mut self, ev: &Value) {
        if !ev["parent_tool_use_id"].is_null() {
            return;
        }
        let e = &ev["event"];
        match s(&e["type"]) {
            "message_start" => {
                self.stream = Some(Stream {
                    message: s(&e["message"]["id"]).to_owned(),
                    blocks: Vec::new(),
                });
                self.busy = true;
                self.doing = None;
            }
            "content_block_start" if self.stream.is_some() => {
                let now = json!({ "at": self.now_ms });
                let text = match s(&e["content_block"]["type"]) {
                    "text" => true,
                    "thinking" => false,
                    _ => return,
                };
                let place = if text {
                    let reply = Kind::Reply {
                        text: "".into(),
                        streaming: true,
                    };
                    Place {
                        entry: self.push(&now, reply),
                        step: None,
                    }
                } else {
                    let live = Thought {
                        live: true,
                        ..Thought::default()
                    };
                    self.add_thought(&now, live)
                };
                let block = Block {
                    index: e["index"].as_u64().unwrap_or(0),
                    text,
                    place,
                    started: self.now_ms,
                    taken: false,
                };
                self.stream.as_mut().unwrap().blocks.push(block);
            }
            "content_block_delta" => {
                let index = e["index"].as_u64().unwrap_or(0);
                let blocks = self.stream.iter().flat_map(|s| &s.blocks);
                let Some(block) = blocks.rev().find(|b| b.index == index && !b.taken) else {
                    return;
                };
                let place = block.place;
                match s(&e["delta"]["type"]) {
                    "text_delta" => {
                        if let Some(Kind::Reply { text, .. }) = self.kind(place.entry) {
                            *text = format!("{text}{}", s(&e["delta"]["text"])).into();
                        }
                    }
                    "thinking_delta" => {
                        if let Some(t) = self.thought(place) {
                            t.text.push_str(s(&e["delta"]["thinking"]));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn apply_result(&mut self, ev: &Value) {
        self.busy = false;
        self.doing = None;
        self.finish_stream();
        self.finish_calls();
        if ev["subtype"] == "error_during_execution" {
            self.note(ev, "Interrupted", false);
        } else if ev["is_error"] == true {
            let why = ev["result"].as_str().unwrap_or(s(&ev["subtype"]));
            self.note(ev, &format!("Error: {why}"), true);
        }
        self.signals.push(Signal::TurnEnded);
    }

    /// Blocks a stopped turn left half written stay as they are.
    fn finish_stream(&mut self) {
        for b in self.stream.take().into_iter().flat_map(|s| s.blocks) {
            if b.taken {
                continue;
            }
            if !b.text {
                if let Some(t) = self.thought(b.place) {
                    let done = Thought {
                        live: false,
                        ..std::mem::take(t)
                    };
                    self.set_thought(b.place, done);
                }
            } else if let Some(i) = self.index(b.place.entry)
                && let Kind::Reply { text, streaming } = &mut self.entries[i].kind
            {
                *streaming = false;
                if text.trim().is_empty() {
                    self.entries.remove(i);
                }
            }
        }
    }

    fn apply_system(&mut self, ev: &Value, history: bool) {
        match s(&ev["subtype"]) {
            "init" => {
                self.busy |= !history;
                self.info.turn(ev);
                if let Some(cwd) = ev["cwd"].as_str() {
                    if !history && cwd != self.cwd {
                        self.signals.push(Signal::Moved);
                    }
                    cwd.clone_into(&mut self.cwd);
                }
            }
            "status" => {
                if let Some(mode) = ev["permissionMode"].as_str() {
                    mode.clone_into(&mut self.info.mode);
                }
                self.doing = (ev["status"] == "compacting").then(|| "Compacting".into());
            }
            "compact_boundary" => self.note(ev, "Conversation compacted", false),
            "bridge_state" => {
                self.note(ev, &format!("Remote control: {}", s(&ev["state"])), false);
            }
            "background_tasks_changed" => self.info.set_tasks(&ev["tasks"]),
            // A task a tool call started is already shown by that call.
            "task_notification" if !self.calls.contains_key(s(&ev["tool_use_id"])) => {
                let summary = s(&ev["summary"]);
                if !summary.is_empty() {
                    self.note(ev, summary, false);
                }
            }
            _ => {}
        }
    }

    fn apply_response(&mut self, ev: &Value) {
        let r = &ev["response"];
        let body = &r["response"];
        if r["request_id"] == "mandor_init" {
            self.signals.push(Signal::Moved);
            return self.info.init(body);
        }
        if r["subtype"] == "error" {
            self.note(ev, &format!("Error: {}", s(&r["error"])), true);
        }
        if body["mcpServers"].is_array() {
            self.info.set_servers(&body["mcpServers"]);
        }
        // The settings name the model before the first turn does.
        let model = body["model"].as_str().or(body["applied"]["model"].as_str());
        if let Some(model) = model {
            self.info.set_model(model);
        }
        if let Some(effort) = body["applied"]["effort"].as_str() {
            effort.clone_into(&mut self.info.effort);
        }
        if let Some(on) = body["applied"]["ultracode"].as_bool() {
            self.info.ultracode = on;
            self.info.has_ultracode = body["applied"]["ultracodeAvailable"] == true;
        }
        if let Some(used) = body["contextUsage"]["percentage"].as_f64() {
            self.info.context = Some(used);
            self.info.tokens = body["contextUsage"]["totalTokens"].as_u64();
        }
        if let Some(url) = body["session_url"].as_str() {
            self.note(ev, &format!("Remote control on: {url}"), false);
        }
        if let (Some(gone), Some(uuid)) =
            (body["cancelled"].as_bool(), body["message_uuid"].as_str())
        {
            let text = if gone { self.withdraw(uuid) } else { None };
            let uuid = uuid.to_owned();
            return self.signals.push(Signal::Withdrawn { uuid, text });
        }
        if let Some(request) = r["request_id"].as_str() {
            self.signals.push(Signal::Answer {
                request: request.into(),
                response: r.clone(),
            });
        }
    }

    fn withdraw(&mut self, uuid: &str) -> Option<String> {
        let is = |q: &Queued| q.uuid.as_deref() == Some(uuid);
        let i = self.queued.iter().position(is)?;
        match self.queued.remove(i).kind {
            Kind::User { text, .. } => Some(text),
            _ => None,
        }
    }

    fn call(&mut self, id: &str) -> Option<&mut Call> {
        let place = *self.calls.get(id)?;
        match self.kind(place.entry)? {
            Kind::Work(steps) => match steps.get_mut(place.step?)? {
                Step::Call(call) => Some(call),
                Step::Thought(_) => None,
            },
            _ => None,
        }
    }

    fn call_result(&mut self, b: &Value) {
        let Some(call) = self.call(s(&b["tool_use_id"])) else {
            return;
        };
        call.state = if b["is_error"] == true {
            CallState::Failed
        } else {
            CallState::Done
        };
        call.result = result_text(&b["content"]);
        call.image = b["content"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(is_image));
    }

    /// What was answered to claude's questions. The transcript has it beside the result, under
    /// another name than the live events.
    fn answers(&mut self, ev: &Value) {
        let result = match &ev["tool_use_result"] {
            Value::Null => &ev["toolUseResult"],
            result => result,
        };
        let given = &result["answers"];
        let questions = result["questions"].as_array().into_iter().flatten();
        let pairs = questions.filter_map(|q| {
            let q = s(&q["question"]);
            Some((q.to_owned(), given[q].as_str()?.to_owned()))
        });
        let pairs: Vec<_> = pairs.collect();
        if !pairs.is_empty() {
            self.push(ev, Kind::Answers(pairs));
        }
    }

    /// A request that needs no answer any more: how it went stays on what it was about.
    fn resolve(&mut self, ev: &Value, verdict: Verdict) {
        let id = s(&ev["request_id"]);
        let Some(i) = self.asks.iter().position(|a| a.id == id) else {
            return;
        };
        let ask = self.asks.remove(i);
        let note = match (&ask.kind, verdict) {
            (_, Verdict::Cancelled) => format!("Cancelled: {}", ask.title),
            // The answers follow as the tool's result.
            (AskKind::Questions(_), Verdict::Allowed) => return,
            (AskKind::Questions(_), Verdict::Denied) => "Questions skipped".into(),
            (AskKind::Plan(_), Verdict::Allowed) => "Plan approved".into(),
            (AskKind::Plan(_), Verdict::Denied) => "Plan not approved yet".into(),
            (AskKind::Tool(_), _) => format!("{}: {}", verdict.word(), ask.title),
        };
        match self.call(&ask.call) {
            Some(call) if matches!(ask.kind, AskKind::Tool(_)) => call.verdict = Some(verdict),
            _ => self.note(ev, &note, false),
        }
    }

    fn finish_calls(&mut self) {
        for e in &mut self.entries {
            let Kind::Work(steps) = &mut e.kind else {
                continue;
            };
            for step in steps {
                if let Step::Call(c) = step
                    && c.state == CallState::Running
                {
                    c.state = CallState::Stopped;
                }
            }
        }
    }

    fn ask(&mut self, ev: &Value) {
        let id = s(&ev["request_id"]).to_owned();
        if self.asked.contains(&id) {
            return;
        }
        self.asked.push(id.clone());
        let r = &ev["request"];
        let (tool, input) = (s(&r["tool_name"]), &r["input"]);
        let (title, about, kind) = match tool {
            "AskUserQuestion" => {
                let question = |q: &Value| Question {
                    text: s(&q["question"]).to_owned(),
                    several: q["multiSelect"] == true,
                    options: q["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|o| (s(&o["label"]).to_owned(), s(&o["description"]).to_owned()))
                        .collect(),
                };
                let questions = input["questions"].as_array().into_iter().flatten();
                let questions: Vec<_> = questions.map(question).collect();
                (
                    "Claude has a question".into(),
                    String::new(),
                    AskKind::Questions(questions),
                )
            }
            "ExitPlanMode" => (
                "Ready to implement this plan?".into(),
                String::new(),
                AskKind::Plan(s(&input["plan"]).into()),
            ),
            _ => {
                let title = match tool {
                    "Bash" => "Run a command?".into(),
                    "Edit" | "MultiEdit" | "NotebookEdit" => "Edit a file?".into(),
                    "Write" => "Write a file?".into(),
                    "Read" => "Read a file?".into(),
                    "WebFetch" => "Open a web page?".into(),
                    "WebSearch" => "Search the web?".into(),
                    _ => {
                        let name = r["display_name"].as_str().map(str::to_owned);
                        format!("Allow {}?", name.unwrap_or_else(|| tool_label(tool)))
                    }
                };
                let mut about = vec![s(&r["description"]).to_owned()];
                if let Some(path) = r["blocked_path"].as_str()
                    && !std::path::Path::new(path).starts_with(&self.cwd)
                {
                    about.push(format!("Outside the project: {path}"));
                }
                about.retain(|l| !l.is_empty());
                let shown = match detail(tool, input) {
                    Detail::None => Detail::Text(match input["command"].as_str() {
                        Some(command) => command.to_owned(),
                        None => arg(input, &self.cwd),
                    }),
                    Detail::Diff(d) => {
                        about.push(arg(input, &self.cwd));
                        Detail::Diff(d)
                    }
                    other => other,
                };
                (title, about.join("\n"), AskKind::Tool(shown))
            }
        };
        let rules = &r["permission_suggestions"];
        self.asks.push(Ask {
            id,
            title,
            about,
            kind,
            input: input.clone(),
            call: s(&r["tool_use_id"]).to_owned(),
            rules: rules
                .as_array()
                .filter(|r| !r.is_empty())
                .map(|_| rules.clone()),
            answering: false,
        });
    }

    /// What claude is doing, in a few words, while it works.
    pub fn activity(&self) -> String {
        if !self.asks.is_empty() {
            return "Waiting for your answer".into();
        }
        if let Some(doing) = &self.doing {
            return doing.clone();
        }
        match self.entries.last().map(|e| &e.kind) {
            Some(Kind::Thought(t)) if t.live => return "Thinking".into(),
            Some(Kind::Work(steps)) => match steps.last() {
                Some(Step::Thought(t)) if t.live => return "Thinking".into(),
                Some(Step::Call(_)) => {
                    let running = steps.iter().rev().find_map(|s| match s {
                        Step::Call(c) if c.state == CallState::Running => Some(c),
                        _ => None,
                    });
                    if let Some(call) = running {
                        return call.activity();
                    }
                }
                _ => {}
            },
            _ => {}
        }
        "Working".into()
    }

    /// The newest message still waiting that can be taken back.
    pub fn last_queued(&self) -> Option<&str> {
        self.queued.iter().rev().find_map(|q| q.uuid.as_deref())
    }

    /// What the user wrote in a message that was never sent.
    pub fn unsent_text(&self, uuid: &str) -> Option<&str> {
        let q = self.unsent.iter().find(|q| q.uuid.as_deref() == Some(uuid));
        match &q?.kind {
            Kind::User { text, .. } => Some(text),
            _ => None,
        }
    }

    /// Takes an unsent message off the list, if it is only here.
    pub fn take_unsent_here(&mut self, uuid: &str) -> Option<Kind> {
        let is = |q: &Queued| q.uuid.as_deref() == Some(uuid);
        let i = self
            .unsent
            .iter()
            .position(is)
            .filter(|_| self.unsent_here)?;
        Some(self.unsent.remove(i).kind)
    }

    /// The claude process behind it stopped, and `unsent` is what it left. An older Mandor
    /// doesn't say: then all that waited is lost there, and only here to be taken back.
    pub fn ended(&mut self, unsent: &Value) {
        self.busy = false;
        self.doing = None;
        self.finish_stream();
        self.finish_calls();
        self.asks.clear();
        self.info.tasks.clear();
        self.suggestion.clear();
        if unsent.is_array() {
            self.set_unsent(unsent);
            let left = |q: &Queued| self.unsent.iter().any(|u| u.uuid == q.uuid);
            self.queued.retain(|q| !left(q));
            // The rest was taken in, which claude had no time to tell.
            self.deliver(|_| true);
        } else {
            self.unsent.append(&mut self.queued);
            self.unsent_here = true;
        }
    }
}

#[cfg(test)]
mod tests;
