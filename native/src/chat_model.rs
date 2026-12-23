//! A chat session's conversation, built from claude's stream-json events the way
//! ui/chat.js builds its DOM: transcript history first, then the snapshot and live
//! `chat-event`s, de-duplicated by `seq`. No GPUI here, so it is unit-tested.

use std::collections::HashMap;

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolState {
    Pending,
    Done,
    Error,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermState {
    Open,
    Answering,
    Allowed,
    Denied,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    User(String),
    Assistant {
        text: String,
        streaming: bool,
    },
    Thinking(String),
    Tool {
        name: String,
        arg: String,
        state: ToolState,
        result: String,
    },
    Note(String),
    Permission {
        request_id: String,
        title: String,
        detail: String,
        input: Value,
        state: PermState,
    },
}

#[derive(Default)]
struct Stream {
    msg_id: String,
    /// Per content-block index: the item it streams into.
    by_index: HashMap<u64, usize>,
    /// In order: block type, item, and whether a final block has taken it over.
    items: Vec<(&'static str, usize, bool)>,
}

#[derive(Default)]
pub struct ChatModel {
    pub items: Vec<Item>,
    pub busy: bool,
    pub last_seq: u64,
    /// Items changed since the view last took them, so it re-measures only those.
    pub changed: Vec<usize>,
    tools: HashMap<String, usize>,
    perms: HashMap<String, usize>,
    stream: Option<Stream>,
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

/// What a user-role string is: typed text, a slash command echo, command output,
/// a note, or bookkeeping that isn't shown (classifyUserText in ui/chat.js).
fn classify_user_text(t: &str) -> Option<Item> {
    let tag = |name: &str| {
        let open = format!("<{name}>");
        let close = format!("</{name}>");
        let start = t.find(&open)? + open.len();
        let end = t[start..].find(&close)? + start;
        Some(&t[start..end])
    };
    if t.contains("<local-command-caveat>") {
        return None;
    }
    if let Some(cmd) = tag("command-name") {
        let args = tag("command-args").unwrap_or_default().trim();
        return Some(Item::User(if args.is_empty() {
            cmd.to_owned()
        } else {
            format!("{cmd} {args}")
        }));
    }
    if let Some(out) = tag("local-command-stdout") {
        return (!out.trim().is_empty()).then(|| Item::Note(out.trim().to_owned()));
    }
    if let Some(bash) = tag("bash-input") {
        return Some(Item::User(format!("! {bash}")));
    }
    if let Some(out) = tag("bash-stdout") {
        let all: Vec<&str> = [Some(out), tag("bash-stderr")]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        return (!all.is_empty()).then(|| Item::Note(all.join("\n")));
    }
    let trimmed = t.trim();
    if trimmed.starts_with("[Request interrupted by user") && trimmed.ends_with(']') {
        return Some(Item::Note("Interrupted".into()));
    }
    Some(Item::User(t.to_owned()))
}

/// The one argument worth showing on a collapsed tool card (toolArg in ui/chat.js).
fn tool_arg(input: &Value) -> String {
    [
        "command",
        "file_path",
        "notebook_path",
        "path",
        "pattern",
        "url",
        "query",
        "skill",
        "description",
        "prompt",
    ]
    .iter()
    .find_map(|k| input[*k].as_str())
    .unwrap_or_default()
    .lines()
    .next()
    .unwrap_or_default()
    .to_owned()
}

fn tool_result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| p["type"] != "image")
            .map(|p| match p["type"].as_str() {
                Some("text") => s(&p["text"]).to_owned(),
                Some(other) => format!("[{other}]"),
                None => String::new(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn blocks(content: &Value) -> Vec<Value> {
    match content {
        Value::Array(a) => a.clone(),
        Value::Null => Vec::new(),
        other => vec![
            serde_json::json!({ "type": "text", "text": other.as_str().map(str::to_owned).unwrap_or_else(|| other.to_string()) }),
        ],
    }
}

impl ChatModel {
    fn push(&mut self, item: Item) -> usize {
        self.items.push(item);
        let ix = self.items.len() - 1;
        self.changed.push(ix);
        ix
    }

    fn touch(&mut self, ix: usize) {
        self.changed.push(ix);
    }

    /// Transcript entries from `chat_history`: no `seq`, applied in order.
    pub fn load_history(&mut self, entries: &[Value]) {
        for ev in entries {
            self.apply(ev, true);
        }
        self.finish_stale_tools();
    }

    /// The snapshot's or a `chat-event`'s events; ones at or below `last_seq` were
    /// already applied. `stream_event`s carry no `seq` and always apply.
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
    }

    pub fn apply(&mut self, ev: &Value, history: bool) {
        match s(&ev["type"]) {
            "mandor_user" => {
                self.busy = true;
                self.push(Item::User(s(&ev["text"]).to_owned()));
            }
            "mandor_bash" => {
                self.push(Item::User(format!("! {}", s(&ev["command"]))));
            }
            "mandor_bash_output" => {
                let out = [s(&ev["stdout"]), s(&ev["stderr"])]
                    .iter()
                    .map(|t| t.trim())
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                self.push(Item::Note(if out.is_empty() {
                    "No output".into()
                } else {
                    out
                }));
            }
            "user" => self.apply_user(ev),
            "assistant" => self.apply_assistant(ev, history),
            "stream_event" => self.apply_partial(ev),
            "result" => {
                self.busy = false;
                self.stream = None;
                self.finish_stale_tools();
                self.stop_streaming();
                if ev["subtype"] == "error_during_execution"
                    && self.items.last() != Some(&Item::Note("Interrupted".into()))
                {
                    self.push(Item::Note("Stopped with an error".into()));
                }
            }
            "system" => {
                if ev["subtype"] == "init" && !history {
                    self.busy = true;
                }
            }
            "control_request" if ev["request"]["subtype"] == "can_use_tool" => {
                self.permission(ev);
            }
            "control_cancel_request" => self.resolve(s(&ev["request_id"]), PermState::Cancelled),
            "mandor_resolved" => {
                let state = if ev["behavior"] == "allow" {
                    PermState::Allowed
                } else {
                    PermState::Denied
                };
                self.resolve(s(&ev["request_id"]), state);
            }
            "conversation_reset" => {
                self.push(Item::Note("Conversation cleared".into()));
            }
            "mandor_stderr" => {
                self.push(Item::Note(s(&ev["text"]).to_owned()));
            }
            _ => {}
        }
    }

    fn apply_user(&mut self, ev: &Value) {
        if ev["isMeta"] == true {
            return;
        }
        if ev["isCompactSummary"] == true {
            self.push(Item::Note("Conversation compacted".into()));
            return;
        }
        let content = &ev["message"]["content"];
        if ev["isSynthetic"] == true && (ev["isReplay"] != true || content.is_string()) {
            return;
        }
        let parent = !ev["parent_tool_use_id"].is_null();
        if let Some(text) = content.as_str() {
            if !parent && let Some(item) = classify_user_text(text) {
                self.push(item);
            }
            return;
        }
        for block in content.as_array().into_iter().flatten() {
            match s(&block["type"]) {
                "tool_result" => self.tool_result(block),
                "text" if !parent => {
                    if let Some(item) = classify_user_text(s(&block["text"])) {
                        self.push(item);
                    }
                }
                "image" if !parent => {
                    self.push(Item::Note("[image]".into()));
                }
                _ => {}
            }
        }
    }

    fn apply_assistant(&mut self, ev: &Value, history: bool) {
        if !ev["parent_tool_use_id"].is_null() {
            return;
        }
        if !history {
            self.busy = true;
        }
        let msg = &ev["message"];
        let msg_id = s(&msg["id"]).to_owned();
        for b in &blocks(&msg["content"]) {
            match s(&b["type"]) {
                "text" => {
                    let text = s(&b["text"]);
                    let streamed = self.take_streamed(&msg_id, "text");
                    if text.trim().is_empty() {
                        continue;
                    }
                    let item = Item::Assistant {
                        text: text.to_owned(),
                        streaming: false,
                    };
                    match streamed {
                        Some(ix) => {
                            self.items[ix] = item;
                            self.touch(ix);
                        }
                        None => {
                            self.push(item);
                        }
                    }
                }
                "thinking" => {
                    let text = s(&b["thinking"]).trim().to_owned();
                    match self.take_streamed(&msg_id, "thinking") {
                        Some(ix) => {
                            self.items[ix] = Item::Thinking(text);
                            self.touch(ix);
                        }
                        None if !text.is_empty() => {
                            self.push(Item::Thinking(text));
                        }
                        None => {}
                    }
                }
                "tool_use" => {
                    let id = s(&b["id"]).to_owned();
                    if self.tools.contains_key(&id) {
                        continue;
                    }
                    let ix = self.push(Item::Tool {
                        name: s(&b["name"]).to_owned(),
                        arg: tool_arg(&b["input"]),
                        state: ToolState::Pending,
                        result: String::new(),
                    });
                    self.tools.insert(id, ix);
                }
                _ => {}
            }
        }
    }

    /// The item a streamed block was drawn in, so the final block replaces it.
    fn take_streamed(&mut self, msg_id: &str, kind: &str) -> Option<usize> {
        let stream = self.stream.as_mut().filter(|s| s.msg_id == msg_id)?;
        let (_, ix, taken) = stream
            .items
            .iter_mut()
            .find(|(k, _, taken)| *k == kind && !*taken)?;
        *taken = true;
        Some(*ix)
    }

    fn apply_partial(&mut self, ev: &Value) {
        if !ev["parent_tool_use_id"].is_null() {
            return;
        }
        let e = &ev["event"];
        match s(&e["type"]) {
            "message_start" => {
                self.stream = Some(Stream {
                    msg_id: s(&e["message"]["id"]).to_owned(),
                    ..Default::default()
                });
                self.busy = true;
            }
            "content_block_start" => {
                if self.stream.is_none() {
                    return;
                }
                let (kind, item) = match s(&e["content_block"]["type"]) {
                    "text" => (
                        "text",
                        Item::Assistant {
                            text: String::new(),
                            streaming: true,
                        },
                    ),
                    "thinking" => ("thinking", Item::Thinking(String::new())),
                    _ => return,
                };
                let ix = self.push(item);
                if let Some(stream) = self.stream.as_mut() {
                    stream.items.push((kind, ix, false));
                    if let Some(index) = e["index"].as_u64() {
                        stream.by_index.insert(index, ix);
                    }
                }
            }
            "content_block_delta" => {
                let Some(st) = self.stream.as_ref() else {
                    return;
                };
                let Some(&ix) = e["index"].as_u64().and_then(|i| st.by_index.get(&i)) else {
                    return;
                };
                if st.items.iter().any(|&(_, i, taken)| i == ix && taken) {
                    return;
                }
                let delta = &e["delta"];
                match (&mut self.items[ix], s(&delta["type"])) {
                    (Item::Assistant { text, .. }, "text_delta") => {
                        text.push_str(s(&delta["text"]))
                    }
                    (Item::Thinking(text), "thinking_delta") => {
                        text.push_str(s(&delta["thinking"]))
                    }
                    _ => return,
                }
                self.touch(ix);
            }
            _ => {}
        }
    }

    fn tool_result(&mut self, block: &Value) {
        let Some(&ix) = self.tools.get(s(&block["tool_use_id"])) else {
            return;
        };
        if let Item::Tool { state, result, .. } = &mut self.items[ix] {
            *state = if block["is_error"] == true {
                ToolState::Error
            } else {
                ToolState::Done
            };
            *result = tool_result_text(&block["content"]);
            self.touch(ix);
        }
    }

    fn finish_stale_tools(&mut self) {
        let pending: Vec<usize> = self.tools.values().copied().collect();
        for ix in pending {
            if let Item::Tool { state, .. } = &mut self.items[ix]
                && *state == ToolState::Pending
            {
                *state = ToolState::Stopped;
                self.changed.push(ix);
            }
        }
    }

    fn stop_streaming(&mut self) {
        for ix in 0..self.items.len() {
            if let Item::Assistant { streaming, .. } = &mut self.items[ix]
                && *streaming
            {
                *streaming = false;
                self.changed.push(ix);
            }
        }
    }

    fn permission(&mut self, ev: &Value) {
        let id = s(&ev["request_id"]).to_owned();
        if self.perms.contains_key(&id) {
            return;
        }
        let r = &ev["request"];
        let name = r["display_name"].as_str().unwrap_or(s(&r["tool_name"]));
        let input = r["input"].clone();
        let (title, detail) = match s(&r["tool_name"]) {
            "AskUserQuestion" => ("Claude has a question".to_owned(), String::new()),
            "ExitPlanMode" => (
                "Ready to implement this plan?".to_owned(),
                s(&input["plan"]).to_owned(),
            ),
            _ => {
                let mut detail = String::new();
                if let Some(d) = r["description"].as_str() {
                    detail.push_str(d);
                    detail.push('\n');
                }
                let arg = tool_arg(&input);
                detail.push_str(if arg.is_empty() { "" } else { &arg });
                (format!("Allow {name}?"), detail.trim().to_owned())
            }
        };
        let ix = self.push(Item::Permission {
            request_id: id.clone(),
            title,
            detail,
            input,
            state: PermState::Open,
        });
        self.perms.insert(id, ix);
    }

    fn resolve(&mut self, request_id: &str, to: PermState) {
        let Some(&ix) = self.perms.get(request_id) else {
            return;
        };
        if let Item::Permission { state, .. } = &mut self.items[ix] {
            *state = to;
            self.changed.push(ix);
        }
    }

    /// The user pressed Allow or Deny: shown as busy until `mandor_resolved` comes.
    pub fn answering(&mut self, request_id: &str) -> Option<Value> {
        let &ix = self.perms.get(request_id)?;
        match &mut self.items[ix] {
            Item::Permission { state, input, .. } if *state == PermState::Open => {
                *state = PermState::Answering;
                self.changed.push(ix);
                Some(input.clone())
            }
            _ => None,
        }
    }

    pub fn take_changed(&mut self) -> Vec<usize> {
        let mut c = std::mem::take(&mut self.changed);
        c.sort_unstable();
        c.dedup();
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn history_then_snapshot_dedupes_by_seq() {
        let mut m = ChatModel::default();
        m.load_history(&[
            json!({"type": "user", "message": {"content": "hi"}}),
            json!({"type": "assistant", "message": {"id": "a", "content": [{"type": "text", "text": "hello"}]}}),
        ]);
        m.apply_events(&[
            json!({"seq": 1, "type": "mandor_user", "text": "again"}),
            json!({"seq": 2, "type": "result", "subtype": "success"}),
        ]);
        m.apply_events(&[json!({"seq": 2, "type": "mandor_user", "text": "dup"})]);
        assert_eq!(m.items.len(), 3);
        assert_eq!(m.items[2], Item::User("again".into()));
        assert!(!m.busy);
        assert_eq!(m.last_seq, 2);
    }

    #[test]
    fn streamed_text_is_replaced_by_the_final_block() {
        let mut m = ChatModel::default();
        let se = |e: Value| json!({"type": "stream_event", "event": e});
        m.apply_events(&[
            se(json!({"type": "message_start", "message": {"id": "m1"}})),
            se(json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text"}})),
            se(json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Hel"}})),
            se(json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "lo"}})),
        ]);
        assert_eq!(
            m.items,
            vec![Item::Assistant {
                text: "Hello".into(),
                streaming: true
            }]
        );
        m.apply_events(&[json!({"seq": 5, "type": "assistant",
            "message": {"id": "m1", "content": [{"type": "text", "text": "Hello there"}]}})]);
        assert_eq!(
            m.items,
            vec![Item::Assistant {
                text: "Hello there".into(),
                streaming: false
            }]
        );
    }

    #[test]
    fn tool_cards_get_results_and_stale_ones_stop() {
        let mut m = ChatModel::default();
        m.apply_events(&[
            json!({"seq": 1, "type": "assistant", "message": {"id": "m", "content": [
                {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls -la\necho"}},
                {"type": "tool_use", "id": "t2", "name": "Read", "input": {"file_path": "/x"}}]}}),
            json!({"seq": 2, "type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": "out"}]}]}}),
            json!({"seq": 3, "type": "result", "subtype": "success"}),
        ]);
        assert_eq!(
            m.items[0],
            Item::Tool {
                name: "Bash".into(),
                arg: "ls -la".into(),
                state: ToolState::Done,
                result: "out".into()
            }
        );
        assert!(matches!(
            m.items[1],
            Item::Tool {
                state: ToolState::Stopped,
                ..
            }
        ));
    }

    #[test]
    fn permission_prompt_answer_and_resolution() {
        let mut m = ChatModel::default();
        m.apply_events(&[json!({"seq": 1, "type": "control_request", "request_id": "r1",
            "request": {"subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "rm x"}}})]);
        let Item::Permission { title, detail, .. } = &m.items[0] else {
            panic!()
        };
        assert_eq!((title.as_str(), detail.as_str()), ("Allow Bash?", "rm x"));
        assert_eq!(m.answering("r1"), Some(json!({"command": "rm x"})));
        assert_eq!(m.answering("r1"), None);
        m.apply_events(&[
            json!({"seq": 2, "type": "mandor_resolved", "request_id": "r1", "behavior": "deny"}),
        ]);
        assert!(matches!(
            m.items[0],
            Item::Permission {
                state: PermState::Denied,
                ..
            }
        ));
    }

    #[test]
    fn user_text_kinds() {
        assert_eq!(classify_user_text("<local-command-caveat>x"), None);
        assert_eq!(
            classify_user_text(
                "<command-name>/model</command-name><command-args>opus</command-args>"
            ),
            Some(Item::User("/model opus".into()))
        );
        assert_eq!(
            classify_user_text("[Request interrupted by user for tool use]"),
            Some(Item::Note("Interrupted".into()))
        );
        assert_eq!(
            classify_user_text("<bash-stdout>a\n</bash-stdout><bash-stderr></bash-stderr>"),
            Some(Item::Note("a".into()))
        );
    }
}
