//! Chat sessions: `claude -p` driven over stream-json instead of a PTY.
//!
//! The default kind of session (the terminal is the other). Each chat session is one
//! long-lived `claude` process reading user messages and control requests as
//! JSON lines on stdin and writing events as JSON lines on stdout. Permission
//! prompts arrive as `control_request{can_use_tool}` (via the hidden
//! `--permission-prompt-tool stdio`) and are answered with `chat_permission`.
//!
//! Events are batched into one `chat-event` per flush, like `pty-output`, and
//! the non-partial ones are kept in a per-session log so a client that connects
//! later can rebuild the view with `chat_snapshot`. Earlier turns of a resumed
//! session are not replayed by claude; `chat_history` reads them from the
//! transcript instead.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::ops::ControlFlow;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::app::App;
use crate::compaction::Compaction;
use memchr::memmem;
use serde::{Deserialize, Serialize};
use serde_json::value::{to_raw_value, RawValue};
use serde_json::{json, Value};

use crate::pty::{LiveSession, PtyState};
use crate::runtime::{RuntimeHandle, SessionRuntime, Status};
use crate::sessions::lines_back;
use crate::unsent::Message;

const FLUSH_INTERVAL: Duration = Duration::from_millis(40);
// Long enough for MCP servers to finish connecting after claude starts.
const MCP_CHECK_AFTER: Duration = Duration::from_secs(10);
const FLUSH_EVENTS: usize = 256;
const LOG_CAP: usize = 5000;
const HISTORY_CAP: usize = 600;
// What is sent of a conversation when it is opened. Apps up to build 530 read
// no reply over 10 MiB, which also has claude's commands and the unsent messages.
const OPENED_BYTES: usize = 9 * 1024 * 1024;
const LOG_BYTES: usize = 7 * 1024 * 1024;
// What one event counts for at most, so a huge one doesn't drive out the rest.
const EVENT_BYTES: usize = 1024 * 1024;
// Tool results (file reads, command output) can be megabytes; the UI shows a
// collapsed preview, so cap what crosses IPC and the remote socket.
const TOOL_RESULT_CAP: usize = 8 * 1024;
const BASH_OUTPUT_CAP: usize = 30_000;
const BASH_TIMEOUT: Duration = Duration::from_secs(120);
const INIT_REQUEST_ID: &str = "mandor_init";

/// Env vars a parent claude session sets for its children. Inherited by a chat
/// process (e.g. when Mandor itself was started from a claude session) they
/// make it a "child" session, which turns transcript saving off.
const PARENT_SESSION_ENV: [&str; 11] = [
    "CLAUDECODE",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_BRIDGE_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_PID",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    crate::mcp::KEY_ENV,
];

struct ChatSession {
    cwd: String,
    // The worktree a new session was asked to make for itself.
    worktree: Option<String>,
    child: Child,
    // Written outside the session map's lock: a full pipe blocks the write
    // until claude reads, and the map must not wait on that.
    stdin: Arc<Mutex<ChildStdin>>,
    profile_id: Option<String>,
    mcp_key: String,
    // Transcript length when the process started: history is read up to here,
    // and everything after it arrives as live events.
    history_offset: u64,
    shared: Arc<Mutex<Shared>>,
    // `!` commands and their output, sent ahead of the next user message the
    // way the terminal's bash mode records them. Kept on disk too, so a
    // restart before that message doesn't lose them.
    pending_bash: Vec<BashRun>,
    name: Option<String>,
}

impl ChatSession {
    fn place(&self) -> WorkPlace {
        WorkPlace {
            reported: self.shared.lock().ok().and_then(|sh| sh.cwd.clone()),
            cwd: self.cwd.clone(),
            worktree: self.worktree.clone(),
        }
    }
}

/// What is known about where a session's claude works.
struct WorkPlace {
    reported: Option<String>,
    cwd: String,
    worktree: Option<String>,
}

impl WorkPlace {
    /// claude reports its folder only with the first turn, but makes the
    /// worktree right at the start. Looks at the disk.
    fn folder(self) -> String {
        if let Some(cwd) = self.reported {
            return cwd;
        }
        self.worktree
            .and_then(|name| {
                Path::new(&self.cwd)
                    .ancestors()
                    .map(|dir| dir.join(".claude/worktrees").join(&name))
                    .find(|dir| dir.join(".git").exists())
            })
            .map_or(self.cwd, |dir| dir.to_string_lossy().into_owned())
    }
}

/// State the batcher thread updates while the session map is not locked.
#[derive(Default)]
struct Shared {
    // Kept serialized: a snapshot then copies pointers, not event trees, and a
    // serialized event takes a third of the memory of its Value.
    log: VecDeque<Arc<RawValue>>,
    log_bytes: usize,
    // What the log dropped that still holds, with its number: see `keep_state`.
    kept: HashMap<String, (u64, Arc<RawValue>)>,
    // Numbers logged events, so a client merging a snapshot with live events
    // can drop the ones it already has.
    seq: u64,
    init: Option<Arc<RawValue>>,
    busy: bool,
    last_active: Option<Instant>,
    // Where claude actually runs: a `-w` session moves into its worktree.
    cwd: Option<String>,
    // A turn ended or claude asked for permission, and nobody has looked yet.
    attention: bool,
    // Agents of claude's that go on after its turn, which then hears of them.
    agents: usize,
    // Mid-turn but blocked on a permission answer.
    waiting: bool,
    background_tasks: usize,
    // The last event that listed them, with its number: the log may have
    // dropped it while they still run.
    tasks_event: Option<(u64, Arc<RawValue>)>,
    // Messages sent mid-turn that claude has not picked up yet: (id, text, uuid).
    // Each is also a file in `unsent_folder`, for when claude ends before it does.
    queued: VecDeque<(u64, String, String)>,
    next_queued_id: u64,
    // The full images of queued messages, by uuid, so Edit can put them back.
    queued_images: HashMap<String, Vec<ChatImage>>,
    unsent_folder: Option<PathBuf>,
    // The message that started the turn: its echo is of none that waits.
    turn_uuid: Option<String>,
    // Pending get_settings requests: their replies keep only `applied`.
    settings_requests: HashSet<String>,
    // Pending set_permission_mode requests: the mode each asked for.
    mode_requests: HashMap<String, String>,
    // The user stopped the running turn, so its end is no news to them.
    interrupted: bool,
    // MCP servers this process was already asked to reconnect, and the ids of
    // those requests, whose replies clients don't need.
    mcp_retried: HashSet<String>,
    mcp_retry_requests: HashSet<String>,
    // When the usage limit that claude last reported as reached resets.
    limit_resets_at: Option<u64>,
    compaction: Compaction,
}

impl Shared {
    /// What the log dropped that a client still needs, in order: it skips an event whose number
    /// is lower than that of the one before.
    fn still_holds(&self) -> Vec<&Arc<RawValue>> {
        let first = self.seq + 1 - self.log.len() as u64;
        let tasks = self.tasks_event.iter().filter(|(seq, _)| *seq < first);
        let mut all: Vec<_> = tasks.chain(self.kept.values()).collect();
        all.sort_by_key(|(seq, _)| *seq);
        all.dedup_by_key(|(seq, _)| *seq);
        all.into_iter().map(|(_, ev)| ev).collect()
    }

    /// Permission requests that are still unanswered, oldest first.
    fn asked(&self) -> Vec<String> {
        let all = self.still_holds().into_iter().chain(&self.log);
        waiting_permissions(&parse_matching(all, &PERMISSION_EVENTS))
    }

    /// The part of a compaction that the session asked for that is to be sent now: claude is
    /// idle, and whatever the user wrote or was asked comes first.
    fn own_due(&self) -> Option<String> {
        let idle = self.compaction.is_open() && !self.busy && self.queued.is_empty();
        let text = self.compaction.due().filter(|_| idle)?;
        self.asked().is_empty().then_some(text)
    }
}

type Sessions = Arc<Mutex<HashMap<String, ChatSession>>>;

#[derive(Clone, Default)]
pub struct ChatState {
    sessions: Sessions,
    // Sessions whose claude quit on its own or was closed, until respawned.
    exited: Arc<Mutex<HashSet<String>>>,
}

impl ChatState {
    /// Where a running chat's claude works. Looks at the disk.
    pub fn folder(&self, id: &str) -> Option<String> {
        let place = self.sessions.lock().ok()?.get(id).map(ChatSession::place);
        place.map(WorkPlace::folder)
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.sessions.lock().is_ok_and(|m| m.contains_key(id))
    }

    pub fn runtime(&self, id: &str) -> Option<RuntimeHandle> {
        let map = self.sessions.lock().ok()?;
        let rt: RuntimeHandle = map.get(id)?.shared.clone();
        Some(rt)
    }

    /// The uuids of the messages that wait in a running session's queue.
    pub fn waiting_messages(&self, id: &str) -> HashSet<String> {
        let shared = with_session(self, id, |s| Ok(s.shared.clone()));
        let Ok(shared) = shared else {
            return HashSet::new();
        };
        let Ok(sh) = shared.lock() else {
            return HashSet::new();
        };
        sh.queued.iter().map(|(_, _, uuid)| uuid.clone()).collect()
    }

    pub fn has_exited(&self, id: &str) -> bool {
        self.exited.lock().is_ok_and(|e| e.contains(id))
    }

    /// How long since the session last did anything, while it runs.
    pub fn idle_for(&self, id: &str) -> Option<Duration> {
        let map = self.sessions.lock().ok()?;
        let sh = map.get(id)?.shared.lock().ok()?;
        Some(sh.last_active.map_or(Duration::ZERO, |t| t.elapsed()))
    }

    /// The runtime of every live session.
    pub fn runtimes(&self) -> Vec<(String, RuntimeHandle)> {
        let Ok(map) = self.sessions.lock() else {
            return Vec::new();
        };
        map.iter()
            .map(|(id, s)| {
                let rt: RuntimeHandle = s.shared.clone();
                (id.clone(), rt)
            })
            .collect()
    }

    /// The profiles that own a live session (None = the default window).
    pub fn live_profiles(&self) -> Vec<Option<String>> {
        let Ok(map) = self.sessions.lock() else {
            return Vec::new();
        };
        map.values().map(|s| s.profile_id.clone()).collect()
    }

    /// Live sessions owned by `profile` (None = the default window).
    pub fn live_sessions(&self, profile: Option<&str>) -> Vec<LiveSession> {
        let Ok(map) = self.sessions.lock() else {
            return Vec::new();
        };
        map.iter()
            .filter(|(_, s)| s.profile_id.as_deref() == profile)
            .map(|(id, s)| LiveSession {
                id: id.clone(),
                cwd: s.cwd.clone(),
                name: s.name.clone(),
            })
            .collect()
    }

    /// The session (id, profile) whose session-tools key this is.
    pub fn session_for_key(&self, key: &str) -> Option<(String, Option<String>)> {
        if key.is_empty() {
            return None;
        }
        let map = self.sessions.lock().ok()?;
        map.iter()
            .find(|(_, s)| s.mcp_key == key)
            .map(|(id, s)| (id.clone(), s.profile_id.clone()))
    }

    pub fn kill_all(&self) {
        if let Ok(mut map) = self.sessions.lock() {
            for (_, mut session) in map.drain() {
                let _ = session.child.kill();
            }
        }
    }
}

#[derive(Clone, Serialize)]
struct ChatEvents {
    id: String,
    events: Vec<Value>,
}

#[derive(Clone, Serialize)]
struct ChatExit {
    id: String,
    /// The messages that it didn't take in any more, and older ones.
    unsent: Vec<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSnapshot {
    init: Option<Arc<RawValue>>,
    events: Vec<Arc<RawValue>>,
    busy: bool,
}

struct SpawnOptions<'a> {
    resume: Option<&'a str>,
    session_id: Option<&'a str>,
    name: Option<&'a str>,
    worktree: bool,
    model: Option<&'a str>,
    yolo: bool,
    mcp_config: Option<&'a str>,
    permission_mode: Option<&'a str>,
    add_dirs: &'a [String],
}

/// The permission modes the chat view offers; claude doesn't restore a
/// session's mode on resume, so Mandor saves it and passes it back.
const PERMISSION_MODES: [&str; 4] = ["default", "acceptEdits", "plan", "auto"];

fn offered_mode(mode: &str) -> Option<&str> {
    PERMISSION_MODES.contains(&mode).then_some(mode)
}

fn build_args<'a>(o: &SpawnOptions<'a>) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--prompt-suggestions",
        "--replay-user-messages",
        "--permission-prompt-tool",
        "stdio",
        // Interactive claude turns Claude in Chrome on by default; -p only
        // registers it when asked.
        "--chrome",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let mut push = |flag: &str, value: &str| {
        args.push(flag.to_string());
        args.push(value.to_string());
    };
    if let Some(config) = o.mcp_config {
        push("--mcp-config", config);
    }
    let nonblank = |v: Option<&'a str>| v.map(str::trim).filter(|v| !v.is_empty());
    if let Some(m) = nonblank(o.model) {
        push("--model", m);
    }
    match nonblank(o.resume) {
        Some(id) => push("--resume", id),
        None => {
            if let Some(id) = nonblank(o.session_id) {
                push("--session-id", id);
            }
            if let Some(n) = nonblank(o.name) {
                push("-n", n);
            }
            if o.worktree {
                args.push("-w".to_string());
                if let Some(slug) = o.name.map(crate::pty::slugify).filter(|s| !s.is_empty()) {
                    args.push(slug);
                }
            }
        }
    }
    if o.yolo {
        args.push("--dangerously-skip-permissions".to_string());
    } else if let Some(mode) = o.permission_mode.and_then(offered_mode) {
        args.push("--permission-mode".to_string());
        args.push(mode.to_string());
    }
    for dir in o.add_dirs {
        args.push("--add-dir".to_string());
        args.push(dir.clone());
    }
    args
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn truncate_str(s: &mut String, cap: usize) {
    if s.len() > cap {
        let mut end = cap;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        let dropped = s.len() - end;
        s.truncate(end);
        s.push_str(&format!("\n... ({dropped} more bytes)"));
    }
}

/// A stream_event carries a few characters of text in ~300 bytes of ids no
/// client reads. Keep the inner event and, for a subagent's, its parent; drop
/// token counts and thinking signatures, as for whole messages.
fn slim_stream_event(mut ev: Value) -> Value {
    let Some(obj) = ev.as_object_mut() else {
        return ev;
    };
    obj.retain(|k, v| k == "type" || k == "event" || (k == "parent_tool_use_id" && !v.is_null()));
    if let Some(e) = obj.get_mut("event").and_then(Value::as_object_mut) {
        e.remove("usage");
        if let Some(m) = e.get_mut("message").and_then(Value::as_object_mut) {
            m.remove("usage");
        }
        if let Some(d) = e.get_mut("delta").and_then(Value::as_object_mut) {
            d.remove("signature");
        }
    }
    ev
}

/// Shrink an event for the UI: drop the duplicate structured tool result and
/// cap tool_result text.
fn trim_event(mut ev: Value) -> Value {
    if ev.get("type").and_then(Value::as_str) == Some("stream_event") {
        return slim_stream_event(ev);
    }
    if let Some(obj) = ev.as_object_mut() {
        obj.remove("tool_use_result");
        obj.remove("toolUseResult");
    }
    // A get_context_usage response carries a large grid for /context's chart;
    // only the totals are shown.
    if let Some(usage) = ev.pointer_mut("/response/response") {
        if usage.get("gridRows").is_some() {
            let keep = |k: &str| usage.get(k).cloned().unwrap_or(Value::Null);
            *usage = json!({"contextUsage": {
                "totalTokens": keep("totalTokens"),
                "maxTokens": keep("maxTokens"),
                "percentage": keep("percentage"),
            }});
        }
        // An mcp_status response carries each server's config (URLs, headers)
        // and tool list; the panel shows only the status of each.
        if let Some(servers) = usage.get_mut("mcpServers").and_then(Value::as_array_mut) {
            for server in servers.iter_mut() {
                let keep = |k: &str| server.get(k).cloned().unwrap_or(Value::Null);
                let tools = server
                    .get("tools")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                *server = json!({
                    "name": keep("name"),
                    "status": keep("status"),
                    "error": keep("error"),
                    "scope": keep("scope"),
                    "toolCount": tools,
                });
            }
        }
    }
    // Token counts and thinking signatures are for the API, not for display.
    if let Some(msg) = ev.pointer_mut("/message").and_then(Value::as_object_mut) {
        msg.remove("usage");
    }
    let blocks = ev
        .pointer_mut("/message/content")
        .and_then(Value::as_array_mut);
    for block in blocks.into_iter().flatten() {
        let kind = block.get("type").and_then(Value::as_str);
        let opaque = match kind {
            Some("image") => "source",
            Some("thinking") => "signature",
            Some("redacted_thinking") => "data",
            _ => "",
        };
        if !opaque.is_empty() {
            if let Some(b) = block.as_object_mut() {
                b.remove(opaque);
            }
            continue;
        }
        if kind != Some("tool_result") {
            continue;
        }
        match block.get_mut("content") {
            Some(Value::String(s)) => truncate_str(s, TOOL_RESULT_CAP),
            Some(Value::Array(parts)) => {
                for part in parts {
                    if let Some(Value::String(s)) = part.get_mut("text") {
                        truncate_str(s, TOOL_RESULT_CAP);
                    }
                    // Inline images would bloat every snapshot; clients fetch
                    // one when shown, with `chat_image`.
                    if part.get("type").and_then(Value::as_str) == Some("image") {
                        *part = json!({"type": "image"});
                    }
                }
            }
            _ => {}
        }
    }
    ev
}

/// Leaves out of claude's own messages what no client reads, as thousands of them are sent when a
/// session is opened. Only once Mandor itself has read them. `init` is what clients got already.
fn slim_logged_event(ev: &mut Value, init: Option<&RawValue>) {
    let in_agent = ev.get("parent_tool_use_id").is_some_and(|p| !p.is_null());
    let Some(obj) = ev.as_object_mut() else {
        return;
    };
    let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
    let subtype = obj.get("subtype").and_then(Value::as_str);
    let plain = |v: &Value| !v.is_object() && !v.is_array();
    match (kind, subtype) {
        // Over 10 KB with every turn, nearly all of it lists of what claude could use.
        ("system", Some("init")) => {
            let known = init.is_some_and(|init| init.get().contains(r#""commands":[{"#));
            obj.retain(|k, v| plain(v) || k == "mcp_servers" || (k == "slash_commands" && !known));
        }
        // The reply is in the log already.
        ("result", _) => {
            let well = went_well(ev);
            let obj = ev.as_object_mut().unwrap();
            obj.retain(|k, v| plain(v) && !(well && k == "result"));
        }
        ("user" | "assistant", _) => {
            obj.remove("request_id");
            // `at` says it.
            obj.remove("timestamp");
            slim_message(ev, in_agent);
        }
        _ => return,
    }
    if let Some(obj) = ev.as_object_mut() {
        obj.retain(|k, v| !v.is_null() && k != "session_id" && k != "uuid");
    }
}

fn slim_message(ev: &mut Value, in_agent: bool) {
    let is = |flag: &str| ev.get(flag) == Some(&Value::Bool(true));
    // claude tells itself these, such as a whole skill.
    let hidden = is("isMeta") || (is("isSynthetic") && !is("isReplay"));
    let Some(obj) = ev.get_mut("message").and_then(Value::as_object_mut) else {
        return;
    };
    if hidden {
        obj.insert("content".into(), json!(""));
    }
    obj.retain(|k, _| matches!(k.as_str(), "id" | "role" | "content"));
    let blocks = obj.get_mut("content").and_then(Value::as_array_mut);
    for block in blocks.into_iter().flatten().filter(|_| in_agent) {
        // Clients show the steps of an agent, not what came of each, nor its thoughts.
        let unread = match block.get("type").and_then(Value::as_str) {
            Some("tool_result") => "content",
            Some("thinking") => "thinking",
            _ => continue,
        };
        if let Some(block) = block.as_object_mut() {
            block.remove(unread);
        }
    }
}

/// A message another claude session sent with claude's own SendMessage tool, as
/// the `mandor_peer` event the chat view draws. claude marks it as its own text:
/// a user entry when it starts a turn, a `queued_command` attachment in the
/// transcript when it arrives during one.
fn peer_event(ev: &Value) -> Option<Value> {
    // The `result` of a turn such a message started names the sender too.
    let origin = match str_at(ev, "/type") {
        "user" => ev.get("origin")?,
        "attachment" => ev.pointer("/attachment/origin")?,
        _ => return None,
    };
    // Subagents report back the same way, but from a bare agent id instead of
    // a session address (`uds:…`, `bridge:…`).
    if str_at(origin, "/kind") != "peer" || !str_at(origin, "/from").contains(':') {
        return None;
    }
    let text = origin.get("body")?.as_str()?;
    let from = match str_at(origin, "/name") {
        "" => "another session",
        name => name,
    };
    let mut peer = json!({"type": "mandor_peer", "from": from, "text": text});
    if let Some(ts) = ev.get("timestamp").filter(|t| t.is_string()) {
        peer["timestamp"] = ts.clone();
    }
    Some(peer)
}

/// Conversation entries (user/assistant) of a transcript, read up to `until`
/// bytes and capped to the newest `HISTORY_CAP`, or fewer that leave room for
/// the log of a running session.
fn read_history(path: &Path, until: Option<u64>) -> Vec<Value> {
    let mut out = VecDeque::new();
    let mut room = OPENED_BYTES - until.map_or(0, |_| LOG_BYTES);
    lines_back(path, until.unwrap_or(u64::MAX), |line| {
        if let Some(entry) = history_entry(line) {
            let size = counted(entry.to_string().len());
            if size > room && !out.is_empty() {
                return ControlFlow::Break(());
            }
            room = room.saturating_sub(size);
            out.push_front(entry);
        }
        if out.len() == HISTORY_CAP {
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    });
    out.into()
}

/// What the chat view shows of a transcript's line, if anything.
fn history_entry(line: &[u8]) -> Option<Value> {
    let entry = serde_json::from_slice::<Value>(line).ok()?;
    if entry.get("isSidechain").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    if let Some(peer) = peer_event(&entry) {
        return Some(peer);
    }
    let kind = entry.get("type").and_then(Value::as_str);
    if !matches!(kind, Some("user") | Some("assistant")) {
        return None;
    }
    let mut slim = json!({ "type": kind, "message": entry.get("message") });
    if let Some(ts) = entry.get("timestamp").filter(|t| t.is_string()) {
        slim["timestamp"] = ts.clone();
    }
    for flag in ["isMeta", "isCompactSummary"] {
        if entry.get(flag).and_then(Value::as_bool) == Some(true) {
            slim[flag] = json!(true);
        }
    }
    slim_message(&mut slim, false);
    Some(trim_event(slim))
}

/// `last_reply` of a transcript's first `until` bytes.
fn transcript_last_reply(path: &Path, until: u64) -> Option<String> {
    let mut reply = None;
    lines_back(path, until, |line| {
        reply = reply_in(line);
        match reply {
            Some(_) => ControlFlow::Break(()),
            None => ControlFlow::Continue(()),
        }
    });
    reply
}

fn reply_in(line: &[u8]) -> Option<String> {
    memmem::find(line, br#""type":"assistant""#)?;
    let entry = serde_json::from_slice::<Value>(line).ok()?;
    if entry.get("type")? != "assistant"
        || entry.get("isSidechain").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    last_reply([json!({"type": "assistant", "message": entry.get("message")})].iter())
}

fn write_line(stdin: &mut ChildStdin, msg: &Value) -> Result<(), String> {
    let mut line = msg.to_string();
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .and_then(|_| stdin.flush())
        .map_err(|e| e.to_string())
}

fn write_to(stdin: &Mutex<ChildStdin>, msg: &Value) -> Result<(), String> {
    let mut stdin = stdin.lock().map_err(|e| e.to_string())?;
    write_line(&mut stdin, msg)
}

/// Record an event Mandor itself produced (a sent message, an answered prompt)
/// in the log and broadcast it, so every client renders it the same way.
fn publish_local(app: &App, id: &str, shared: &Arc<Mutex<Shared>>, mut ev: Value) {
    if let Ok(mut sh) = shared.lock() {
        push_log(&mut sh, &mut ev);
        sh.last_active = Some(Instant::now());
        settle_batch(&mut sh, false);
    }
    app.emit(
        "chat-event",
        ChatEvents {
            id: id.to_string(),
            events: vec![ev],
        },
    );
}

/// claude's report of everything it has running in the background.
fn is_task_list(ev: &Value) -> bool {
    ev.get("subtype").and_then(Value::as_str) == Some("background_tasks_changed")
}

fn push_log(sh: &mut Shared, ev: &mut Value) {
    sh.seq += 1;
    if let Some(obj) = ev.as_object_mut() {
        obj.insert("seq".to_string(), json!(sh.seq));
        obj.entry("at").or_insert_with(|| json!(now_ms()));
    }
    trim_settings_reply(sh, ev);
    if let Ok(raw) = to_raw_value(ev) {
        let raw: Arc<RawValue> = raw.into();
        if is_task_list(ev) {
            sh.tasks_event = Some((sh.seq, raw.clone()));
        }
        sh.log_bytes += counted(raw.get().len());
        sh.log.push_back(raw);
    }
    while sh.log.len() > LOG_CAP || (sh.log_bytes > LOG_BYTES && sh.log.len() > 1) {
        drop_oldest(sh);
    }
}

fn counted(bytes: usize) -> usize {
    bytes.min(EVENT_BYTES)
}

fn drop_oldest(sh: &mut Shared) {
    let seq = sh.seq + 1 - sh.log.len() as u64;
    if let Some(raw) = sh.log.pop_front() {
        sh.log_bytes -= counted(raw.get().len());
        keep_state(sh, seq, &raw);
    }
}

/// What the events that `keep_state` looks at contain.
const STATE_EVENTS: [&str; 8] = [
    r#""subtype":"can_use_tool""#,
    r#""type":"control_cancel_request""#,
    r#""type":"control_response""#,
    r#""type":"mandor_delivered""#,
    r#""type":"mandor_peer""#,
    r#""type":"mandor_resolved""#,
    r#""type":"mandor_user""#,
    r#""type":"system""#,
];

/// Keeps a dropped event while it says how things are: open questions, messages that wait, and
/// the newest of the message that was sent, the mode, model, servers and context. The log may go
/// on with less than a turn.
fn keep_state(sh: &mut Shared, seq: u64, raw: &Arc<RawValue>) {
    let Some(ev) = parse_matching([raw].into_iter(), &STATE_EVENTS).pop() else {
        return;
    };
    let of = |what: &str, id: &Value| format!("{what} {id}");
    let request = &ev["request_id"];
    let mut keep = |key: String| drop(sh.kept.insert(key, (seq, raw.clone())));
    match str_at(&ev, "/type") {
        "control_request" => keep(of("ask", request)),
        "control_cancel_request" | "mandor_resolved" => {
            sh.kept.remove(&of("ask", request));
        }
        "mandor_user" if !ev["queued"].is_null() => keep(of("queued", &ev["queued"])),
        "mandor_user" | "mandor_peer" => keep("said".into()),
        "mandor_delivered" => {
            for id in ev["ids"].as_array().into_iter().flatten() {
                sh.kept.remove(&of("queued", id));
            }
        }
        "system" => match str_at(&ev, "/subtype") {
            "init" => keep("init".into()),
            "status" => {
                if ev["permissionMode"].is_string() {
                    keep("mode".into());
                }
                keep("status".into());
            }
            _ => {}
        },
        "control_response" => {
            let reply = &ev["response"]["response"];
            for part in ["applied", "contextUsage", "mcpServers"] {
                if !reply[part].is_null() {
                    keep(part.into());
                }
            }
            if reply["cancelled"] == true {
                let uuid = str_at(reply, "/message_uuid");
                sh.kept.retain(|key, (_, ev)| {
                    !key.starts_with("queued ") || uuid.is_empty() || !ev.get().contains(uuid)
                });
            }
        }
        _ => {}
    }
}

/// A get_settings reply carries every settings source and the merged result
/// (tens of KB); clients read only `applied`, so only that is sent and logged.
fn trim_settings_reply(sh: &mut Shared, ev: &mut Value) {
    if ev.get("type").and_then(Value::as_str) != Some("control_response") {
        return;
    }
    let Some(rid) = ev.pointer("/response/request_id").and_then(Value::as_str) else {
        return;
    };
    if !sh.settings_requests.remove(rid) {
        return;
    }
    if let Some(reply) = ev
        .pointer_mut("/response/response")
        .and_then(Value::as_object_mut)
    {
        reply.retain(|k, _| k == "applied");
    }
}

/// Takes the requests to message another session out of `events`, and returns claude's answers:
/// yes. `allowed` is asked only when there is one.
fn answer_messages(events: &mut Vec<Value>, allowed: impl FnOnce() -> bool) -> Vec<Value> {
    let is_one = |ev: &Value| {
        let at = |path| ev.pointer(path).and_then(Value::as_str);
        at("/type") == Some("control_request")
            && at("/request/subtype") == Some("can_use_tool")
            && at("/request/tool_name") == Some("mcp__mandor__send_message")
            && at("/request_id").is_some()
    };
    if !events.iter().any(is_one) || !allowed() {
        return Vec::new();
    }
    let asked = events.extract_if(.., |ev| is_one(ev));
    let yes = |ev: Value| {
        let response = json!({"behavior": "allow", "updatedInput": ev["request"]["input"]});
        permission_reply(&ev["request_id"], &response)
    };
    asked.map(yes).collect()
}

fn permission_reply(request_id: &Value, response: &Value) -> Value {
    json!({"type": "control_response", "response": {
        "subtype": "success", "request_id": request_id, "response": response}})
}

/// A finished turn or a permission prompt is what the terminal bell marks.
fn needs_you(ev: &Value) -> bool {
    match ev.get("type").and_then(Value::as_str) {
        Some("result") => true,
        Some("control_request") => {
            ev.pointer("/request/subtype").and_then(Value::as_str) == Some("can_use_tool")
        }
        _ => false,
    }
}

fn went_well(result: &Value) -> bool {
    result.get("is_error").and_then(Value::as_bool) != Some(true)
        && result.get("subtype").and_then(Value::as_str) == Some("success")
}

/// What a notification says when a turn ends with `result`; None when the user
/// stopped it or a permission prompt is still open (they were told about that).
fn turn_done(sh: &mut Shared, result: &Value) -> Option<String> {
    if std::mem::take(&mut sh.interrupted) || !sh.asked().is_empty() {
        return None;
    }
    // claude says in the reply which limit it was and when it resets.
    if !went_well(result) && !crate::limits::ended_by_limit(result) {
        return Some("Stopped with an error".into());
    }
    let reply = result
        .get("result")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| last_logged_reply(&sh.log))
        .unwrap_or_default();
    let line = reply.lines().map(str::trim).find(|l| !l.is_empty());
    Some(line.map_or_else(|| "Finished".into(), |l| clip(l, DONE_TEXT_MAX)))
}

const DONE_TEXT_MAX: usize = 140;

pub(crate) fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
    }
}

/// What a notification says when `ev` asks the user something: a question,
/// a plan to review or a permission. None for anything else.
fn question_text(ev: &Value) -> Option<String> {
    if ev.get("type").and_then(Value::as_str) != Some("control_request")
        || ev.pointer("/request/subtype").and_then(Value::as_str) != Some("can_use_tool")
    {
        return None;
    }
    let tool = ev
        .pointer("/request/tool_name")
        .and_then(Value::as_str)
        .unwrap_or("");
    Some(match tool {
        "AskUserQuestion" => ev
            .pointer("/request/input/questions/0/question")
            .and_then(Value::as_str)
            .filter(|q| !q.is_empty())
            .unwrap_or("Claude has a question")
            .to_string(),
        "ExitPlanMode" => "Plan ready for review".into(),
        _ => format!("Needs permission to use {tool}"),
    })
}

/// Status after a batch of events: a turn end or permission prompt needs attention, anything else
/// mid-turn means it is working again.
fn settle_batch(sh: &mut Shared, needs_you: bool) {
    if needs_you {
        sh.attention = true;
        sh.waiting = sh.busy;
    } else if sh.busy {
        sh.attention = false;
        sh.waiting = false;
    }
}

impl SessionRuntime for Shared {
    fn status(&mut self, _now: Instant) -> Status {
        if self.attention {
            Status::NeedsAttention
        } else if self.busy && !self.waiting {
            Status::Working
        } else {
            Status::Idle
        }
    }

    fn title(&self) -> Option<String> {
        None
    }

    fn text(&mut self, lines: usize) -> String {
        log_text(parse_matching(self.log.iter(), &[""]).iter(), lines)
    }

    fn ack_attention(&mut self, _now: Instant) {
        self.attention = false;
    }

    fn waiting(&mut self) -> bool {
        self.waiting
    }

    fn unanswered(&mut self) -> bool {
        !self.asked().is_empty()
    }

    fn background_tasks(&self) -> usize {
        self.background_tasks
    }
}

fn str_at<'a>(v: &'a Value, pointer: &str) -> &'a str {
    v.pointer(pointer).and_then(Value::as_str).unwrap_or("")
}

/// The argument a tool card shows.
fn tool_arg(input: &Value) -> &str {
    const KEYS: [&str; 10] = [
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
    ];
    KEYS.iter()
        .find_map(|k| input.get(*k).and_then(Value::as_str))
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("")
}

fn tool_line(name: &str, input: &Value) -> String {
    format!("[{name}] {}", tool_arg(input))
        .trim_end()
        .to_string()
}

/// One logged event as plain text, close to what the chat view shows.
fn event_text(ev: &Value) -> Option<String> {
    let text = match ev.get("type").and_then(Value::as_str)? {
        "mandor_user" => {
            let images = ev
                .get("images")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let mut parts = vec!["[image]"; images];
            parts.push(str_at(ev, "/text"));
            format!("> {}", parts.join(" ").trim_end())
        }
        "mandor_peer" => format!(
            "> Message from {}:\n{}",
            str_at(ev, "/from"),
            str_at(ev, "/text")
        ),
        "mandor_bash" => format!("> ! {}", str_at(ev, "/command")),
        "mandor_bash_output" => [str_at(ev, "/stdout"), str_at(ev, "/stderr")]
            .iter()
            .map(|s| s.trim_matches('\n'))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        "assistant" => {
            if ev.get("parent_tool_use_id").is_some_and(|p| !p.is_null()) {
                return None;
            }
            ev.pointer("/message/content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|b| match b.get("type").and_then(Value::as_str)? {
                    "text" => Some(str_at(b, "/text").trim().to_string()),
                    "tool_use" => Some(tool_line(str_at(b, "/name"), &b["input"])),
                    _ => None,
                })
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n")
        }
        "result" => {
            let failed = ev.get("is_error").and_then(Value::as_bool) == Some(true)
                || ev.get("subtype").and_then(Value::as_str) != Some("success");
            if !failed {
                return None;
            }
            let why = ev
                .get("result")
                .and_then(Value::as_str)
                .or_else(|| ev.get("subtype").and_then(Value::as_str))
                .unwrap_or("the turn failed");
            format!("Error: {why}")
        }
        "control_request" if needs_you(ev) => format!(
            "Permission request: {}",
            tool_line(str_at(ev, "/request/tool_name"), &ev["request"]["input"])
        ),
        "control_cancel_request" => "Cancelled".to_string(),
        "mandor_resolved" => match str_at(ev, "/behavior") {
            "allow" => "Allowed".to_string(),
            _ => "Denied".to_string(),
        },
        "conversation_reset" => "Conversation cleared".to_string(),
        "mandor_stderr" => str_at(ev, "/text").to_string(),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

/// The logged events whose JSON contains any of `needles`, parsed. The text
/// check is far cheaper than the parse, so callers name what their events hold.
fn parse_matching<'a>(
    log: impl Iterator<Item = &'a Arc<RawValue>>,
    needles: &[&str],
) -> Vec<Value> {
    log.filter(|raw| needles.iter().any(|n| raw.get().contains(n)))
        .filter_map(|raw| serde_json::from_str(raw.get()).ok())
        .collect()
}

/// The last `lines` lines of a chat's event log as plain text.
fn log_text<'a>(log: impl Iterator<Item = &'a Value>, lines: usize) -> String {
    let all = log.filter_map(event_text).collect::<Vec<_>>().join("\n\n");
    let all: Vec<&str> = all.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// Apply one claude event to the shared state; returns whether to keep it in
/// the log (partial deltas are only streamed).
/// claude's copy of a message read from stdin (`--replay-user-messages`),
/// sent the moment it takes the message in.
fn is_echo(ev: &Value) -> bool {
    ev.get("type").and_then(Value::as_str) == Some("user")
        && ev.get("isReplay").and_then(Value::as_bool) == Some(true)
        && ev.get("parent_tool_use_id").is_none_or(Value::is_null)
}

/// Which queued message an echo names. Its text can be that of several, taken in as one.
fn echoed(sh: &Shared, ev: &Value) -> Option<usize> {
    let uuid = ev.get("uuid")?.as_str().filter(|_| is_echo(ev))?;
    sh.queued.iter().position(|(_, _, u)| u == uuid)
}

/// Drops the queued messages claude has now taken in, returning the
/// `mandor_delivered` event that tells clients which ones.
fn take_delivered(sh: &mut Shared, ev: &Value) -> Option<Value> {
    if sh.turn_uuid.is_some() && ev.get("uuid").and_then(Value::as_str) == sh.turn_uuid.as_deref() {
        return None;
    }
    let before = uuids(sh);
    let ids: Vec<u64> = if let Some(i) = echoed(sh, ev) {
        sh.queued
            .remove(i)
            .map(|(id, _, _)| id)
            .into_iter()
            .collect()
    } else if is_echo(ev) {
        let text = match ev.pointer("/message/content") {
            Some(Value::String(s)) => s.as_str(),
            Some(Value::Array(blocks)) => blocks
                .iter()
                .rev()
                .find(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .and_then(|b| b.get("text")?.as_str())
                .unwrap_or(""),
            _ => "",
        };
        let n = sh.queued.iter().position(|(_, t, _)| t == text)? + 1;
        sh.queued.drain(..n).map(|(id, _, _)| id).collect()
    } else if ev.get("type").and_then(Value::as_str) == Some("system")
        && ev.get("subtype").and_then(Value::as_str) == Some("init")
    {
        // An older claude echoes no slash command; a queued one runs as this turn.
        let commands = sh.queued.iter().take_while(|(_, t, _)| t.starts_with('/'));
        let n = commands.count();
        sh.queued.drain(..n).map(|(id, _, _)| id).collect()
    } else {
        return None;
    };
    prune_waiting(sh, before);
    (!ids.is_empty()).then(|| json!({"type": "mandor_delivered", "ids": ids}))
}

/// Drops a queued message claude confirms it withdrew (`cancel_async_message`).
fn forget_withdrawn(sh: &mut Shared, ev: &Value) {
    if ev.get("type").and_then(Value::as_str) != Some("control_response")
        || ev.pointer("/response/response/cancelled") != Some(&Value::Bool(true))
    {
        return;
    }
    if let Some(uuid) = ev
        .pointer("/response/response/message_uuid")
        .and_then(Value::as_str)
    {
        let before = uuids(sh);
        sh.queued.retain(|(_, _, u)| u != uuid);
        prune_waiting(sh, before);
    }
}

fn uuids(sh: &Shared) -> Vec<String> {
    sh.queued.iter().map(|(_, _, uuid)| uuid.clone()).collect()
}

/// Forgets what was kept of the messages that were in the queue `before` and no longer are.
fn prune_waiting(sh: &mut Shared, before: Vec<String>) {
    for uuid in before {
        if !sh.queued.iter().any(|(_, _, u)| *u == uuid) {
            sh.queued_images.remove(&uuid);
            crate::unsent::drop_one(sh.unsent_folder.as_deref(), &uuid);
        }
    }
}

/// Keeps the waiting messages that a full disk, say, didn't let be kept before.
fn keep_waiting(sh: &mut Shared, transcript_from: u64) {
    for (_, text, uuid) in &sh.queued {
        if !crate::unsent::is_kept(sh.unsent_folder.as_deref(), uuid) {
            let images = sh.queued_images.remove(uuid).unwrap_or_default();
            let message = Message::new(uuid.clone(), text.clone(), images, transcript_from);
            crate::unsent::keep(sh.unsent_folder.as_deref(), &message);
        }
    }
}

/// A random version 4 UUID, the form claude takes as a message's `uuid`.
pub(crate) fn new_uuid() -> String {
    let k = crate::mcp::new_key();
    let variant = ["8", "9", "a", "b"][usize::from_str_radix(&k[16..17], 16).unwrap_or(0) & 3];
    format!(
        "{}-{}-4{}-{variant}{}-{}",
        &k[..8],
        &k[8..12],
        &k[13..16],
        &k[17..20],
        &k[20..32]
    )
}

/// The permission mode an event says the session is in now: claude's own
/// report (on start, or as it changes, like leaving plan mode), or its
/// acceptance of a mode a client set.
fn mode_change(sh: &mut Shared, ev: &Value) -> Option<String> {
    let mode = match ev.get("type").and_then(Value::as_str) {
        Some("system") => match ev.get("subtype").and_then(Value::as_str) {
            Some("init" | "status") => ev.get("permissionMode").and_then(Value::as_str)?,
            _ => return None,
        },
        Some("control_response") => {
            let rid = ev.pointer("/response/request_id").and_then(Value::as_str)?;
            let asked = sh.mode_requests.remove(rid)?;
            let ok = ev.pointer("/response/subtype").and_then(Value::as_str) == Some("success");
            return ok
                .then(|| offered_mode(&asked).map(str::to_string))
                .flatten();
        }
        _ => return None,
    };
    offered_mode(mode).map(str::to_string)
}

fn mcp_status_request() -> Value {
    let request_id = format!("mandor_{}", &crate::mcp::new_key()[..12]);
    json!({"type": "control_request", "request_id": request_id,
           "request": {"subtype": "mcp_status"}})
}

/// Reconnect requests for servers an init or mcp_status reports as needing a
/// login, once each per process. A chat session can come up that way while
/// the saved login still works (seen when several resume at once), and a
/// reconnect then connects it. claude.ai connectors sign in on claude.ai.
fn mcp_retries(sh: &mut Shared, ev: &Value) -> Vec<Value> {
    let servers = match ev.get("type").and_then(Value::as_str) {
        Some("system") if ev.get("subtype").and_then(Value::as_str) == Some("init") => {
            ev.get("mcp_servers")
        }
        Some("control_response") => ev.pointer("/response/response/mcpServers"),
        _ => None,
    };
    let Some(servers) = servers.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut requests = Vec::new();
    for s in servers {
        let Some(name) = s.get("name").and_then(Value::as_str) else {
            continue;
        };
        if s.get("status").and_then(Value::as_str) != Some("needs-auth")
            || name.starts_with("claude.ai ")
            || s.get("scope").and_then(Value::as_str) == Some("claudeai")
            || !sh.mcp_retried.insert(name.to_string())
        {
            continue;
        }
        let request_id = format!("mandor_retry_{}", &crate::mcp::new_key()[..12]);
        sh.mcp_retry_requests.insert(request_id.clone());
        requests.push(json!({"type": "control_request", "request_id": request_id,
            "request": {"subtype": "mcp_reconnect", "serverName": name}}));
    }
    requests
}

/// Whether an event answers one of mcp_retries' requests.
fn mcp_retry_reply(sh: &mut Shared, ev: &Value) -> bool {
    ev.get("type").and_then(Value::as_str) == Some("control_response")
        && ev
            .pointer("/response/request_id")
            .and_then(Value::as_str)
            .is_some_and(|id| sh.mcp_retry_requests.remove(id))
}

/// The mode saved with a session, if any.
/// What a session's record keeps under `key`.
fn saved(app: &App, profile: Option<&str>, id: &str, key: &str) -> Option<Value> {
    let store = crate::store::read(app.state(), profile.unwrap_or(""));
    let records = store.get("sessions")?.as_array()?;
    let own = |r: &&Value| r.get("id").and_then(Value::as_str) == Some(id);
    records.iter().find(own)?.get(key).cloned()
}

fn saved_mode(app: &App, profile: Option<&str>, id: &str) -> Option<String> {
    let mode = saved(app, profile, id, "permissionMode")?;
    mode.as_str().map(str::to_string)
}

/// In a record: the folders besides its own that the user let the session work in.
const ADDED_DIRS: &str = "addedDirs";

fn added_dirs(list: Option<&Value>) -> Vec<String> {
    let list = list.and_then(Value::as_array).into_iter().flatten();
    list.filter_map(|d| d.as_str().map(str::to_string))
        .collect()
}

/// `/add-dir`, which claude has only in a terminal: lets the session work in one more folder, from
/// now on and whenever it starts again. Returns the folder's full path.
pub async fn session_add_dir(
    app: App,
    profile: Option<String>,
    id: String,
    path: String,
) -> Result<String, String> {
    crate::session_tools::blocking(move || {
        let cwd = saved(&app, profile.as_deref(), &id, "cwd").ok_or("that session isn't saved")?;
        let state: &ChatState = app.state();
        let cwd = state.folder(&id).or(cwd.as_str().map(str::to_string));
        let dir = folder_at(Path::new(&cwd.unwrap_or_default()), &path)?;
        let dirs = crate::store::update(&app, profile.as_deref().unwrap_or(""), |view| {
            let record = view.sessions.iter_mut().find(|r| r.id == id);
            let record = record.ok_or("that session isn't saved")?;
            let mut dirs = added_dirs(record.extra.get(ADDED_DIRS));
            if !dirs.contains(&dir) {
                dirs.push(dir.clone());
            }
            record.extra.insert(ADDED_DIRS.into(), json!(dirs));
            Ok(dirs)
        })?;
        if state.is_running(&id) {
            let settings = json!({ "permissions": { "additionalDirectories": dirs } });
            let request = json!({ "subtype": "apply_flag_settings", "settings": settings });
            chat_control_now(state, &id, request)?;
        }
        Ok(dir)
    })
    .await
}

/// The folder that `typed` names, from `cwd`.
fn folder_at(cwd: &Path, typed: &str) -> Result<String, String> {
    let typed = typed.trim();
    let quoted = |q: char| typed.strip_prefix(q)?.strip_suffix(q);
    let typed = quoted('"').or_else(|| quoted('\'')).unwrap_or(typed);
    if typed.is_empty() {
        return Err("which folder?".into());
    }
    let home = std::env::home_dir().unwrap_or_default();
    let path = cwd.join(crate::webserver::from_home(typed, home));
    let real = path.canonicalize().map_err(|e| format!("{typed}: {e}"))?;
    if !real.is_dir() {
        return Err(format!("{typed} is not a folder"));
    }
    // A link stays one: claude would still ask for what is reached through it.
    let climbs = path.components().any(|c| c == Component::ParentDir);
    let path: PathBuf = if climbs {
        real
    } else {
        path.components().collect()
    };
    Ok(path.to_string_lossy().into_owned())
}

/// Saves a session's mode with its record when it changed. "default" is saved
/// too: without it a resumed session takes the user's defaultMode instead.
/// A session without a record (incognito) keeps none.
fn remember_mode(app: &App, profile: Option<&str>, id: &str, mode: &str) {
    let _ = crate::store::update(app, profile.unwrap_or(""), |view| {
        let record = view
            .sessions
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or("no record")?;
        let saved = record.extra.get("permissionMode").and_then(Value::as_str);
        if saved == Some(mode) {
            return Err("unchanged".to_string());
        }
        record
            .extra
            .insert("permissionMode".into(), Value::String(mode.to_string()));
        Ok(())
    });
}

fn observe(sh: &mut Shared, ev: &Value) -> bool {
    let kind = ev.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "stream_event" => return false,
        "control_response" => {
            let rid = ev.pointer("/response/request_id").and_then(Value::as_str);
            if rid == Some(INIT_REQUEST_ID) {
                sh.init = ev
                    .pointer("/response/response")
                    .and_then(|init| to_raw_value(init).ok())
                    .map(Arc::from);
                return false;
            }
        }
        "result" => sh.busy = false,
        "rate_limit_event" => {
            sh.limit_resets_at = crate::limits::resets_at(ev);
            return false;
        }
        "tool_progress" => return false,
        "system" => match ev.get("subtype").and_then(Value::as_str) {
            Some("init") => {
                sh.busy = true;
                if let Some(cwd) = ev.get("cwd").and_then(Value::as_str) {
                    sh.cwd = Some(cwd.to_string());
                }
            }
            Some("background_tasks_changed") => {
                // Watchers and the like aren't activity.
                let shown = |t: &&Value| t.get("ambient") != Some(&Value::Bool(true));
                let tasks = ev.get("tasks").and_then(Value::as_array);
                let agent =
                    |t: &&Value| t["task_type"].as_str().is_some_and(|k| k.contains("agent"));
                sh.background_tasks = tasks.map_or(0, |t| t.iter().filter(shown).count());
                sh.agents = tasks.map_or(0, |t| t.iter().filter(shown).filter(agent).count());
            }
            // Live-only: nothing renders them from a snapshot.
            Some(
                "thinking_tokens" | "commands_changed" | "task_started" | "task_progress"
                | "task_updated" | "hook_started" | "hook_progress" | "hook_response",
            ) => return false,
            _ => {}
        },
        _ => {}
    }
    true
}

/// Blocking body of `open_chat`: scans transcripts and starts claude.
#[allow(clippy::too_many_arguments)]
pub fn open_chat(
    state: &ChatState,
    pty_state: &PtyState,
    app: App,
    id: String,
    cwd: String,
    resume: Option<String>,
    session_id: Option<String>,
    name: Option<String>,
    worktree: bool,
    model: Option<String>,
    profile_id: Option<String>,
    yolo: bool,
    prompt: Option<String>,
) -> Result<(), String> {
    if state
        .sessions
        .lock()
        .map_err(|e| e.to_string())?
        .contains_key(&id)
    {
        return Ok(());
    }
    if pty_state.is_running(&id) {
        return Err("this session is still running in terminal view".into());
    }
    let profile_id = profile_id.filter(|p| !p.is_empty());
    let config_dir = profile_id.as_deref().and_then(crate::pty::profile_dir);
    let (resume, session_id) =
        crate::sessions::resume_or_fresh(resume, session_id, profile_id.as_deref());
    let made_worktree = name
        .as_deref()
        .map(crate::pty::slugify)
        .filter(|slug| worktree && resume.is_none() && !slug.is_empty());
    let mcp_config = crate::mcp::mcp_config();
    let mcp_key = crate::mcp::new_key();
    let permission_mode = saved_mode(&app, profile_id.as_deref(), &id);
    let dirs = saved(&app, profile_id.as_deref(), &id, ADDED_DIRS);
    let args = build_args(&SpawnOptions {
        add_dirs: &added_dirs(dirs.as_ref()),
        resume: resume.as_deref(),
        session_id: session_id.as_deref(),
        name: name.as_deref(),
        worktree,
        model: model.as_deref(),
        yolo,
        mcp_config: mcp_config.as_deref(),
        permission_mode: permission_mode.as_deref(),
    });

    let transcript = crate::sessions::find_transcript(&id, profile_id.as_deref());
    let history_offset = transcript
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .unwrap_or(0);
    // claude reports its folder only with the first turn's init; until then a
    // resumed worktree session's `!` commands still belong in the worktree.
    let resumed_cwd = transcript.as_deref().and_then(crate::sessions::last_cwd);

    let mut cmd = Command::new(pty_state.claude_bin());
    cmd.args(&args)
        .current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for var in PARENT_SESSION_ENV {
        cmd.env_remove(var);
    }
    cmd.envs(crate::service::desktop_env());
    if mcp_config.is_some() {
        cmd.env(crate::mcp::KEY_ENV, &mcp_key);
    }
    if let Some(dir) = &config_dir {
        cmd.env("CLAUDE_CONFIG_DIR", dir);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("could not start claude: {e}"))?;
    let stdin = Arc::new(Mutex::new(child.stdin.take().ok_or("no stdin")?));
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let stderr = child.stderr.take().ok_or("no stderr")?;

    let (tx, rx) = mpsc::channel::<Value>();
    let err_tx = tx.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            let ev = serde_json::from_str::<Value>(&line)
                .unwrap_or_else(|_| json!({"type": "mandor_stderr", "text": line}));
            if tx.send(ev).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            let Ok(line) = line else { break };
            if err_tx
                .send(json!({"type": "mandor_stderr", "text": line}))
                .is_err()
            {
                break;
            }
        }
    });

    let shared = Arc::new(Mutex::new(Shared {
        last_active: Some(Instant::now()),
        cwd: resumed_cwd,
        unsent_folder: crate::unsent::folder(&id),
        ..Default::default()
    }));
    let batch_app = app.clone();
    let batch_id = id.clone();
    let batch_sessions = state.sessions.clone();
    let batch_shared = shared.clone();
    let batch_exited = state.exited.clone();
    let batch_profile = profile_id.clone();
    let batch_stdin = stdin.clone();
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut pending = vec![first];
            let deadline = Instant::now() + FLUSH_INTERVAL;
            let disconnected = loop {
                if pending.len() >= FLUSH_EVENTS {
                    break false;
                }
                let left = deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(left) {
                    Ok(ev) => pending.push(ev),
                    Err(mpsc::RecvTimeoutError::Timeout) => break false,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break true,
                }
            };
            // Before anything counts them as waiting for the user.
            let answers = answer_messages(&mut pending, || {
                let profile = batch_profile.as_deref().unwrap_or("");
                let store = crate::store::read(batch_app.state(), profile);
                crate::session_tools::Settings::from_store(&store).message_without_asking
            });
            for answer in answers {
                let _ = write_to(&batch_stdin, &answer);
            }
            let question = pending.iter().find_map(question_text);
            let of_limits = |ev: &&Value| ev["type"] == "rate_limit_event";
            if let Some(ev) = pending.iter().rfind(of_limits) {
                crate::limits::heard(&batch_app, batch_profile.as_deref(), ev);
            }
            let result = pending
                .iter()
                .rfind(|ev| ev.get("type").and_then(Value::as_str) == Some("result"))
                .cloned();
            let mut done = None;
            let mut limit = None;
            let mut mode = None;
            let mut retries = Vec::new();
            let mut refresh_mcp = false;
            let mut works = false;
            let mut stopped = false;
            let mut own_due = false;
            let mut events = Vec::with_capacity(pending.len());
            if let Ok(mut sh) = batch_shared.lock() {
                sh.last_active = Some(Instant::now());
                let needs_you = pending.iter().any(needs_you);
                for ev in pending {
                    if mcp_retry_reply(&mut sh, &ev) {
                        refresh_mcp = true;
                        continue;
                    }
                    retries.extend(mcp_retries(&mut sh, &ev));
                    if let Some(m) = mode_change(&mut sh, &ev) {
                        mode = Some(m);
                    }
                    let ev = trim_event(ev);
                    let ended_well = (ev["type"] == "result").then(|| went_well(&ev));
                    sh.compaction.heard(&ev, ended_well);
                    forget_withdrawn(&mut sh, &ev);
                    let delivered = take_delivered(&mut sh, &ev);
                    // The echo only says "taken in"; the message is already
                    // shown, unless another session sent it.
                    let shown = peer_event(&ev).or_else(|| (!is_echo(&ev)).then_some(ev));
                    for mut ev in shown.into_iter().chain(delivered) {
                        let logged = observe(&mut sh, &ev);
                        slim_logged_event(&mut ev, sh.init.as_deref());
                        if logged {
                            push_log(&mut sh, &mut ev);
                        }
                        events.push(ev);
                    }
                }
                own_due = sh.own_due().is_some();
                // The session goes on by itself, so its turn is no news yet.
                let goes_on = own_due || sh.compaction.goes_on();
                settle_batch(&mut sh, needs_you && (question.is_some() || !goes_on));
                works = sh.busy || sh.agents > 0 || own_due;
                if let Some(result) = &result {
                    stopped = sh.interrupted;
                    done = turn_done(&mut sh, result).filter(|_| question.is_none());
                    let resets_at = sh.limit_resets_at;
                    limit = resets_at.filter(|_| crate::limits::ended_by_limit(result));
                }
                if goes_on {
                    sh.compaction.hold(done.take());
                } else if let Some(said) = sh.compaction.take_finished() {
                    done = said.or(done);
                }
            }
            if works {
                crate::cut_off::works(&batch_app, batch_profile.as_deref(), &batch_id);
            } else if stopped || limit.is_some() || result.as_ref().is_none_or(went_well) {
                crate::cut_off::ended(&batch_app, &batch_id);
            } else {
                crate::cut_off::broke_off(&batch_app, &batch_id);
            }
            if result.is_some() {
                crate::limits::after_turn(&batch_app, batch_profile.as_deref(), &batch_id, limit);
            }
            batch_app.emit(
                "chat-event",
                ChatEvents {
                    id: batch_id.clone(),
                    events,
                },
            );
            if let Some(question) = question {
                crate::notifier::session_asked(
                    &batch_app,
                    &batch_id,
                    batch_profile.clone(),
                    question,
                );
            }
            if let Some(body) = done {
                crate::notifier::session_done(&batch_app, &batch_id, batch_profile.clone(), body);
            }
            if let Some(mode) = mode {
                remember_mode(&batch_app, batch_profile.as_deref(), &batch_id, &mode);
            }
            for request in retries {
                let _ = write_to(&batch_stdin, &request);
            }
            if refresh_mcp {
                let _ = write_to(&batch_stdin, &mcp_status_request());
            }
            if own_due {
                let state = batch_app.state::<ChatState>();
                if let Err(e) = send(state, &batch_app, batch_id.clone(), Outgoing::Own) {
                    eprintln!("[mandor] {batch_id} can't be compacted: {e}");
                }
            }
            if disconnected {
                break;
            }
        }
        // While it still counts as running: closing it waits for that, and then clears the folder.
        if let Ok(mut sh) = batch_shared.lock() {
            keep_waiting(&mut sh, history_offset);
        }
        if let Ok(mut map) = batch_sessions.lock() {
            if let Some(mut session) = map.remove(&batch_id) {
                let _ = session.child.wait();
            }
        }
        if let Ok(mut exited) = batch_exited.lock() {
            exited.insert(batch_id.clone());
        }
        crate::cut_off::broke_off(&batch_app, &batch_id);
        let unsent = crate::unsent::shown(&batch_app, batch_profile.as_deref(), &batch_id);
        let id = batch_id;
        batch_app.emit("chat-exit", ChatExit { id, unsent });
    });

    write_to(
        &stdin,
        &json!({"type": "control_request", "request_id": INIT_REQUEST_ID,
                "request": {"subtype": "initialize"}}),
    )?;
    // claude reports MCP servers only with a turn's init; ask once they have
    // had time to connect, so a stale login is retried before the first turn.
    let status_stdin = stdin.clone();
    std::thread::spawn(move || {
        std::thread::sleep(MCP_CHECK_AFTER);
        let _ = write_to(&status_stdin, &mcp_status_request());
    });

    if let Ok(mut exited) = state.exited.lock() {
        exited.remove(&id);
    }
    state.sessions.lock().map_err(|e| e.to_string())?.insert(
        id.clone(),
        ChatSession {
            cwd,
            worktree: made_worktree,
            child,
            stdin,
            profile_id,
            mcp_key,
            history_offset,
            shared: shared.clone(),
            pending_bash: Vec::new(),
            name: name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()),
        },
    );
    crate::pty::emit_started(&app, &id);

    let restored = load_pending(pending_path(&id).as_deref());
    if !restored.is_empty() {
        for run in &restored {
            for ev in bash_events(run) {
                publish_local(&app, &id, &shared, ev);
            }
        }
        if let Some(s) = state
            .sessions
            .lock()
            .map_err(|e| e.to_string())?
            .get_mut(&id)
        {
            s.pending_bash = restored;
        }
    }

    if let Some(p) = prompt.filter(|p| resume.is_none() && !p.trim().is_empty()) {
        chat_send_now(state, &app, id, p, Vec::new())?;
    }
    Ok(())
}

fn with_session<T>(
    state: &ChatState,
    id: &str,
    f: impl FnOnce(&mut ChatSession) -> Result<T, String>,
) -> Result<T, String> {
    let mut map = state.sessions.lock().map_err(|e| e.to_string())?;
    let session = map.get_mut(id).ok_or("chat session is not running")?;
    f(session)
}

/// After a message that carried the `!` runs `taken` out of `pending_bash`:
/// once sent they leave the disk too (unless newer runs wait there), and if the
/// write failed they go back in front of any newer ones.
fn settle_pending(state: &ChatState, id: &str, mut taken: Vec<BashRun>, sent: bool) {
    if taken.is_empty() {
        return;
    }
    let _ = with_session(state, id, |s| {
        if !sent {
            taken.append(&mut s.pending_bash);
            s.pending_bash = taken;
        }
        if !sent || s.pending_bash.is_empty() {
            save_pending(pending_path(id).as_deref(), &s.pending_bash);
        }
        Ok(())
    });
}

#[derive(Clone, Deserialize, Serialize)]
pub struct ChatImage {
    pub media_type: String,
    pub data: String,
    /// A small preview for the message bubble; the full image stays out of
    /// the event log so snapshots stay light.
    #[serde(default)]
    pub thumb: Option<String>,
}

const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// A user turn: plain text, or blocks when there is `!` command context or
/// attachments: the context, then the images, then the text.
fn user_content(context: &[String], text: &str, images: &[ChatImage]) -> Result<Value, String> {
    if context.is_empty() && images.is_empty() {
        return Ok(json!(text));
    }
    let mut blocks: Vec<Value> = context
        .iter()
        .map(|c| json!({"type": "text", "text": c}))
        .collect();
    for img in images {
        if !IMAGE_TYPES.contains(&img.media_type.as_str()) {
            return Err(format!("unsupported image type {}", img.media_type));
        }
        blocks.push(json!({"type": "image", "source": {
            "type": "base64", "media_type": img.media_type, "data": img.data}}));
    }
    if !text.trim().is_empty() {
        blocks.push(json!({"type": "text", "text": text}));
    }
    Ok(Value::Array(blocks))
}

pub async fn chat_send(
    app: App,
    id: String,
    text: String,
    images: Option<Vec<ChatImage>>,
) -> Result<(), String> {
    crate::session_tools::blocking(move || {
        let state = app.state::<ChatState>();
        let profile = with_session(state, &id, |s| Ok(s.profile_id.clone()))?;
        crate::limits::forget(&app, profile.as_deref(), &id);
        crate::cut_off::forget(&app, profile.as_deref(), &id);
        chat_send_now(state, &app, id, text, images.unwrap_or_default())
    })
    .await
}

/// Blocking body of `chat_send`: the write waits while claude's input pipe is full.
pub fn chat_send_now(
    state: &ChatState,
    app: &App,
    id: String,
    text: String,
    images: Vec<ChatImage>,
) -> Result<(), String> {
    let message = Outgoing::Written {
        text,
        images,
        kept: None,
    };
    send(state, app, id, message)
}

/// Sends a message that an earlier claude didn't take in. It keeps its uuid, by which the
/// transcript then tells that this one did.
pub fn send_unsent(app: &App, id: &str, message: Message) -> Result<(), String> {
    let Message {
        uuid, text, images, ..
    } = message;
    let message = Outgoing::Written {
        text,
        images,
        kept: Some(uuid),
    };
    send(app.state(), app, id.to_owned(), message)
}

enum Outgoing {
    /// With the uuid of a message that is `kept` as unsent, or else a new one.
    Written {
        text: String,
        images: Vec<ChatImage>,
        kept: Option<String>,
    },
    /// What is due of a compaction that the session asked for, if it still is.
    Own,
}

fn send(state: &ChatState, app: &App, id: String, message: Outgoing) -> Result<(), String> {
    let own = matches!(message, Outgoing::Own);
    let (text, images, kept) = match message {
        Outgoing::Written { text, images, kept } => (text, images, kept),
        Outgoing::Own => {
            let shared = with_session(state, &id, |s| Ok(s.shared.clone()))?;
            let due = shared.lock().map_err(|e| e.to_string())?.own_due();
            let Some(text) = due else { return Ok(()) };
            (text, Vec::new(), None)
        }
    };
    let thumbs: Vec<_> = images.iter().map(|i| i.thumb.clone()).collect();
    let mut ev = json!({"type": "mandor_user", "text": text, "images": thumbs});
    let (stdin, shared, content, bash, profile, from) = with_session(state, &id, |s| {
        // claude takes a command only from a message that is nothing else.
        let runs = if own { &[][..] } else { &s.pending_bash };
        let context: Vec<String> = runs.iter().flat_map(bash_context).collect();
        let content = user_content(&context, &text, &images)?;
        let bash = if own {
            Vec::new()
        } else {
            std::mem::take(&mut s.pending_bash)
        };
        let (profile, from) = (s.profile_id.clone(), s.history_offset);
        let (stdin, shared) = (s.stdin.clone(), s.shared.clone());
        Ok((stdin, shared, content, bash, profile, from))
    })?;
    // Held from logging to writing, so concurrent sends reach claude in the
    // order they are logged.
    let mut stdin = stdin.lock().map_err(|e| e.to_string())?;
    let uuid = kept.clone().unwrap_or_else(new_uuid);
    let line = json!({"type": "user", "uuid": uuid,
        "message": {"role": "user", "content": content}});
    ev["uuid"] = json!(uuid);
    let folder = crate::unsent::folder(&id);
    let mut to_keep = None;
    let waits;
    {
        // Logged before the write, so claude's echo is logged after this message.
        let mut sh = shared.lock().map_err(|e| e.to_string())?;
        if !own {
            sh.compaction.written();
        } else if sh.own_due().as_ref() == Some(&text) {
            sh.compaction.sent(&uuid);
        } else {
            // The user was faster, or stopped it.
            return Ok(());
        }
        waits = sh.busy;
        // A message that waits can be withdrawn or sent now, by its uuid.
        if waits {
            sh.next_queued_id += 1;
            let qid = sh.next_queued_id;
            ev["queued"] = json!(qid);
            if kept.is_none() {
                let (text, images) = (text.clone(), images.clone());
                to_keep = Some(Message::new(uuid.clone(), text, images, from));
            }
            if !images.is_empty() {
                sh.queued_images.insert(uuid.clone(), images);
            }
            sh.queued.push_back((qid, text.clone(), uuid.clone()));
        } else {
            // A turn starting from idle: a stop that raced the last turn's end
            // must not silence this one.
            sh.interrupted = false;
            sh.turn_uuid = Some(uuid.clone());
        }
        sh.busy = true;
        sh.last_active = Some(Instant::now());
        push_log(&mut sh, &mut ev);
        settle_batch(&mut sh, false);
    }
    crate::cut_off::works(app, profile.as_deref(), &id);
    if let Some(message) = &to_keep {
        crate::unsent::keep(folder.as_deref(), message);
    }
    let written = write_line(&mut stdin, &line);
    drop(stdin);
    settle_pending(state, &id, bash, written.is_ok());
    if written.is_err() {
        if let Ok(mut sh) = shared.lock() {
            sh.queued.retain(|(_, _, u)| *u != uuid);
        }
        if to_keep.is_some() {
            crate::unsent::returned(app, profile.as_deref(), &id, &uuid);
        }
    } else if kept.is_some() && !waits {
        crate::unsent::drop_one(folder.as_deref(), &uuid);
    }
    written?;
    app.emit(
        "chat-event",
        ChatEvents {
            id,
            events: vec![ev],
        },
    );
    Ok(())
}

/// The full images of a message still in claude's queue, or never sent, for Edit
/// to put back in the composer before it withdraws the message.
pub async fn chat_queued_images(
    app: App,
    id: String,
    uuid: String,
) -> Result<Vec<ChatImage>, String> {
    crate::session_tools::blocking(move || {
        let queued = with_session(app.state(), &id, |s| {
            let sh = s.shared.lock().map_err(|e| e.to_string())?;
            Ok(sh.queued_images.get(&uuid).cloned())
        });
        let queued = queued.ok().flatten();
        Ok(queued.unwrap_or_else(|| crate::unsent::images(&id, &uuid)))
    })
    .await
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct BashOutput {
    stdout: String,
    stderr: String,
    code: Option<i32>,
    timed_out: bool,
}

/// Read a pipe to the end, keeping the first `cap` bytes, so a chatty command
/// never blocks on a full pipe.
fn read_capped(mut r: impl Read, cap: usize) -> String {
    let mut kept = Vec::new();
    let mut dropped = 0;
    let mut buf = [0u8; 8192];
    loop {
        match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let take = cap.saturating_sub(kept.len()).min(n);
                kept.extend_from_slice(&buf[..take]);
                dropped += n - take;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    let mut s = String::from_utf8_lossy(&kept).into_owned();
    if dropped > 0 {
        s.push_str(&format!("\n... ({dropped} more bytes)"));
    }
    s
}

fn shell_command(command: &str) -> Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/sh".into());
        let mut cmd = Command::new(shell);
        // Its own group, so a timeout also ends what the command started.
        cmd.arg("-c").arg(command).process_group(0);
        cmd
    }
    #[cfg(not(unix))]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new("cmd");
        // cmd parses its own command line; Rust's quoting would garble it.
        cmd.arg("/C").raw_arg(command);
        cmd
    }
}

fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    // SAFETY: killpg takes only integers; the group is the one we created.
    unsafe {
        libc::killpg(child.id() as i32, libc::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = child.kill();
}

fn run_bash(cwd: &str, command: &str, timeout: Duration) -> Result<BashOutput, String> {
    let mut cmd = shell_command(command);
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for var in PARENT_SESSION_ENV {
        cmd.env_remove(var);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("couldn't run the command: {e}"))?;
    let out = child.stdout.take().ok_or("no stdout")?;
    let err = child.stderr.take().ok_or("no stderr")?;
    let out = std::thread::spawn(move || read_capped(out, BASH_OUTPUT_CAP));
    let err = std::thread::spawn(move || read_capped(err, BASH_OUTPUT_CAP));
    let deadline = Instant::now() + timeout;
    let mut status = None;
    let mut timed_out = false;
    // Done once the shell has exited and the pipes are closed, so output from
    // anything it left running in the background is kept too.
    loop {
        if status.is_none() {
            status = child.try_wait().map_err(|e| e.to_string())?;
        }
        if status.is_some() && out.is_finished() && err.is_finished() {
            break;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            kill_tree(&mut child);
            if status.is_none() {
                status = child.wait().ok();
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut stderr = err.join().unwrap_or_default();
    if timed_out {
        if !stderr.is_empty() && !stderr.ends_with('\n') {
            stderr.push('\n');
        }
        stderr.push_str(&format!(
            "Command timed out after {}s",
            timeout.as_secs_f32()
        ));
    }
    Ok(BashOutput {
        stdout: out.join().unwrap_or_default(),
        stderr,
        code: status.and_then(|s| s.code()),
        timed_out,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BashRun {
    command: String,
    #[serde(flatten)]
    output: BashOutput,
}

/// The two user messages the terminal's bash mode writes for a `!` command.
fn bash_context(run: &BashRun) -> [String; 2] {
    let (command, out) = (&run.command, &run.output);
    [
        format!("<bash-input>{command}</bash-input>"),
        format!(
            "<bash-stdout>{}</bash-stdout><bash-stderr>{}</bash-stderr>",
            out.stdout.trim_end(),
            out.stderr.trim_end()
        ),
    ]
}

/// The chat events that show a `!` command and its output.
fn bash_events(run: &BashRun) -> [Value; 2] {
    let out = &run.output;
    [
        json!({"type": "mandor_bash", "command": run.command}),
        json!({"type": "mandor_bash_output", "stdout": out.stdout, "stderr": out.stderr,
               "code": out.code, "timed_out": out.timed_out}),
    ]
}

/// Where a session's unsent `!` output is kept; None for an id that isn't a
/// plain file name.
fn pending_path(id: &str) -> Option<PathBuf> {
    if !crate::store::is_plain_name(id) {
        return None;
    }
    let dir = crate::store::store_dir()?.parent()?.join("chat-pending");
    Some(dir.join(format!("{id}.json")))
}

fn save_pending(path: Option<&Path>, runs: &[BashRun]) {
    let Some(path) = path else { return };
    if runs.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(runs) {
        let _ = std::fs::write(path, text);
    }
}

fn load_pending(path: Option<&Path>) -> Vec<BashRun> {
    path.and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Run a `!` command in the session's folder, show its output in the chat, then
/// hand it to claude, which answers it like a message.
pub async fn chat_bash(
    state: &ChatState,
    app: App,
    id: String,
    command: String,
) -> Result<(), String> {
    let command = command.trim().to_string();
    if command.is_empty() {
        return Err("no command to run".into());
    }
    let (place, shared) = with_session(state, &id, |s| Ok((s.place(), s.shared.clone())))?;
    let mut run = BashRun {
        command,
        output: BashOutput::default(),
    };
    let [started, _] = bash_events(&run);
    publish_local(&app, &id, &shared, started);
    let cmd = run.command.clone();
    let out = crate::task::spawn_blocking(move || run_bash(&place.folder(), &cmd, BASH_TIMEOUT))
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|e| BashOutput {
            stderr: e,
            ..Default::default()
        });
    run.output = out;
    let [_, finished] = bash_events(&run);
    publish_local(&app, &id, &shared, finished);
    // The session may have ended while the command ran; nothing to send then.
    let taken = with_session(state, &id, |s| {
        s.pending_bash.push(run);
        save_pending(pending_path(&id).as_deref(), &s.pending_bash);
        let context: Vec<String> = s.pending_bash.iter().flat_map(bash_context).collect();
        let content = user_content(&context, "", &[])?;
        let bash = std::mem::take(&mut s.pending_bash);
        Ok((s.stdin.clone(), s.shared.clone(), content, bash))
    });
    let Ok((stdin, shared, content, bash)) = taken else {
        return Ok(());
    };
    let written = (|| {
        let mut stdin = stdin.lock().map_err(|e| e.to_string())?;
        if let Ok(mut sh) = shared.lock() {
            sh.busy = true;
            sh.last_active = Some(Instant::now());
            sh.compaction.written();
        }
        write_line(
            &mut stdin,
            &json!({"type": "user", "message": {"role": "user", "content": content}}),
        )
    })();
    settle_pending(state, &id, bash, written.is_ok());
    Ok(())
}

/// Send a control request (interrupt, set_permission_mode, set_model,
/// remote_control, ...). Its `control_response` arrives as a chat event
/// carrying the returned request id.
pub async fn chat_control(app: App, id: String, request: Value) -> Result<String, String> {
    crate::session_tools::blocking(move || chat_control_now(app.state(), &id, request)).await
}

/// Blocking body of `chat_control`.
pub fn chat_control_now(state: &ChatState, id: &str, request: Value) -> Result<String, String> {
    let request_id = format!("mandor_{}", &crate::mcp::new_key()[..12]);
    let (stdin, shared) = with_session(state, id, |s| Ok((s.stdin.clone(), s.shared.clone())))?;
    let subtype = request.get("subtype").and_then(Value::as_str);
    let settings = subtype == Some("get_settings");
    if let Ok(mut sh) = shared.lock() {
        if settings {
            sh.settings_requests.insert(request_id.clone());
        }
        if subtype == Some("set_permission_mode") {
            if let Some(mode) = request.get("mode").and_then(Value::as_str) {
                sh.mode_requests
                    .insert(request_id.clone(), mode.to_string());
            }
        }
        // "Send now" only makes way for a message.
        if subtype == Some("interrupt") && request["send_now"] != true {
            sh.compaction.drop_request();
        }
        // Idle, no result follows to clear it.
        if subtype == Some("interrupt") && sh.busy {
            sh.interrupted = true;
        }
    }
    let written = write_to(
        &stdin,
        &json!({"type": "control_request", "request_id": request_id, "request": request}),
    );
    if written.is_err() && settings {
        if let Ok(mut sh) = shared.lock() {
            sh.settings_requests.remove(&request_id);
        }
    }
    written?;
    Ok(request_id)
}

/// Answer a `can_use_tool` request with `{behavior: "allow", updatedInput, ...}`
/// or `{behavior: "deny", message}`.
pub async fn chat_permission(
    app: App,
    id: String,
    request_id: String,
    response: Value,
) -> Result<(), String> {
    crate::session_tools::blocking(move || {
        chat_permission_now(app.state(), &app, id, request_id, response)
    })
    .await
}

/// Blocking body of `chat_permission`.
pub fn chat_permission_now(
    state: &ChatState,
    app: &App,
    id: String,
    request_id: String,
    response: Value,
) -> Result<(), String> {
    let (stdin, shared) = with_session(state, &id, |s| Ok((s.stdin.clone(), s.shared.clone())))?;
    write_to(&stdin, &permission_reply(&json!(request_id), &response))?;
    let behavior = response.get("behavior").cloned().unwrap_or(Value::Null);
    publish_local(
        app,
        &id,
        &shared,
        json!({"type": "mandor_resolved", "request_id": request_id, "behavior": behavior}),
    );
    Ok(())
}

/// Has the session compacted once its turn has ended, and then told `next`.
pub fn ask_compaction(state: &ChatState, id: &str, keep: &str, next: &str) -> Result<(), String> {
    let shared = with_session(state, id, |s| Ok(s.shared.clone()))?;
    let mut sh = shared.lock().map_err(|e| e.to_string())?;
    let busy = sh.busy;
    sh.compaction.ask(keep, next, busy)
}

pub fn close_chat(state: &ChatState, id: String) -> Result<(), String> {
    // Only signal: the reader sees EOF and the batcher removes and reaps it.
    let mut map = state.sessions.lock().map_err(|e| e.to_string())?;
    if let Some(session) = map.get_mut(&id) {
        let _ = session.child.kill();
    }
    Ok(())
}

/// Everything a client needs to rebuild a running chat's live part.
pub async fn chat_snapshot(app: App, id: String) -> Result<ChatSnapshot, String> {
    crate::session_tools::blocking(move || chat_snapshot_now(app.state(), &id)).await
}

/// Blocking body of `chat_snapshot`.
pub fn chat_snapshot_now(state: &ChatState, id: &str) -> Result<ChatSnapshot, String> {
    let shared = with_session(state, id, |s| Ok(s.shared.clone()))?;
    let sh = shared.lock().map_err(|e| e.to_string())?;
    Ok(snapshot(&sh))
}

fn snapshot(sh: &Shared) -> ChatSnapshot {
    ChatSnapshot {
        init: sh.init.clone(),
        events: sh
            .still_holds()
            .into_iter()
            .chain(&sh.log)
            .cloned()
            .collect(),
        busy: sh.busy,
    }
}

/// All that a client needs to show a chat, in one reply.
#[derive(Serialize)]
pub struct ChatOpened {
    history: Vec<Value>,
    /// None when it isn't running.
    snapshot: Option<ChatSnapshot>,
    unsent: Vec<Value>,
}

pub async fn chat_open(
    app: App,
    id: String,
    profile_id: Option<String>,
) -> Result<ChatOpened, String> {
    let history = chat_history(app.state(), id.clone(), profile_id.clone()).await?;
    let snapshot = chat_snapshot(app.clone(), id.clone()).await.ok();
    // After the snapshot: one that is sent in between comes as an event, not twice.
    let shown = move || Ok(crate::unsent::shown(&app, profile_id.as_deref(), &id));
    let unsent = crate::session_tools::blocking(shown).await?;
    Ok(ChatOpened {
        history,
        snapshot,
        unsent,
    })
}

#[derive(Serialize)]
pub struct ChatLocation {
    cwd: String,
    branch: Option<String>,
}

/// Where a chat session's claude works and the git branch checked out there.
/// `cwd` is the session's folder, used until (or unless) it is running.
pub async fn chat_location(
    state: &ChatState,
    id: String,
    cwd: String,
) -> Result<ChatLocation, String> {
    let state = state.clone();
    crate::task::spawn_blocking(move || {
        let cwd = state.folder(&id).unwrap_or(cwd);
        let branch = git_branch(Path::new(&cwd));
        ChatLocation { cwd, branch }
    })
    .await
    .map_err(|e| e.to_string())
}

/// Read from `HEAD` directly: cheap enough to call after every turn. A linked
/// worktree's `.git` is a file pointing at its own git dir. A detached HEAD
/// shows as a short commit hash.
fn git_branch(dir: &Path) -> Option<String> {
    let dot = dir
        .ancestors()
        .map(|d| d.join(".git"))
        .find(|p| p.exists())?;
    let git_dir = if dot.is_file() {
        let text = std::fs::read_to_string(&dot).ok()?;
        let target = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
        dot.parent()?.join(target)
    } else {
        dot
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    match head.strip_prefix("ref: ") {
        Some(r) => Some(r.strip_prefix("refs/heads/").unwrap_or(r).to_string()),
        None => head.get(..7).map(str::to_string),
    }
}

/// Earlier conversation from the transcript. For a running session only the
/// part written before it started (the rest is in its snapshot); otherwise all.
pub async fn chat_history(
    state: &ChatState,
    id: String,
    profile_id: Option<String>,
) -> Result<Vec<Value>, String> {
    let until = state
        .sessions
        .lock()
        .map_err(|e| e.to_string())?
        .get(&id)
        .map(|s| s.history_offset);
    crate::task::spawn_blocking(move || {
        crate::sessions::find_transcript(&id, profile_id.as_deref())
            .map(|path| read_history(&path, until))
            .unwrap_or_default()
    })
    .await
    .map_err(|e| e.to_string())
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptImage {
    media_type: String,
    data: String,
}

/// Which image of a transcript `chat_image` wants.
enum ImageOf<'a> {
    /// The one a tool result returned.
    ToolUse(&'a str),
    /// The one the latest Read of this path returned.
    ReadOf(&'a str),
}

/// An image from the session's own transcript, by the tool call that returned
/// it or by the path a Read was given. Never read from disk: a path written in
/// a reply only reaches an image the session was already shown.
pub async fn chat_image(
    id: String,
    tool_use_id: Option<String>,
    path: Option<String>,
    profile_id: Option<String>,
) -> Result<Option<TranscriptImage>, String> {
    crate::task::spawn_blocking(move || {
        let want = match (&tool_use_id, &path) {
            (Some(t), _) => ImageOf::ToolUse(t),
            (None, Some(p)) => ImageOf::ReadOf(p),
            (None, None) => return None,
        };
        let transcript = crate::sessions::find_transcript(&id, profile_id.as_deref())?;
        transcript_image(&transcript, want)
    })
    .await
    .map_err(|e| e.to_string())
}

const IMAGE_MEDIA_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

fn transcript_image(path: &Path, want: ImageOf) -> Option<TranscriptImage> {
    match want {
        ImageOf::ToolUse(id) => tool_image(path, id),
        ImageOf::ReadOf(file) => {
            let mut found = None;
            // A Read that failed or still runs has no image, an earlier one may.
            lines_back(path, u64::MAX, |line| {
                found = read_ids(line, file)
                    .iter()
                    .rev()
                    .find_map(|id| tool_image(path, id));
                match found {
                    Some(_) => ControlFlow::Break(()),
                    None => ControlFlow::Continue(()),
                }
            });
            found
        }
    }
}

/// The ids of a line's Read calls of `file`.
fn read_ids(line: &[u8], file: &str) -> Vec<String> {
    if memmem::find(line, b"\"Read\"").is_none() {
        return Vec::new();
    }
    let blocks = content_blocks(line);
    let calls = blocks.iter().filter(|b| {
        let at = |path| b.pointer(path).and_then(Value::as_str);
        at("/type") == Some("tool_use")
            && at("/name") == Some("Read")
            && at("/input/file_path") == Some(file)
    });
    calls
        .filter_map(|b| Some(b.get("id")?.as_str()?.to_string()))
        .collect()
}

/// The image the tool call `id` returned. Its result comes after the call, so
/// nothing before that is read.
fn tool_image(path: &Path, id: &str) -> Option<TranscriptImage> {
    let quoted = json!(id).to_string();
    let named = memmem::Finder::new(quoted.as_bytes());
    let mut found = None;
    lines_back(path, u64::MAX, |line| {
        if named.find(line).is_none() {
            return ControlFlow::Continue(());
        }
        for block in content_blocks(line) {
            let is = |key: &str, v: &str| block.get(key).and_then(Value::as_str) == Some(v);
            if is("type", "tool_result") && is("tool_use_id", id) {
                found = first_image(block.get("content"));
            }
            if found.is_some() || (is("type", "tool_use") && is("id", id)) {
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    });
    found
}

/// The blocks of a message. claude also writes copies of messages, in entries
/// of another type and out of order: those don't count.
fn content_blocks(line: &[u8]) -> Vec<Value> {
    let Ok(mut entry) = serde_json::from_slice::<Value>(line) else {
        return Vec::new();
    };
    if !matches!(str_at(&entry, "/type"), "user" | "assistant") {
        return Vec::new();
    }
    match entry.pointer_mut("/message/content").map(Value::take) {
        Some(Value::Array(blocks)) => blocks,
        _ => Vec::new(),
    }
}

fn first_image(content: Option<&Value>) -> Option<TranscriptImage> {
    content?.as_array()?.iter().find_map(|part| {
        let source = part.get("source")?;
        let media_type = source.get("media_type")?.as_str()?;
        let data = source.get("data")?.as_str()?;
        (part.get("type")?.as_str()? == "image"
            && source.get("type")?.as_str()? == "base64"
            && IMAGE_MEDIA_TYPES.contains(&media_type))
        .then(|| TranscriptImage {
            media_type: media_type.to_string(),
            data: data.to_string(),
        })
    })
}

/// What the session list shows of a session, for a client that isn't
/// showing its conversation: a fraction of the history plus snapshot.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatStatus {
    busy: bool,
    seq: u64,
    waiting: Vec<String>,
    last_reply: Option<String>,
}

/// The text of the newest top-level assistant message that has any.
fn last_reply<'a>(events: impl DoubleEndedIterator<Item = &'a Value>) -> Option<String> {
    events.rev().find_map(|ev| {
        if ev.get("type").and_then(Value::as_str) != Some("assistant")
            || ev.get("parent_tool_use_id").is_some_and(|p| !p.is_null())
        {
            return None;
        }
        let content = ev.pointer("/message/content")?;
        let text = match content {
            Value::String(s) => Some(s.as_str()),
            Value::Array(blocks) => blocks
                .iter()
                .rev()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .find(|t| !t.trim().is_empty()),
            _ => None,
        }?;
        (!text.trim().is_empty()).then(|| text.to_string())
    })
}

/// `last_reply` of the log, parsing only assistant messages from the newest back.
fn last_logged_reply(log: &VecDeque<Arc<RawValue>>) -> Option<String> {
    log.iter()
        .rev()
        .filter(|raw| raw.get().contains(r#""type":"assistant""#))
        .find_map(|raw| last_reply([serde_json::from_str(raw.get()).ok()?].iter()))
}

/// What the logged events `waiting_permissions` reads contain.
const PERMISSION_EVENTS: [&str; 3] = [
    r#""subtype":"can_use_tool""#,
    r#""type":"control_cancel_request""#,
    r#""type":"mandor_resolved""#,
];

/// Permission requests in `log` that are still unanswered, oldest first.
fn waiting_permissions(log: &[Value]) -> Vec<String> {
    let mut waiting: Vec<String> = Vec::new();
    for ev in log {
        let Some(id) = ev.get("request_id").and_then(Value::as_str) else {
            continue;
        };
        match ev.get("type").and_then(Value::as_str) {
            Some("control_request")
                if ev.pointer("/request/subtype").and_then(Value::as_str)
                    == Some("can_use_tool") =>
            {
                if !waiting.iter().any(|w| w == id) {
                    waiting.push(id.to_string());
                }
            }
            Some("control_cancel_request") | Some("mandor_resolved") => waiting.retain(|w| w != id),
            _ => {}
        }
    }
    waiting
}

pub async fn chat_status(
    state: &ChatState,
    id: String,
    profile_id: Option<String>,
) -> Result<ChatStatus, String> {
    let (mut status, until) = with_session(state, &id, |s| {
        let sh = s.shared.lock().map_err(|e| e.to_string())?;
        let status = ChatStatus {
            busy: sh.busy,
            seq: sh.seq,
            waiting: sh.asked(),
            last_reply: last_logged_reply(&sh.log),
        };
        Ok((status, s.history_offset))
    })?;
    if status.last_reply.is_none() {
        status.last_reply = crate::task::spawn_blocking(move || {
            crate::sessions::find_transcript(&id, profile_id.as_deref())
                .and_then(|path| transcript_last_reply(&path, until))
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> SpawnOptions<'static> {
        SpawnOptions {
            resume: None,
            session_id: None,
            name: None,
            worktree: false,
            model: None,
            yolo: false,
            mcp_config: None,
            permission_mode: None,
            add_dirs: &[],
        }
    }

    #[test]
    fn added_folders_are_found_from_the_sessions_own_and_passed_on() {
        let root = std::env::temp_dir().join(format!("mandor-add-dir-{}", std::process::id()));
        let own = root.join("own");
        let other = root.join("other place");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(root.join("file"), "").unwrap();
        let full = other.canonicalize().unwrap().to_string_lossy().into_owned();
        for typed in ["../other place", " \"../other place\" ", &full] {
            assert_eq!(folder_at(&own, typed).as_ref(), Ok(&full));
        }
        #[cfg(unix)]
        {
            let link = root.join("link");
            std::os::unix::fs::symlink(&other, &link).unwrap();
            let link = link.to_string_lossy().into_owned();
            assert_eq!(folder_at(&own, &format!("{link}/")), Ok(link));
        }
        for typed in ["", "../nothing", "../file"] {
            assert!(folder_at(&own, typed).is_err(), "{typed}");
        }
        std::fs::remove_dir_all(&root).unwrap();

        let args = build_args(&SpawnOptions {
            resume: Some("s1"),
            add_dirs: &[full.clone(), "/b".into()],
            ..opts()
        });
        assert!(has_pair(&args, "--add-dir", &full) && has_pair(&args, "--add-dir", "/b"));
        assert_eq!(added_dirs(Some(&json!(["/a", 1]))), ["/a"]);
    }

    #[test]
    fn a_saved_permission_mode_comes_back_on_respawn() {
        let mode = |resume, permission_mode, yolo| {
            let args = build_args(&SpawnOptions {
                resume,
                permission_mode,
                yolo,
                ..opts()
            });
            let at = args.iter().position(|a| a == "--permission-mode");
            at.map(|i| args[i + 1].clone())
        };
        assert_eq!(
            mode(Some("s1"), Some("auto"), false).as_deref(),
            Some("auto")
        );
        assert_eq!(
            mode(Some("s1"), Some("plan"), false).as_deref(),
            Some("plan")
        );
        assert_eq!(
            mode(None, Some("acceptEdits"), false).as_deref(),
            Some("acceptEdits")
        );
        assert_eq!(
            mode(Some("s1"), Some("default"), false).as_deref(),
            Some("default"),
            "an explicit Ask, not the user's defaultMode"
        );
        assert_eq!(
            mode(Some("s1"), None, false),
            None,
            "the user's defaultMode applies"
        );
        assert_eq!(
            mode(Some("s1"), Some("auto"), true),
            None,
            "yolo already skips them"
        );
        assert_eq!(
            mode(Some("s1"), Some("bypassPermissions"), false),
            None,
            "only the modes the chat view offers"
        );
    }

    #[test]
    fn only_messages_to_sessions_are_answered_and_only_when_allowed() {
        let ask = |tool: &str| {
            json!({"type": "control_request", "request_id": tool,
                   "request": {"subtype": "can_use_tool", "tool_name": tool, "input": {"message": "hi"}}})
        };
        let message = "mcp__mandor__send_message";
        let others = [
            ask("Bash"),
            ask("mcp__mandor__close_session"),
            ask("mcp__other__send_message"),
            ask("mcp__mandor__send_message_all"),
            json!({"type": "assistant", "request": {"tool_name": message}}),
        ];
        let mut events = others.to_vec();
        assert!(answer_messages(&mut events, || panic!("no reason to look")).is_empty());

        events.insert(1, ask(message));
        assert!(answer_messages(&mut events, || false).is_empty());
        assert_eq!(events.len(), 6);

        let answers = answer_messages(&mut events, || true);
        assert_eq!(events, others);
        let response = json!({"behavior": "allow", "updatedInput": {"message": "hi"}});
        assert_eq!(answers, [permission_reply(&json!(message), &response)]);
        let mut alone = vec![ask(message)];
        answer_messages(&mut alone, || true);
        assert!(!alone.iter().any(needs_you));
    }

    #[test]
    fn a_server_needing_a_login_is_retried_once_and_its_reply_dropped() {
        let mut sh = Shared::default();
        let servers = json!([
            {"name": "atlassian", "status": "needs-auth", "scope": "project"},
            {"name": "claude.ai Mail", "status": "needs-auth", "scope": "claudeai"},
            {"name": "sentry", "status": "connected"},
            {"name": "off", "status": "disabled"}
        ]);
        let init = json!({"type": "system", "subtype": "init", "mcp_servers": servers});
        let retries = mcp_retries(&mut sh, &init);
        assert_eq!(retries.len(), 1);
        assert_eq!(
            retries[0]["request"],
            json!({"subtype": "mcp_reconnect", "serverName": "atlassian"})
        );
        let status = json!({"type": "control_response", "response": {
            "subtype": "success", "request_id": "mandor_x",
            "response": {"mcpServers": servers}}});
        assert!(mcp_retries(&mut sh, &status).is_empty());
        assert!(!mcp_retry_reply(&mut sh, &status));

        let id = retries[0]["request_id"].as_str().unwrap();
        let reply = json!({"type": "control_response",
            "response": {"subtype": "error", "request_id": id, "error": "x"}});
        assert!(mcp_retry_reply(&mut sh, &reply));
        assert!(!mcp_retry_reply(&mut sh, &reply));
        assert!(mcp_retries(&mut sh, &json!({"type": "assistant"})).is_empty());
    }

    #[test]
    fn the_mode_is_read_from_claude_and_from_accepted_requests() {
        let mut sh = Shared::default();
        let system = |subtype: &str, mode: &str| json!({"type": "system", "subtype": subtype, "permissionMode": mode});
        assert_eq!(
            mode_change(&mut sh, &system("init", "plan")).as_deref(),
            Some("plan")
        );
        assert_eq!(
            mode_change(&mut sh, &system("status", "acceptEdits")).as_deref(),
            Some("acceptEdits")
        );
        assert_eq!(
            mode_change(&mut sh, &system("init", "bypassPermissions")),
            None
        );
        assert_eq!(
            mode_change(&mut sh, &system("compact_boundary", "plan")),
            None
        );
        assert_eq!(
            mode_change(&mut sh, &json!({"type": "system", "subtype": "init"})),
            None
        );

        let response = |rid: &str, subtype: &str| {
            json!({"type": "control_response",
                   "response": {"subtype": subtype, "request_id": rid}})
        };
        sh.mode_requests.insert("r1".into(), "auto".into());
        sh.mode_requests.insert("r2".into(), "plan".into());
        assert_eq!(
            mode_change(&mut sh, &response("r1", "success")).as_deref(),
            Some("auto")
        );
        assert_eq!(
            mode_change(&mut sh, &response("r2", "error")),
            None,
            "refused"
        );
        assert!(
            sh.mode_requests.is_empty(),
            "answered requests are forgotten"
        );
        assert_eq!(mode_change(&mut sh, &response("other", "success")), None);
    }

    fn has_pair(args: &[String], flag: &str, value: &str) -> bool {
        args.windows(2).any(|w| w[0] == flag && w[1] == value)
    }

    fn img(media_type: &str) -> ChatImage {
        ChatImage {
            media_type: media_type.into(),
            data: "QUJD".into(),
            thumb: None,
        }
    }

    #[test]
    fn text_only_turn_stays_a_string() {
        assert_eq!(user_content(&[], "hi", &[]).unwrap(), json!("hi"));
    }

    #[test]
    fn images_come_before_the_text() {
        let c = user_content(&[], "what is this", &[img("image/png")]).unwrap();
        assert_eq!(
            c,
            json!([
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "QUJD"}},
                {"type": "text", "text": "what is this"}
            ])
        );
    }

    #[test]
    fn image_without_text_has_no_empty_text_block() {
        let c = user_content(&[], "  ", &[img("image/jpeg"), img("image/webp")]).unwrap();
        assert_eq!(c.as_array().unwrap().len(), 2);
        assert!(c.as_array().unwrap().iter().all(|b| b["type"] == "image"));
    }

    #[test]
    fn unsupported_image_type_is_refused() {
        assert!(user_content(&[], "x", &[img("image/svg+xml")]).is_err());
    }

    #[test]
    fn bash_context_comes_first() {
        let ctx = vec!["<bash-input>ls</bash-input>".to_string(), "out".to_string()];
        let c = user_content(&ctx, "why", &[img("image/png")]).unwrap();
        let types: Vec<_> = c
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["type"].clone())
            .collect();
        assert_eq!(types, ["text", "text", "image", "text"]);
        assert_eq!(c[0]["text"], ctx[0]);
        assert_eq!(c[3]["text"], "why");
        let only = user_content(&ctx, "", &[]).unwrap();
        assert_eq!(only.as_array().unwrap().len(), 2);
    }

    #[test]
    fn bash_context_matches_the_terminal_format() {
        let run = BashRun {
            command: "ls -1".into(),
            output: BashOutput {
                stdout: "a\nb\n".into(),
                stderr: "warn\n".into(),
                ..Default::default()
            },
        };
        assert_eq!(
            bash_context(&run),
            [
                "<bash-input>ls -1</bash-input>".to_string(),
                "<bash-stdout>a\nb</bash-stdout><bash-stderr>warn</bash-stderr>".to_string()
            ]
        );
    }

    #[test]
    fn unsent_bash_output_survives_on_disk_until_sent() {
        let dir = std::env::temp_dir().join(format!("mandor-pending-{}", std::process::id()));
        let path = dir.join("s.json");
        assert!(load_pending(Some(&path)).is_empty());
        let run = BashRun {
            command: "make".into(),
            output: BashOutput {
                stdout: "built".into(),
                code: Some(2),
                ..Default::default()
            },
        };
        save_pending(Some(&path), &[run.clone(), run]);
        let back = load_pending(Some(&path));
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].command, "make");
        assert_eq!(back[0].output.stdout, "built");
        assert_eq!(back[0].output.code, Some(2));
        save_pending(Some(&path), &[]);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_path_refuses_ids_that_arent_plain_names() {
        assert!(pending_path("../../etc/passwd").is_none());
        assert!(pending_path("a/b").is_none());
        assert!(pending_path("").is_none());
        if let Some(p) = pending_path("52fa0b5f-90df_x") {
            assert!(p.ends_with("chat-pending/52fa0b5f-90df_x.json"));
        }
    }

    #[test]
    fn read_capped_keeps_the_head_and_drains_the_rest() {
        let s = read_capped(&b"abcdefghij"[..], 4);
        assert_eq!(s, "abcd\n... (6 more bytes)");
        assert_eq!(read_capped(&b"abc"[..], 4), "abc");
    }

    #[cfg(unix)]
    #[test]
    fn run_bash_captures_output_code_and_cwd() {
        let dir = std::env::temp_dir();
        let out = run_bash(
            dir.to_str().unwrap(),
            "pwd; echo oops >&2; exit 3",
            Duration::from_secs(10),
        )
        .unwrap();
        let real = std::fs::canonicalize(&dir).unwrap();
        let pwd = std::fs::canonicalize(out.stdout.trim()).unwrap();
        assert_eq!(pwd, real);
        assert_eq!(out.stderr.trim(), "oops");
        assert_eq!(out.code, Some(3));
        assert!(!out.timed_out);
    }

    #[cfg(unix)]
    #[test]
    fn run_bash_times_out_and_kills_background_children() {
        let start = Instant::now();
        let out = run_bash(
            "/",
            "echo hi; sleep 30 & sleep 30",
            Duration::from_millis(300),
        )
        .unwrap();
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(out.timed_out);
        assert_eq!(out.stdout.trim(), "hi");
        assert!(out.stderr.contains("timed out"), "{}", out.stderr);
    }

    #[test]
    fn args_always_use_stream_json_and_stdio_permissions() {
        let args = build_args(&opts());
        assert!(has_pair(&args, "--input-format", "stream-json"));
        assert!(has_pair(&args, "--output-format", "stream-json"));
        assert!(has_pair(&args, "--permission-prompt-tool", "stdio"));
        assert!(args.contains(&"--prompt-suggestions".to_string()));
        assert!(args.contains(&"--replay-user-messages".to_string()));
        assert!(args.contains(&"-p".to_string()));
        assert!(args.contains(&"--chrome".to_string()));
        assert!(!args.contains(&"--dangerously-skip-permissions".to_string()));
    }

    #[test]
    fn fresh_session_gets_id_and_name_but_resume_does_not() {
        let fresh = build_args(&SpawnOptions {
            session_id: Some("abc"),
            name: Some(" My chat "),
            ..opts()
        });
        assert!(has_pair(&fresh, "--session-id", "abc"));
        assert!(has_pair(&fresh, "-n", "My chat"));

        let resumed = build_args(&SpawnOptions {
            resume: Some("abc"),
            session_id: Some("abc"),
            name: Some("My chat"),
            ..opts()
        });
        assert!(has_pair(&resumed, "--resume", "abc"));
        assert!(!resumed.contains(&"--session-id".to_string()));
        assert!(!resumed.contains(&"-n".to_string()));
    }

    #[test]
    fn worktree_is_named_after_the_session_and_only_on_a_fresh_start() {
        let fresh = build_args(&SpawnOptions {
            session_id: Some("abc"),
            name: Some("Fix Login Bug"),
            worktree: true,
            ..opts()
        });
        assert!(has_pair(&fresh, "-w", "fix-login-bug"));

        let unnamed = build_args(&SpawnOptions {
            name: Some("!!!"),
            worktree: true,
            ..opts()
        });
        assert_eq!(unnamed.last().map(String::as_str), Some("-w"));

        let resumed = build_args(&SpawnOptions {
            resume: Some("abc"),
            name: Some("Fix Login Bug"),
            worktree: true,
            ..opts()
        });
        assert!(!resumed.contains(&"-w".to_string()));
    }

    #[test]
    fn a_new_worktree_is_its_sessions_folder_before_the_first_turn() {
        let root = std::env::temp_dir().join(format!("mandor-place-{}", std::process::id()));
        let sub = root.join("repo/src");
        std::fs::create_dir_all(&sub).unwrap();
        let folder = |reported: Option<&str>, worktree: Option<&str>| {
            WorkPlace {
                reported: reported.map(str::to_string),
                cwd: sub.to_string_lossy().into_owned(),
                worktree: worktree.map(str::to_string),
            }
            .folder()
        };
        let plain = sub.to_string_lossy().into_owned();
        assert_eq!(folder(None, Some("fix-it")), plain, "not made yet");

        let wt = root.join("repo/.claude/worktrees/fix-it");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: x\n").unwrap();
        assert_eq!(folder(None, Some("fix-it")), wt.to_string_lossy());
        assert_eq!(folder(None, None), plain);
        assert_eq!(folder(Some("/elsewhere"), Some("fix-it")), "/elsewhere");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn git_branch_reads_head_in_repos_worktrees_and_detached() {
        let root = std::env::temp_dir().join(format!("mandor-branch-{}", std::process::id()));
        let repo = root.join("repo");
        let sub = repo.join("src/deep");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(repo.join(".git/worktrees/wt")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feature/x\n").unwrap();
        assert_eq!(git_branch(&sub).as_deref(), Some("feature/x"));

        let wt = repo.join(".claude/worktrees/wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: ../../../.git/worktrees/wt\n").unwrap();
        std::fs::write(
            repo.join(".git/worktrees/wt/HEAD"),
            "ref: refs/heads/wt-branch\n",
        )
        .unwrap();
        assert_eq!(git_branch(&wt).as_deref(), Some("wt-branch"));

        let abs = repo.join(".git/worktrees/wt");
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", abs.display())).unwrap();
        std::fs::write(abs.join("HEAD"), "0123456789abcdef\n").unwrap();
        assert_eq!(git_branch(&wt).as_deref(), Some("0123456"));

        let plain = root.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(git_branch(&plain), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn init_records_the_folder_claude_runs_in() {
        let mut sh = Shared::default();
        observe(
            &mut sh,
            &json!({"type": "system", "subtype": "init", "cwd": "/repo/.claude/worktrees/x"}),
        );
        assert_eq!(sh.cwd.as_deref(), Some("/repo/.claude/worktrees/x"));
        assert!(sh.busy);
    }

    #[test]
    fn blank_values_are_dropped_and_flags_pass_through() {
        let args = build_args(&SpawnOptions {
            resume: Some("  "),
            name: Some(""),
            model: Some("opus"),
            yolo: true,
            mcp_config: Some("{}"),
            ..opts()
        });
        assert!(!args.contains(&"--resume".to_string()));
        assert!(!args.contains(&"-n".to_string()));
        assert!(has_pair(&args, "--model", "opus"));
        assert!(has_pair(&args, "--mcp-config", "{}"));
        assert!(args.contains(&"--dangerously-skip-permissions".to_string()));
    }

    #[test]
    fn parent_session_env_includes_the_transcript_switch() {
        assert!(PARENT_SESSION_ENV.contains(&"CLAUDE_CODE_CHILD_SESSION"));
        assert!(!PARENT_SESSION_ENV.contains(&"CLAUDE_CONFIG_DIR"));
    }

    #[test]
    fn trim_event_keeps_only_the_status_of_mcp_servers() {
        let ev = json!({"type": "control_response", "response": {
            "subtype": "success", "request_id": "x", "response": {"mcpServers": [
                {"name": "docs", "status": "connected", "scope": "user",
                 "config": {"type": "http", "url": "https://example.test",
                            "headers": {"Authorization": "Bearer secret"}},
                 "serverInfo": {"name": "Docs", "version": "1"},
                 "tools": [{"name": "a"}, {"name": "b"}]},
                {"name": "broken", "status": "failed", "error": "spawn ENOENT"}]}}});
        let out = trim_event(ev);
        assert_eq!(
            out.pointer("/response/response/mcpServers").unwrap(),
            &json!([
                {"name": "docs", "status": "connected", "error": null,
                 "scope": "user", "toolCount": 2},
                {"name": "broken", "status": "failed", "error": "spawn ENOENT",
                 "scope": null, "toolCount": 0}
            ])
        );
        assert!(!out.to_string().contains("secret"));
    }

    #[test]
    fn trim_event_drops_usage_and_thinking_signatures() {
        let ev = json!({"type": "assistant", "message": {
            "id": "m1", "usage": {"input_tokens": 3, "output_tokens": 9},
            "content": [
                {"type": "thinking", "thinking": "hmm", "signature": "SIG"},
                {"type": "redacted_thinking", "data": "OPAQUE"},
                {"type": "text", "text": "hi"}]}});
        let out = trim_event(ev);
        assert_eq!(
            out,
            json!({"type": "assistant", "message": {"id": "m1", "content": [
                {"type": "thinking", "thinking": "hmm"},
                {"type": "redacted_thinking"},
                {"type": "text", "text": "hi"}]}})
        );
    }

    #[test]
    fn trim_event_caps_tool_results_on_a_char_boundary() {
        let big = "é".repeat(TOOL_RESULT_CAP);
        let ev = json!({"type": "user", "tool_use_result": {"stdout": "x"},
            "message": {"content": [
                {"type": "tool_result", "content": big},
                {"type": "tool_result", "content": [
                    {"type": "text", "text": "short"},
                    {"type": "image", "source": {"data": "AAAA"}}]},
                {"type": "text", "text": big},
                {"type": "image", "source": {"data": "BBBB"}}]}});
        let out = trim_event(ev);
        assert_eq!(
            out.pointer("/message/content/3").unwrap(),
            &json!({"type": "image"})
        );
        assert!(out.get("tool_use_result").is_none());
        let first = out.pointer("/message/content/0/content").unwrap();
        let first = first.as_str().unwrap();
        assert!(first.len() < TOOL_RESULT_CAP + 64);
        assert!(first.contains("more bytes"));
        assert_eq!(
            out.pointer("/message/content/1/content/0/text").unwrap(),
            "short"
        );
        assert_eq!(
            out.pointer("/message/content/1/content/1").unwrap(),
            &json!({"type": "image"})
        );
        let text = out.pointer("/message/content/2/text").unwrap();
        assert_eq!(text.as_str().unwrap().len(), big.len());
    }

    #[test]
    fn trim_event_keeps_only_context_usage_totals() {
        let ev = json!({"type": "control_response", "response": {
            "subtype": "success", "request_id": "x", "response": {
                "categories": [], "gridRows": [[{}]], "totalTokens": 31137,
                "maxTokens": 200000, "percentage": 16}}});
        assert_eq!(
            trim_event(ev).pointer("/response/response").unwrap(),
            &json!({"contextUsage": {
                "totalTokens": 31137, "maxTokens": 200000, "percentage": 16}})
        );
    }

    #[test]
    fn logged_events_are_numbered_and_capped() {
        let mut sh = Shared::default();
        let mut first = json!({"type": "assistant"});
        push_log(&mut sh, &mut first);
        assert_eq!(first["seq"], 1);
        assert!(first["at"].as_u64().unwrap() > 0, "stamped on arrival");
        let mut sent = json!({"type": "mandor_user", "at": 5});
        push_log(&mut sh, &mut sent);
        assert_eq!(sent["at"], 5, "an existing time is kept");
        let mut odd = json!(42);
        push_log(&mut sh, &mut odd);
        for _ in 0..LOG_CAP {
            push_log(&mut sh, &mut json!({"type": "x"}));
        }
        assert_eq!(sh.log.len(), LOG_CAP);
        let last: Value = serde_json::from_str(sh.log.back().unwrap().get()).unwrap();
        assert_eq!(last["seq"], LOG_CAP as u64 + 3);
    }

    #[test]
    fn status_reads_the_serialized_log() {
        let mut sh = Shared::default();
        let reply = |text: &str| json!({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}});
        for mut ev in [
            reply("first"),
            json!({"type": "control_request", "request_id": "a",
                   "request": {"subtype": "can_use_tool"}}),
            json!({"type": "control_request", "request_id": "b",
                   "request": {"subtype": "can_use_tool"}}),
            json!({"type": "control_request", "request_id": "c",
                   "request": {"subtype": "can_use_tool"}}),
            json!({"type": "mandor_resolved", "request_id": "a", "behavior": "allow"}),
            json!({"type": "control_cancel_request", "request_id": "c"}),
            json!({"type": "control_response", "response": {"request_id": "s"}}),
            reply("newest"),
            json!({"type": "user", "message": {"content": "a quoted \"type\":\"assistant\""}}),
            json!({"type": "assistant", "parent_tool_use_id": "t",
                   "message": {"content": "inside a tool"}}),
        ] {
            push_log(&mut sh, &mut ev);
        }
        assert_eq!(last_logged_reply(&sh.log).as_deref(), Some("newest"));
        let asks = parse_matching(sh.log.iter(), &PERMISSION_EVENTS);
        assert_eq!(asks.len(), 5, "the control_response is not parsed");
        assert_eq!(waiting_permissions(&asks), ["b"]);
        assert_eq!(parse_matching(sh.log.iter(), &[""]).len(), 10);
        assert_eq!(last_logged_reply(&VecDeque::new()), None);
    }

    #[test]
    fn background_tasks_are_counted_and_outlive_the_log() {
        let list = |tasks: Value| json!({"type": "system", "subtype": "background_tasks_changed", "tasks": tasks});
        let mut sh = Shared::default();
        let tell = |sh: &mut Shared, mut ev: Value| {
            assert!(observe(sh, &ev));
            push_log(sh, &mut ev);
        };
        tell(
            &mut sh,
            list(json!([{"description": "dev server"}, {"description": "watch", "ambient": true}])),
        );
        assert_eq!(sh.background_tasks(), 1);
        assert_eq!(snapshot(&sh).events.len(), 1, "not twice");
        for _ in 0..LOG_CAP {
            tell(&mut sh, json!({"type": "x"}));
        }
        let events = snapshot(&sh).events;
        assert_eq!(events.len(), LOG_CAP + 1);
        assert!(events[0].get().contains("dev server"));
        tell(&mut sh, list(json!([])));
        assert_eq!(sh.background_tasks(), 0);
        assert_eq!(snapshot(&sh).events.len(), LOG_CAP);
    }

    #[test]
    fn a_snapshot_serializes_like_the_events_it_logged() {
        let mut sh = Shared::default();
        assert_eq!(
            serde_json::to_value(snapshot(&sh)).unwrap(),
            json!({"init": null, "events": [], "busy": false})
        );
        observe(
            &mut sh,
            &json!({"type": "control_response", "response": {
                "request_id": INIT_REQUEST_ID, "response": {"model": "m", "commands": ["a"]}}}),
        );
        let mut logged = Vec::new();
        for mut ev in [
            json!({"type": "assistant", "message": {"content": "hi \u{e9}\n\"q\""}}),
            json!({"type": "result", "at": 7}),
        ] {
            push_log(&mut sh, &mut ev);
            logged.push(ev);
        }
        sh.busy = true;
        let wire: Value =
            serde_json::from_str(&serde_json::to_string(&snapshot(&sh)).unwrap()).unwrap();
        assert_eq!(
            wire,
            json!({"init": {"model": "m", "commands": ["a"]}, "events": logged, "busy": true})
        );
    }

    #[test]
    fn observe_tracks_busy_and_init_and_skips_partials() {
        let mut sh = Shared::default();
        assert!(!observe(&mut sh, &json!({"type": "stream_event"})));
        assert!(observe(
            &mut sh,
            &json!({"type": "system", "subtype": "init"})
        ));
        assert!(sh.busy);
        assert!(observe(&mut sh, &json!({"type": "result"})));
        assert!(!sh.busy);
        let init = json!({"type": "control_response", "response": {
            "request_id": INIT_REQUEST_ID, "response": {"commands": []}}});
        assert!(!observe(&mut sh, &init));
        assert_eq!(
            sh.init.as_ref().map(|i| i.get()),
            Some(r#"{"commands":[]}"#)
        );
        let other = json!({"type": "control_response", "response": {"request_id": "x"}});
        assert!(observe(&mut sh, &other));
    }

    #[test]
    fn token_and_command_updates_stay_live_only_and_take_no_seq() {
        let mut sh = Shared::default();
        for subtype in ["thinking_tokens", "commands_changed"] {
            let ev = json!({"type": "system", "subtype": subtype, "commands": ["a"]});
            assert!(!observe(&mut sh, &ev), "{subtype}");
        }
        assert!(observe(
            &mut sh,
            &json!({"type": "system", "subtype": "status"})
        ));
        assert!(sh.log.is_empty());
        assert_eq!(sh.seq, 0);
    }

    #[test]
    fn transcript_images_come_only_from_tool_results() {
        let call = |id: &str, name: &str, input: Value| {
            json!({"type": "assistant", "message": {"content": [
                {"type": "tool_use", "id": id, "name": name, "input": input}]}})
        };
        let result = |id: &str, media_type: &str, data: &str| {
            json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": id, "content": [
                    {"type": "image", "source": {"type": "base64", "media_type": media_type, "data": data}}]}]}})
        };
        let read = |path: &str| json!({"file_path": path});
        let lines = [
            call("t1", "Read", read("/tmp/a.png")),
            result("t1", "image/png", "AAA"),
            call("t2", "Bash", json!({"command": "cat /tmp/b.png"})),
            result("t2", "image/png", "BASH"),
            call("t3", "Read", read("/tmp/a.png")),
            result("t3", "image/png", "BBB"),
            call("t4", "Read", read("/tmp/c.svg")),
            result("t4", "image/svg+xml", "SVG"),
            call("t5", "Read", read("/tmp/d.png")),
            result("t5", "image/png", "DDD"),
            call("t6", "Read", read("/tmp/d.png")),
            json!({"type": "api-request-blob",
                "message": call("t3", "Read", read("/tmp/a.png"))["message"]}),
        ];
        let path = std::env::temp_dir().join(format!("mandor-images-{}.jsonl", std::process::id()));
        let body: Vec<String> = lines.iter().map(Value::to_string).collect();
        std::fs::write(&path, body.join("\n") + "\n").unwrap();
        let data = |want| transcript_image(&path, want).map(|i| i.data);

        assert_eq!(data(ImageOf::ToolUse("t1")).as_deref(), Some("AAA"));
        assert_eq!(data(ImageOf::ReadOf("/tmp/a.png")).as_deref(), Some("BBB"));
        // Only a Read's own path counts, not one a command mentions.
        assert_eq!(data(ImageOf::ReadOf("/tmp/b.png")), None);
        assert_eq!(data(ImageOf::ReadOf("/etc/hosts")), None);
        assert_eq!(data(ImageOf::ToolUse("t2")).as_deref(), Some("BASH"));
        assert_eq!(data(ImageOf::ReadOf("/tmp/c.svg")), None);
        assert_eq!(data(ImageOf::ToolUse("missing")), None);
        assert_eq!(data(ImageOf::ToolUse("t6")), None);
        assert_eq!(
            data(ImageOf::ReadOf("/tmp/d.png")).as_deref(),
            Some("DDD"),
            "the latest Read has no image yet"
        );
        assert_eq!(
            data(ImageOf::ToolUse("t3")).as_deref(),
            Some("BBB"),
            "a copy of the call after its result hides nothing"
        );
        assert_eq!(
            transcript_image(&path, ImageOf::ToolUse("t3")).map(|i| i.media_type),
            Some("image/png".to_string())
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn stream_events_keep_only_what_clients_render() {
        let ids = json!({"type": "stream_event", "session_id": "s", "uuid": "u",
            "api_message_id": "m", "ttft_ms": 5, "parent_tool_use_id": null});
        let with = |event: Value| {
            let mut ev = ids.clone();
            ev["event"] = event;
            ev
        };
        let delta = json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "text_delta", "text": "hi"}});
        assert_eq!(
            trim_event(with(delta.clone())),
            json!({"type": "stream_event", "event": delta})
        );

        let start = with(json!({"type": "message_start",
            "message": {"id": "msg_1", "usage": {"input_tokens": 9}}}));
        assert_eq!(
            trim_event(start),
            json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": "msg_1"}}})
        );

        let mut sub = with(
            json!({"type": "message_delta", "usage": {"output_tokens": 3},
            "delta": {"stop_reason": "end_turn"}}),
        );
        sub["parent_tool_use_id"] = json!("toolu_1");
        assert_eq!(
            trim_event(sub),
            json!({"type": "stream_event", "parent_tool_use_id": "toolu_1",
                "event": {"type": "message_delta", "delta": {"stop_reason": "end_turn"}}})
        );

        let sig = with(json!({"type": "content_block_delta", "index": 1,
            "delta": {"type": "signature_delta", "signature": "x".repeat(500)}}));
        assert_eq!(
            trim_event(sig)["event"]["delta"],
            json!({"type": "signature_delta"})
        );
    }

    #[test]
    fn settings_replies_are_sent_and_logged_with_only_applied() {
        let mut sh = Shared::default();
        sh.settings_requests.insert("mandor_s".to_string());
        let reply = |rid: &str| {
            json!({"type": "control_response", "response": {
                "subtype": "success", "request_id": rid, "response": {
                    "applied": {"effort": "high"},
                    "effective": {"big": "x".repeat(1000)},
                    "sources": [{"big": "y".repeat(1000)}],
                    "served_settings_state": {}}}})
        };
        let mut live = reply("mandor_s");
        assert!(observe(&mut sh, &live));
        push_log(&mut sh, &mut live);
        let logged: Value = serde_json::from_str(sh.log[0].get()).unwrap();
        assert_eq!(
            logged,
            json!({"type": "control_response", "seq": 1, "at": live["at"], "response": {
                "subtype": "success", "request_id": "mandor_s",
                "response": {"applied": {"effort": "high"}}}})
        );
        assert_eq!(live, logged);
        assert!(sh.settings_requests.is_empty());

        let mut again = reply("mandor_s");
        push_log(&mut sh, &mut again);
        let mut unrelated = reply("mandor_other");
        push_log(&mut sh, &mut unrelated);
        for (raw, ev) in sh.log.iter().skip(1).zip([&again, &unrelated]) {
            assert_eq!(serde_json::from_str::<Value>(raw.get()).unwrap(), *ev);
        }

        sh.settings_requests.insert("mandor_err".to_string());
        let mut error = json!({"type": "control_response", "response": {
            "subtype": "error", "request_id": "mandor_err", "error": "nope"}});
        push_log(&mut sh, &mut error);
        assert_eq!(
            serde_json::from_str::<Value>(sh.log[3].get()).unwrap(),
            error
        );
        assert!(sh.settings_requests.is_empty());
    }

    #[test]
    fn a_finished_turn_says_its_first_reply_line() {
        let ok = |text: &str| json!({"type": "result", "subtype": "success", "result": text});
        let mut sh = Shared::default();
        assert_eq!(
            turn_done(&mut sh, &ok("\n  Done: tests pass.  \nDetails")).as_deref(),
            Some("Done: tests pass.")
        );
        let long = "é".repeat(DONE_TEXT_MAX + 5);
        let clipped = turn_done(&mut sh, &ok(&long)).unwrap();
        assert_eq!(clipped.chars().count(), DONE_TEXT_MAX + 1);
        assert!(clipped.ends_with('…'));

        push_log(
            &mut sh,
            &mut json!({"type": "assistant", "message": {"content": [
                {"type": "text", "text": "from the log"}]}}),
        );
        let bare = json!({"type": "result", "subtype": "success"});
        assert_eq!(turn_done(&mut sh, &bare).as_deref(), Some("from the log"));
        let limit = json!({"type": "result", "subtype": "success", "is_error": true,
            "api_error": "usage_limit_reached", "result": "You've hit your 5-hour limit"});
        assert_eq!(
            turn_done(&mut sh, &limit).as_deref(),
            Some("You've hit your 5-hour limit")
        );
        assert_eq!(
            turn_done(&mut Shared::default(), &bare).as_deref(),
            Some("Finished")
        );
        let failed = json!({"type": "result", "subtype": "error_max_turns", "is_error": true});
        assert_eq!(
            turn_done(&mut sh, &failed).as_deref(),
            Some("Stopped with an error")
        );
    }

    #[test]
    fn a_stopped_turn_or_open_prompt_sends_no_done() {
        let ok = json!({"type": "result", "subtype": "success", "result": "hi"});
        let mut sh = Shared {
            interrupted: true,
            ..Default::default()
        };
        assert_eq!(turn_done(&mut sh, &ok), None);
        assert!(!sh.interrupted, "a stop silences only its own turn");
        assert!(turn_done(&mut sh, &ok).is_some());

        push_log(
            &mut sh,
            &mut json!({"type": "control_request", "request_id": "p",
                        "request": {"subtype": "can_use_tool"}}),
        );
        assert_eq!(turn_done(&mut sh, &ok), None);
        push_log(
            &mut sh,
            &mut json!({"type": "mandor_resolved", "request_id": "p", "behavior": "allow"}),
        );
        assert!(turn_done(&mut sh, &ok).is_some());
    }

    fn batch(sh: &mut Shared, events: &[Value]) {
        let needs = events.iter().any(needs_you);
        for ev in events {
            if observe(sh, ev) {
                push_log(sh, &mut ev.clone());
            }
        }
        settle_batch(sh, needs);
    }

    #[test]
    fn questions_name_what_claude_asks() {
        let ask = |tool: &str, input: Value| {
            json!({"type": "control_request", "request_id": "r",
                "request": {"subtype": "can_use_tool", "tool_name": tool, "input": input}})
        };
        let q = json!({"questions": [{"question": "Which branch?"}]});
        assert_eq!(
            question_text(&ask("AskUserQuestion", q)).as_deref(),
            Some("Which branch?")
        );
        assert_eq!(
            question_text(&ask("AskUserQuestion", json!({}))).as_deref(),
            Some("Claude has a question")
        );
        assert_eq!(
            question_text(&ask("ExitPlanMode", json!({}))).as_deref(),
            Some("Plan ready for review")
        );
        assert_eq!(
            question_text(&ask("Bash", json!({"command": "ls"}))).as_deref(),
            Some("Needs permission to use Bash")
        );
        assert_eq!(question_text(&json!({"type": "result"})), None);
        let other = json!({"type": "control_request", "request": {"subtype": "interrupt"}});
        assert_eq!(question_text(&other), None);
    }

    #[test]
    fn status_follows_turns_and_permission_prompts() {
        let now = Instant::now();
        let mut sh = Shared::default();
        assert_eq!(sh.status(now), Status::Idle);
        sh.busy = true;
        settle_batch(&mut sh, false);
        assert_eq!(sh.status(now), Status::Working);

        let ask = json!({"type": "control_request", "request_id": "r1",
            "request": {"subtype": "can_use_tool", "tool_name": "Bash",
                "input": {"command": "ls"}}});
        batch(&mut sh, &[ask]);
        assert_eq!(sh.status(now), Status::NeedsAttention);
        sh.ack_attention(now);
        assert_eq!(sh.status(now), Status::Idle, "blocked on the answer");

        batch(
            &mut sh,
            &[json!({"type": "assistant", "message": {"content": []}})],
        );
        assert_eq!(sh.status(now), Status::Working);

        let other = json!({"type": "control_request", "request": {"subtype": "hook"}});
        assert!(!needs_you(&other));
        batch(&mut sh, &[json!({"type": "result", "subtype": "success"})]);
        assert_eq!(sh.status(now), Status::NeedsAttention);
        batch(&mut sh, &[json!({"type": "system", "subtype": "status"})]);
        assert_eq!(
            sh.status(now),
            Status::NeedsAttention,
            "idle output keeps it"
        );
        sh.ack_attention(now);
        assert_eq!(sh.status(now), Status::Idle);
    }

    #[test]
    fn log_text_reads_like_the_chat_view() {
        let log = [
            json!({"type": "mandor_user", "text": "fix it", "images": ["a"]}),
            json!({"type": "system", "subtype": "init"}),
            json!({"type": "assistant", "message": {"content": [
                {"type": "text", "text": "Looking.\n"},
                {"type": "tool_use", "name": "Read", "input": {"file_path": "/tmp/a.rs"}}
            ]}}),
            json!({"type": "assistant", "parent_tool_use_id": "t1",
                "message": {"content": [{"type": "text", "text": "subagent"}]}}),
            json!({"type": "control_request", "request": {"subtype": "can_use_tool",
                "tool_name": "Bash", "input": {"command": "cargo test\nmore"}}}),
            json!({"type": "mandor_resolved", "behavior": "allow"}),
            json!({"type": "mandor_peer", "from": "lead", "text": "merged\nmore"}),
            json!({"type": "mandor_bash", "command": "ls"}),
            json!({"type": "mandor_bash_output", "stdout": "a\nb\n", "stderr": ""}),
            json!({"type": "result", "subtype": "success", "result": "done"}),
            json!({"type": "result", "subtype": "error_max_turns", "is_error": true}),
        ];
        let expected = [
            "> [image] fix it",
            "",
            "Looking.",
            "",
            "[Read] /tmp/a.rs",
            "",
            "Permission request: [Bash] cargo test",
            "",
            "Allowed",
            "",
            "> Message from lead:",
            "merged",
            "more",
            "",
            "> ! ls",
            "",
            "a",
            "b",
            "",
            "Error: error_max_turns",
        ]
        .join("\n");
        assert_eq!(log_text(log.iter(), 400), expected);
        assert_eq!(log_text(log.iter(), 3), "b\n\nError: error_max_turns");
        assert_eq!(log_text([].iter(), 10), "");
    }

    #[test]
    fn echoes_and_turn_starts_deliver_queued_messages() {
        let echo = |text: &str| {
            json!({"type": "user", "isReplay": true,
                   "message": {"content": [{"type": "image"}, {"type": "text", "text": text}]}})
        };
        let init = json!({"type": "system", "subtype": "init"});
        let mut sh = Shared::default();
        for (id, t) in [(1, "first"), (2, "/cost"), (3, "second"), (4, "/compact")] {
            sh.queued.push_back((id, t.to_string(), String::new()));
        }

        assert_eq!(take_delivered(&mut sh, &init), None);
        assert_eq!(take_delivered(&mut sh, &echo("unknown")), None);
        let tool_result = json!({"type": "user", "isReplay": true, "parent_tool_use_id": "t",
                                 "message": {"content": [{"type": "text", "text": "second"}]}});
        assert_eq!(take_delivered(&mut sh, &tool_result), None);

        // An echo also settles the unechoed slash command queued before it.
        assert_eq!(
            take_delivered(&mut sh, &echo("second")),
            Some(json!({"type": "mandor_delivered", "ids": [1, 2, 3]}))
        );
        assert_eq!(
            take_delivered(&mut sh, &init),
            Some(json!({"type": "mandor_delivered", "ids": [4]}))
        );
        assert!(sh.queued.is_empty());

        sh.queued.push_back((5, String::new(), String::new()));
        let images_only = json!({"type": "user", "isReplay": true,
                                 "message": {"content": [{"type": "image"}]}});
        assert_eq!(
            take_delivered(&mut sh, &images_only),
            Some(json!({"type": "mandor_delivered", "ids": [5]}))
        );
        assert!(!is_echo(
            &json!({"type": "user", "message": {"content": "x"}})
        ));
    }

    #[test]
    fn an_echo_delivers_the_message_it_names() {
        let echo = |uuid: &str, text: &str| json!({"type": "user", "isReplay": true, "uuid": uuid, "message": {"content": text}});
        let mut sh = Shared {
            turn_uuid: Some("u0".into()),
            ..Default::default()
        };
        for (id, text) in [(1, "same"), (2, "/cost"), (3, "same"), (4, "last")] {
            sh.queued.push_back((id, text.into(), format!("u{id}")));
        }
        let mut ids = |uuid: &str, text: &str| {
            let told = take_delivered(&mut sh, &echo(uuid, text));
            told.map(|ev| ev["ids"].clone())
        };
        assert_eq!(ids("u0", "same"), None, "it started the turn");
        assert_eq!(ids("u4", "last"), Some(json!([4])), "the others still wait");
        assert_eq!(ids("u1", "same"), Some(json!([1])));
        // claude puts messages together that waited for the same turn.
        assert_eq!(ids("u3", "same\nsame"), Some(json!([3])));
        assert_eq!(sh.queued.len(), 1);
    }

    #[test]
    fn a_waiting_message_is_on_the_disk_until_claude_has_it() {
        let dir = std::env::temp_dir().join(format!("mandor-waiting-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut sh = Shared {
            unsent_folder: Some(dir.clone()),
            ..Default::default()
        };
        for (id, uuid) in [(1, "u1"), (2, "u2"), (3, "u3")] {
            sh.queued.push_back((id, "x".into(), uuid.into()));
        }
        let picture = ChatImage {
            media_type: "image/png".into(),
            data: "ZnVsbA==".into(),
            thumb: None,
        };
        sh.queued_images.insert("u3".into(), vec![picture]);
        keep_waiting(&mut sh, 0);
        let kept = |uuid: &str| crate::unsent::is_kept(Some(&dir), uuid);
        assert!(kept("u1") && kept("u2") && kept("u3"));

        let echo = json!({"type": "user", "isReplay": true, "uuid": "u1",
            "message": {"content": "x"}});
        take_delivered(&mut sh, &echo);
        assert!(!kept("u1") && kept("u2"));
        let withdrawn = json!({"type": "control_response", "response": {"subtype": "success",
            "request_id": "r", "response": {"cancelled": true, "message_uuid": "u2"}}});
        forget_withdrawn(&mut sh, &withdrawn);
        assert!(!kept("u2") && kept("u3"));
        sh.queued.clear();
        prune_waiting(&mut sh, vec!["u3".into()]);
        assert!(!dir.exists(), "nothing is left on the disk");
    }

    #[test]
    fn a_confirmed_withdrawal_leaves_the_queue() {
        let mut sh = Shared::default();
        sh.queued.push_back((1, "a".into(), "u1".into()));
        sh.queued.push_back((2, "b".into(), "u2".into()));
        let answer = |cancelled: bool, uuid: &str| {
            json!({"type": "control_response", "response": {"subtype": "success",
                   "request_id": "r", "response": {"cancelled": cancelled, "message_uuid": uuid}}})
        };

        forget_withdrawn(&mut sh, &answer(false, "u1"));
        forget_withdrawn(&mut sh, &json!({"type": "user", "message_uuid": "u1"}));
        assert_eq!(sh.queued.len(), 2);

        forget_withdrawn(&mut sh, &answer(true, "u1"));
        assert_eq!(
            sh.queued.iter().map(|(id, _, _)| *id).collect::<Vec<_>>(),
            [2]
        );
    }

    #[test]
    fn last_reply_is_the_newest_top_level_text() {
        let reply = |content: Value| json!({"type": "assistant", "message": {"content": content}});
        let events = [
            reply(json!([{"type": "text", "text": "first"}])),
            reply(json!([
                {"type": "text", "text": "second"},
                {"type": "text", "text": "third"},
                {"type": "text", "text": "  "},
            ])),
            json!({"type": "assistant", "parent_tool_use_id": "t1",
                   "message": {"content": [{"type": "text", "text": "sub-agent"}]}}),
            reply(json!([{"type": "tool_use", "name": "Bash"}])),
            json!({"type": "user", "message": {"content": "question"}}),
        ];
        assert_eq!(last_reply(events.iter()).as_deref(), Some("third"));
        let plain = [reply(json!("plain")), reply(json!(" "))];
        assert_eq!(last_reply(plain.iter()).as_deref(), Some("plain"));
        let top = [json!({"type": "assistant", "parent_tool_use_id": null,
                          "message": {"content": "top"}})];
        assert_eq!(last_reply(top.iter()).as_deref(), Some("top"));
        assert_eq!(last_reply([].iter()), None);
    }

    #[test]
    fn a_question_is_open_until_it_is_answered() {
        let mut sh = Shared::default();
        assert!(!sh.unanswered());
        push_log(
            &mut sh,
            &mut json!({"type": "control_request", "request_id": "a",
                "request": {"subtype": "can_use_tool", "tool_name": "Bash"}}),
        );
        // An agent that goes on beside it answers nothing.
        push_log(&mut sh, &mut json!({"type": "assistant", "message": {}}));
        assert!(sh.unanswered());
        push_log(
            &mut sh,
            &mut json!({"type": "mandor_resolved", "request_id": "a"}),
        );
        assert!(!sh.unanswered());
    }

    #[test]
    fn waiting_permissions_drop_answered_and_cancelled() {
        let ask = |id: &str, subtype: &str| {
            json!({"type": "control_request", "request_id": id,
                   "request": {"subtype": subtype}})
        };
        let log = [
            ask("a", "can_use_tool"),
            ask("b", "can_use_tool"),
            ask("c", "can_use_tool"),
            ask("d", "mcp_status"),
            ask("a", "can_use_tool"),
            json!({"type": "mandor_resolved", "request_id": "a", "behavior": "allow"}),
            json!({"type": "control_cancel_request", "request_id": "c"}),
        ];
        assert_eq!(waiting_permissions(&log), ["b"]);
    }

    #[test]
    fn a_compaction_waits_for_the_user_and_claude() {
        let mut sh = Shared {
            busy: true,
            ..Default::default()
        };
        sh.compaction.ask("", "", true).unwrap();
        let end = json!({"type": "result", "subtype": "success"});
        sh.compaction.heard(&end, Some(true));
        assert_eq!(sh.own_due(), None, "claude is busy");
        sh.busy = false;
        sh.queued.push_back((1, "wait".into(), "u1".into()));
        assert_eq!(sh.own_due(), None, "the user's message goes first");
        sh.queued.clear();
        let mut asks = json!({"type": "control_request", "request_id": "p",
            "request": {"subtype": "can_use_tool"}});
        push_log(&mut sh, &mut asks);
        assert_eq!(sh.own_due(), None, "a question is open");
        let mut answer = json!({"type": "mandor_resolved", "request_id": "p"});
        push_log(&mut sh, &mut answer);
        assert!(sh.own_due().is_some());
    }

    #[test]
    fn queued_images_last_only_while_queued() {
        let img = || ChatImage {
            media_type: "image/png".into(),
            data: "ZnVsbA==".into(),
            thumb: None,
        };
        let mut sh = Shared::default();
        sh.queued.push_back((1, "a".into(), "u1".into()));
        sh.queued.push_back((2, "b".into(), "u2".into()));
        sh.queued_images.insert("u1".into(), vec![img()]);
        sh.queued_images.insert("u2".into(), vec![img()]);

        let withdrawn = json!({"type": "control_response", "response": {"subtype": "success",
            "request_id": "r", "response": {"cancelled": true, "message_uuid": "u2"}}});
        forget_withdrawn(&mut sh, &withdrawn);
        assert!(!sh.queued_images.contains_key("u2"));
        assert!(sh.queued_images.contains_key("u1"));

        let echo = json!({"type": "user", "isReplay": true,
            "message": {"role": "user", "content": "a"}});
        assert!(take_delivered(&mut sh, &echo).is_some());
        assert!(sh.queued_images.is_empty());
    }

    #[test]
    fn new_uuid_is_a_version_4_uuid() {
        let u = new_uuid();
        let parts: Vec<&str> = u.split('-').collect();
        assert_eq!(
            parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
            [8, 4, 4, 4, 12]
        );
        assert!(u.chars().all(|c| c == '-' || c.is_ascii_hexdigit()));
        assert!(parts[2].starts_with('4'));
        assert!("89ab".contains(&parts[3][..1]));
        assert_ne!(u, new_uuid());
    }

    fn transcript(name: &str, lines: &[Value]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mandor-chat-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn history_keeps_conversation_and_stops_at_the_offset() {
        let user = json!({"type": "user", "timestamp": "2026-11-30T09:15:00.000Z",
            "message": {"role": "user", "content": "hi"}});
        let noise = json!({"type": "file-history-snapshot"});
        let side = json!({"type": "assistant", "isSidechain": true, "message": {}});
        let meta = json!({"type": "user", "isMeta": true, "message": {"content": "m"}});
        let summary =
            json!({"type": "user", "isCompactSummary": true, "message": {"content": "s"}});
        let later = json!({"type": "assistant", "message": {"content": "later"}});
        let path = transcript(
            "offset.jsonl",
            &[user.clone(), noise, side, meta, summary, later.clone()],
        );
        let all = read_history(&path, None);
        assert_eq!(all.len(), 4);
        assert_eq!(all[0]["message"]["content"], "hi");
        assert_eq!(all[0]["timestamp"], "2026-11-30T09:15:00.000Z");
        assert!(all[1].get("timestamp").is_none());
        assert_eq!(all[1]["isMeta"], true);
        assert_eq!(all[2]["isCompactSummary"], true);
        assert!(all[2].get("isMeta").is_none());

        let before_later =
            std::fs::metadata(&path).unwrap().len() - later.to_string().len() as u64 - 1;
        let early = read_history(&path, Some(before_later));
        assert_eq!(early.len(), 3);
        assert!(read_history(&path, Some(0)).is_empty());
    }

    #[test]
    fn messages_from_other_sessions_become_peer_events() {
        let origin = |from: &str| json!({"kind": "peer", "from": from, "name": "lead", "body": "merged\nmore"});
        let card = json!({"type": "mandor_peer", "from": "lead", "text": "merged\nmore"});

        // Live, both when idle and during a turn.
        let live = json!({"type": "user", "isReplay": true, "isSynthetic": true,
            "message": {"content": "<cross-session-message>"}, "origin": origin("uds:/run/a.sock")});
        assert_eq!(peer_event(&live), Some(card.clone()));

        let result = json!({"type": "result", "subtype": "success",
            "origin": origin("uds:/run/a.sock")});
        assert_eq!(peer_event(&result), None);

        let mut unnamed = live.clone();
        unnamed["origin"].as_object_mut().unwrap().remove("name");
        assert_eq!(peer_event(&unnamed).unwrap()["from"], "another session");

        let started_turn = json!({"type": "user", "isMeta": true,
            "timestamp": "2026-11-30T09:15:00.000Z",
            "message": {"content": "wrapped"}, "origin": origin("bridge:session_1")});
        let queued = |from: &str| {
            json!({"type": "attachment",
                "attachment": {"type": "queued_command", "prompt": "p", "origin": origin(from)}})
        };
        let subagent = json!({"type": "user", "isMeta": true,
            "message": {"content": "report"}, "origin": origin("a252a7f1")});
        let typed = json!({"type": "user", "origin": {"kind": "human"},
            "message": {"content": "hi"}});
        let other = json!({"type": "attachment", "attachment": {"type": "file"}});
        let path = transcript(
            "peers.jsonl",
            &[
                started_turn,
                queued("uds:/run/a.sock"),
                queued("a252a7f1"),
                subagent,
                typed,
                other,
            ],
        );
        let all = read_history(&path, None);
        let mut dated = card.clone();
        dated["timestamp"] = json!("2026-11-30T09:15:00.000Z");
        assert_eq!(all.len(), 4);
        assert_eq!(all[0], dated);
        assert_eq!(all[1], card);
        assert_eq!(all[2]["isMeta"], true);
        assert_eq!(all[3]["message"]["content"], "hi");
    }

    #[test]
    fn history_is_capped_to_the_newest_entries() {
        let lines: Vec<Value> = (0..HISTORY_CAP + 5)
            .map(|i| json!({"type": "user", "message": {"content": i.to_string()}}))
            .collect();
        let path = transcript("cap.jsonl", &lines);
        let out = read_history(&path, None);
        assert_eq!(out.len(), HISTORY_CAP);
        assert_eq!(out[0]["message"]["content"], "5");
    }

    #[test]
    fn last_reply_reads_the_transcript_back_from_the_offset() {
        let said = |text: &str| json!({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}});
        let big = json!({"type": "user", "message": {"content": "x".repeat(700 * 1024)}});
        let lines = [
            json!({"type": "user", "message": {"content": "hi"}}),
            said("early"),
            big.clone(),
            said("reply"),
            json!({"type": "assistant", "isSidechain": true, "message": {"content": "side"}}),
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "Bash"}]}}),
            json!({"type": "user", "message": {"content": [{"type": "assistant", "text": "nested"}]}}),
            big,
            said("after the offset"),
        ];
        let path = transcript("reply.jsonl", &lines);
        let len = std::fs::metadata(&path).unwrap().len();
        let until = len - lines[8].to_string().len() as u64 - 1;
        let old = |until| last_reply(read_history(&path, Some(until)).iter());
        for at in [len, until, until - 1, 0] {
            assert_eq!(transcript_last_reply(&path, at), old(at), "until {at}");
        }
        assert_eq!(
            transcript_last_reply(&path, until).as_deref(),
            Some("reply"),
            "found behind a line longer than the first window"
        );
        assert_eq!(
            transcript_last_reply(&path, len + 99).as_deref(),
            Some("after the offset")
        );

        let quiet = transcript("quiet.jsonl", &lines[..1]);
        assert_eq!(transcript_last_reply(&quiet, u64::MAX), None);
        assert_eq!(
            transcript_last_reply(Path::new("/nonexistent/x.jsonl"), 9),
            None
        );
    }

    #[test]
    fn history_of_a_missing_transcript_is_empty() {
        assert!(read_history(Path::new("/nonexistent/x.jsonl"), None).is_empty());
    }

    #[test]
    fn logged_events_keep_what_clients_read() {
        let known = to_raw_value(&json!({"commands": [{"name": "x"}]})).unwrap();
        let slim = |mut ev: Value| {
            slim_logged_event(&mut ev, Some(&known));
            ev
        };
        let init = json!({"type": "system", "subtype": "init", "cwd": "/w", "model": "m",
            "permissionMode": "plan", "mcp_servers": [{"name": "a", "status": "connected"}],
            "slash_commands": ["x"], "tools": ["Bash"], "session_id": "s", "uuid": "u"});
        let kept = json!({"type": "system", "subtype": "init", "cwd": "/w", "model": "m",
            "permissionMode": "plan", "mcp_servers": [{"name": "a", "status": "connected"}]});
        assert_eq!(slim(init.clone()), kept);
        let mut early = init;
        slim_logged_event(&mut early, None);
        assert_eq!(
            early["slash_commands"],
            json!(["x"]),
            "the only list so far"
        );

        let end = |subtype: &str, error: bool| {
            slim(
                json!({"type": "result", "subtype": subtype, "is_error": error,
                "result": "why", "num_turns": 3, "usage": {"input_tokens": 1}, "uuid": "u"}),
            )
        };
        assert_eq!(
            end("success", false),
            json!({"type": "result", "subtype": "success", "is_error": false, "num_turns": 3})
        );
        for failed in [end("success", true), end("error_max_turns", false)] {
            assert_eq!(failed["result"], "why");
        }

        let call =
            json!({"type": "tool_use", "id": "t", "name": "Bash", "input": {"command": "ls"}});
        let thought = json!({"type": "thinking", "thinking": "hm"});
        let says = |parent: Value| {
            slim(
                json!({"type": "assistant", "parent_tool_use_id": parent, "request_id": "r",
                "session_id": "s", "message": {"id": "m", "role": "assistant", "model": "m",
                    "stop_reason": null, "content": [thought, call]}}),
            )
        };
        assert_eq!(
            says(Value::Null),
            json!({"type": "assistant", "message": {"id": "m", "role": "assistant",
                "content": [thought, call]}})
        );
        let agents = says(json!("p"));
        assert_eq!(agents["parent_tool_use_id"], "p");
        assert_eq!(
            agents["message"]["content"],
            json!([{"type": "thinking"}, call])
        );

        let result = json!([{"type": "tool_result", "tool_use_id": "t", "content": "out"}]);
        let got = |ev: Value| slim(ev)["message"]["content"].clone();
        let user = |parent: Value| {
            json!({"type": "user", "parent_tool_use_id": parent,
            "message": {"content": result}})
        };
        assert_eq!(got(user(Value::Null)), result);
        assert_eq!(
            got(user(json!("p"))),
            json!([{"type": "tool_result", "tool_use_id": "t"}])
        );
        let synthetic =
            json!({"type": "user", "isSynthetic": true, "message": {"content": "a skill"}});
        assert_eq!(got(synthetic.clone()), "");
        let mut replay = synthetic;
        replay["isReplay"] = json!(true);
        assert_eq!(got(replay), "a skill");

        for own in [
            json!({"type": "mandor_user", "uuid": "u", "text": "hi", "at": 1}),
            json!({"type": "control_request", "request_id": "r", "uuid": "u"}),
            json!({"type": "system", "subtype": "status", "uuid": "u"}),
        ] {
            assert_eq!(slim(own.clone()), own);
        }
    }

    #[test]
    fn the_log_is_limited_in_size_and_keeps_open_questions_and_tasks() {
        let mut sh = Shared::default();
        let tell = |sh: &mut Shared, mut ev: Value| {
            if observe(sh, &ev) {
                push_log(sh, &mut ev);
            }
        };
        let ask = |id: &str| {
            json!({"type": "control_request", "request_id": id,
                "request": {"subtype": "can_use_tool", "tool_name": "Bash"}})
        };
        tell(&mut sh, ask("open"));
        tell(&mut sh, ask("answered"));
        tell(
            &mut sh,
            json!({"type": "system", "subtype": "background_tasks_changed",
            "tasks": [{"description": "dev server"}]}),
        );
        tell(&mut sh, ask("later"));
        tell(
            &mut sh,
            json!({"type": "mandor_resolved", "request_id": "answered", "behavior": "allow"}),
        );
        let big = json!({"type": "assistant", "message": {"content": "x".repeat(1 << 20)}});
        for _ in 0..20 {
            tell(&mut sh, big.clone());
        }
        let held: usize = sh.log.iter().map(|ev| ev.get().len()).sum();
        assert!(
            held <= LOG_BYTES + 6 * 200 && sh.log.len() == 7,
            "{}",
            sh.log.len()
        );
        assert_eq!(sh.asked(), ["open", "later"]);

        let events = sent(&sh);
        let seqs: Vec<_> = events
            .iter()
            .map(|ev| ev["seq"].as_u64().unwrap())
            .collect();
        assert_eq!(
            seqs[..4],
            [1, 3, 4, 19],
            "in order, without the one answered"
        );
        assert!(seqs.is_sorted());

        tell(
            &mut sh,
            json!({"type": "mandor_resolved", "request_id": "open", "behavior": "allow"}),
        );
        assert_eq!(sh.asked(), ["later"]);
        for _ in 0..20 {
            tell(&mut sh, big.clone());
        }
        assert_eq!(sh.asked(), ["later"], "the answer was dropped too");
    }

    /// The events a client gets that opens the session now.
    fn sent(sh: &Shared) -> Vec<Value> {
        let events = snapshot(sh).events;
        let parse = |ev: &Arc<RawValue>| serde_json::from_str(ev.get()).unwrap();
        events.iter().map(parse).collect()
    }

    #[test]
    fn one_huge_event_does_not_drive_out_the_others() {
        let mut sh = Shared::default();
        let small = json!({"type": "assistant", "message": {"content": "small"}});
        for _ in 0..50 {
            push_log(&mut sh, &mut small.clone());
        }
        let picture = "x".repeat(LOG_BYTES + 1);
        push_log(
            &mut sh,
            &mut json!({"type": "mandor_user", "text": "", "images": [picture]}),
        );
        push_log(&mut sh, &mut small.clone());
        assert_eq!(sh.log.len(), 52);
        for _ in 0..20 {
            push_log(
                &mut sh,
                &mut json!({"type": "assistant", "message": picture}),
            );
        }
        assert_eq!((sh.log.len(), sh.log_bytes), (7, 7 * EVENT_BYTES));
        push_log(&mut sh, &mut small.clone());
        assert_eq!(sh.log.len(), 7);
    }

    #[test]
    fn what_still_holds_outlives_the_log() {
        let mut sh = Shared::default();
        let reply = |body: Value| {
            json!({"type": "control_response", "response": {
            "request_id": "r", "subtype": "success", "response": body}})
        };
        let message = |n: u64| json!({"type": "mandor_user", "queued": n, "uuid": format!("u{n}"), "text": "wait"});
        let status = |more: Value| {
            let mut ev = json!({"type": "system", "subtype": "status"});
            ev.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            ev
        };
        let before = [
            json!({"type": "mandor_user", "text": "first"}),
            json!({"type": "mandor_user", "text": "last"}),
            json!({"type": "system", "subtype": "init", "model": "old"}),
            json!({"type": "system", "subtype": "init", "model": "new"}),
            status(json!({"permissionMode": "plan", "status": "compacting"})),
            status(json!({"status": null})),
            reply(json!({"applied": {"effort": "high"}})),
            reply(json!({"contextUsage": {"percentage": 40}})),
            reply(json!({"mcpServers": [{"name": "a"}]})),
            message(1),
            message(2),
            message(3),
            message(4),
            json!({"type": "mandor_delivered", "ids": [1]}),
            reply(json!({"cancelled": true, "message_uuid": "u2"})),
        ];
        let kept: Vec<Value> = [1, 3, 4, 5, 6, 7, 8, 11, 12]
            .iter()
            .map(|i| before[*i].clone())
            .collect();
        for mut ev in before {
            push_log(&mut sh, &mut ev);
        }
        for _ in 0..LOG_CAP - 1 {
            push_log(&mut sh, &mut json!({"type": "x"}));
        }
        // Its message stays, as this is where it comes in.
        push_log(
            &mut sh,
            &mut json!({"type": "mandor_delivered", "ids": [3]}),
        );
        let all = sent(&sh);
        let seqs: Vec<_> = all.iter().map(|ev| ev["seq"].as_u64().unwrap()).collect();
        assert!(seqs.is_sorted_by(|a, b| a < b), "a client skips the rest");
        let dropped = all[..all.len() - LOG_CAP].iter().cloned().map(|mut ev| {
            let fields = ev.as_object_mut().unwrap();
            fields.retain(|k, _| k != "seq" && k != "at");
            ev
        });
        assert_eq!(dropped.collect::<Vec<_>>(), kept);
        for _ in 0..LOG_CAP {
            push_log(&mut sh, &mut json!({"type": "x"}));
        }
        let queued: Vec<_> = sent(&sh)
            .iter()
            .filter_map(|ev| ev["queued"].as_u64())
            .collect();
        assert_eq!(queued, [4]);
    }

    #[test]
    fn history_leaves_room_for_the_log_of_a_running_session() {
        let line = json!({"type": "assistant", "message": {"content": "x".repeat(1 << 19)}});
        let path = transcript("room.jsonl", &vec![line; 30]);
        let size = |until| read_history(&path, until).len();
        assert_eq!(size(Some(u64::MAX)), 3);
        assert_eq!(size(None), 17);
        let huge = json!({"type": "user", "message": {"content": "x".repeat(OPENED_BYTES)}});
        let small = json!({"type": "user", "message": {"content": "hi"}});
        let path = transcript("huge.jsonl", &[small.clone(), huge, small]);
        assert_eq!(read_history(&path, Some(u64::MAX)).len(), 3);
    }

    /// Letters that don't repeat, as compression would make nothing of those that do.
    fn words(seed: &mut u64, length: usize) -> String {
        let mut out = String::with_capacity(length + 12);
        while out.len() < length {
            *seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let word = *seed >> 40;
            out.push_str(
                [
                    "the ", "let ", "value ", "self.", "return ", "// ", "\n    ", "fn ",
                ][(word & 7) as usize],
            );
            out.extend(
                (0..2 + (word >> 3 & 7)).map(|i| (b'a' + (word >> (6 + i * 2)) as u8 % 26) as char),
            );
            out.push(' ');
        }
        out.truncate(length);
        out
    }

    /// The transcript and the events of a made-up session of more than a day, as claude writes them.
    fn long_session() -> (Vec<Value>, Vec<Value>) {
        let mut seed = 7;
        let seed = &mut seed;
        let ids = |ev: &mut Value| {
            ev["session_id"] = json!("5f0c1a52-7f3e-4b57-9d57-0a8f5c1f2b11");
            ev["uuid"] = json!(new_uuid());
        };
        let says = |n: usize, parent: Option<&str>, block: Value| {
            let mut ev = json!({"type": "assistant", "parent_tool_use_id": parent,
                "request_id": format!("req_{n:024}"),
                "message": {"id": format!("msg_{n:024}"), "type": "message", "role": "assistant",
                    "model": "claude-opus-5-6", "stop_reason": null, "stop_sequence": null,
                    "stop_details": null, "context_management": null,
                    "usage": {"input_tokens": 1, "output_tokens": 2}, "content": [block]}});
            ids(&mut ev);
            ev
        };
        let result = |id: &str, parent: Option<&str>, text: String| {
            let mut ev = json!({"type": "user", "parent_tool_use_id": parent,
                "timestamp": "2026-11-30T09:15:00.000Z", "tool_use_result": {"stdout": text},
                "message": {"role": "user", "content": [{"type": "tool_result",
                    "tool_use_id": id, "is_error": false, "content": text}]}});
            ids(&mut ev);
            ev
        };
        let history = (0..300).flat_map(|n| {
            let id = format!("toolu_h{n:022}");
            let call = json!({"type": "tool_use", "id": id, "name": "Bash",
                "input": {"command": words(seed, 300), "description": words(seed, 40)}});
            [says(n, None, call), result(&id, None, words(seed, 1900))]
        });
        let history = history.map(|mut ev| {
            ev["timestamp"] = json!("2026-11-30T09:15:00.000Z");
            ev
        });
        let history = history.collect();
        let list = |seed: &mut u64, n: usize, length| -> Vec<_> {
            (0..n).map(|_| words(seed, length)).collect()
        };
        let servers: Vec<_> = (0..20)
            .map(|n| json!({"name": format!("server {n}"), "status": "connected"}))
            .collect();
        let mut init = json!({"type": "system", "subtype": "init", "cwd": "/w",
            "model": "claude-opus-5-6", "permissionMode": "auto", "mcp_servers": servers,
            "tools": list(seed, 260, 44), "slash_commands": list(seed, 90, 22),
            "skills": list(seed, 90, 22), "agents": list(seed, 10, 20), "plugins": list(seed, 10, 80)});
        let mut events = Vec::new();
        for turn in 0..146 {
            events.push(json!({"type": "mandor_user", "text": words(seed, 200),
                "images": [format!("data:image/jpeg;base64,{}", words(seed, 5500))]}));
            ids(&mut init);
            events.push(init.clone());
            let agent = format!("toolu_a{turn:022}");
            for n in 0..14 {
                let id = format!("toolu_{:024}", turn * 100 + n);
                // One turn in five has an agent do part of the work.
                let in_agent = (turn % 5 == 0 && n > 4).then_some(agent.as_str());
                let block = match n {
                    4 => json!({"type": "tool_use", "id": agent, "name": "Agent",
                        "input": {"description": "look", "prompt": words(seed, 900)}}),
                    _ if n % 4 == 1 => {
                        json!({"type": "tool_use", "id": id, "name": "Edit", "input": {
                        "file_path": "/w/src/a.rs", "old_string": words(seed, 500),
                        "new_string": words(seed, 700)}})
                    }
                    _ => json!({"type": "tool_use", "id": id, "name": "Bash",
                        "input": {"command": words(seed, 250)}}),
                };
                events.push(says(turn * 100 + n, in_agent, block));
                let length = [300, 600, 2100, 2900][n % 4];
                if n != 4 {
                    events.push(result(&id, in_agent, words(seed, length)));
                }
            }
            events.push(result(&agent, None, words(seed, 1500)));
            for n in 0..2 {
                let text = json!({"type": "text", "text": words(seed, 900)});
                events.push(says(turn * 100 + 50 + n, None, text));
            }
            let mut end = json!({"type": "result", "subtype": "success", "is_error": false,
                "result": words(seed, 1500), "duration_ms": 81234, "num_turns": 9,
                "total_cost_usd": 1.25, "permission_denials": [],
                "usage": {"input_tokens": 1, "iterations": [], "detail": words(seed, 900)},
                "modelUsage": {"claude-opus-5-6": {"detail": words(seed, 900)}}});
            ids(&mut end);
            events.push(end);
        }
        (history, events)
    }

    #[test]
    fn a_long_session_is_sent_much_smaller() {
        let (history, events) = long_session();
        let path = transcript("long.jsonl", &history);
        let init = json!({"commands": [{"name": "review", "description": "Look"}]});
        let mut whole = Vec::new();
        let mut sh = Shared {
            init: Some(to_raw_value(&init).unwrap().into()),
            ..Default::default()
        };
        let mut logging = Duration::ZERO;
        for ev in events {
            let mut ev = trim_event(ev);
            let mut before = ev.clone();
            before["seq"] = json!(whole.len() + 1);
            before["at"] = json!(now_ms());
            whole.push(before);
            if observe(&mut sh, &ev) {
                let began = Instant::now();
                slim_logged_event(&mut ev, sh.init.as_deref());
                push_log(&mut sh, &mut ev);
                logging += began.elapsed();
            }
        }
        let opened = |history: Vec<Value>, events: Value| {
            json!({"history": history, "unsent": [],
                "snapshot": {"init": init, "events": events, "busy": false}})
            .to_string()
        };
        let old: Vec<_> = history
            .iter()
            .map(|h| trim_event(json!({"type": h["type"], "timestamp": h["timestamp"], "message": h["message"]})))
            .collect();
        let before = opened(old, json!(whole));
        let now = serde_json::to_value(snapshot(&sh).events).unwrap();
        let now = opened(read_history(&path, Some(u64::MAX)), now);
        if let Ok(folder) = std::env::var("MANDOR_LONG_SESSION") {
            std::fs::write(format!("{folder}/before.json"), &before).unwrap();
            std::fs::write(format!("{folder}/now.json"), &now).unwrap();
        }
        println!(
            "{} events, logged in {logging:?}, {} bytes, now {}",
            whole.len(),
            before.len(),
            now.len()
        );
        assert!(now.len() * 5 <= before.len() * 3);
    }
}
