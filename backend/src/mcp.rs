//! Session tools for claude: a minimal MCP server (Streamable HTTP, JSON
//! responses only) that every Mandor-spawned `claude` is pointed at through
//! `--mcp-config`. It lets one session create another in a group, message it,
//! and list sessions, so a session can hand work over or coordinate others.
//!
//! The server listens on loopback only, on its own port (the remote server is
//! optional and may be LAN-bound). Each PTY gets a fresh random key, sent as a
//! bearer token, which identifies the calling session. Every tool runs in the
//! backend, from the store and the live sessions' runtimes, so they work with
//! no window open: `list_sessions` and `read_session` here, the ones that
//! change sessions in `session_tools.rs`.

use std::net::SocketAddr;
use std::sync::OnceLock;
use std::time::Instant;

use crate::app::App;
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use serde::Serialize;
use serde_json::{json, Value};

use crate::chat::ChatState;
use crate::pty::PtyState;
use crate::runtime::RuntimeHandle;
use crate::session_tools::{Caller, Settings, OWN_ONLY, OWN_TOOL};
use crate::store::{GroupRecord, SessionRecord, StoreState, StoreView};

static PORT: OnceLock<u16> = OnceLock::new();

const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];
pub(crate) const READ_TOOLS: &[&str] = &["list_sessions", "read_session"];

const INSTRUCTIONS: &str = "You are running inside Mandor, a desktop app that hosts several \
claude sessions side by side, organised into groups (usually one per repository). Use \
create_session to hand work to a new session in another group (for example a frontend \
counterpart of backend work) or to spawn sub-sessions as a coordinator: its prompt must be \
self-contained, because the new session starts with no knowledge of this conversation. \
Messages from other sessions arrive as user turns starting with [Mandor: message from \
session ...]; answer them with send_message, not in your own reply. send_message only reaches \
a running session: start a suspended or not-running one first with resume_session. \
suspend_session stops an idle session to free its memory, keeping it resumable. \
close_session removes idle or stopped sessions, once the user approves it (unless they \
turned approval off). compact_session shortens your own conversation after a finished piece of \
work. Every other tool also takes machine, to act on another computer running \
Mandor (list_sessions names them); creating or closing sessions there asks the user first.";

/// A fresh per-PTY key: 32 random bytes, hex.
pub fn new_key() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("OS random source");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The environment variable holding a session's key. It stays out of the
/// command line, which other local users can read; claude substitutes it into
/// the header itself.
pub const KEY_ENV: &str = "MANDOR_MCP_KEY";

/// The `--mcp-config` JSON for Mandor's sessions, or None while the server isn't
/// up (claude then simply runs without the tools).
pub fn mcp_config() -> Option<String> {
    let port = PORT.get()?;
    Some(
        json!({
            "mcpServers": {
                "mandor": {
                    "type": "http",
                    "url": format!("http://127.0.0.1:{port}/mcp"),
                    "headers": { "Authorization": format!("Bearer ${{{KEY_ENV}}}") },
                    // Without it claude gives up after a minute.
                    "timeout": crate::session_tools::TOOL_TIMEOUT.as_millis() as u64,
                }
            }
        })
        .to_string(),
    )
}

pub fn spawn(app: App) {
    crate::task::spawn(async move {
        let listener =
            match tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("[mandor] session tools: bind: {e}");
                    return;
                }
            };
        if let Ok(addr) = listener.local_addr() {
            let _ = PORT.set(addr.port());
        }
        let router = Router::new()
            .route("/mcp", post(handle).get(no_stream).delete(no_stream))
            .with_state(app);
        if let Err(e) = axum::serve(listener, router).await {
            eprintln!("[mandor] session tools: {e}");
        }
    });
}

// No server-initiated stream: every reply comes back on its POST.
async fn no_stream() -> StatusCode {
    StatusCode::METHOD_NOT_ALLOWED
}

async fn handle(State(app): State<App>, headers: HeaderMap, body: Bytes) -> Response {
    // Browsers always send Origin on these requests; claude doesn't. Refusing it
    // keeps web pages (DNS rebinding included) away from the endpoint.
    if headers.contains_key("origin") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let key = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    let caller = app
        .state::<PtyState>()
        .session_for_key(key)
        .or_else(|| app.state::<crate::chat::ChatState>().session_for_key(key))
        .map(Caller::local);
    let Some(caller) = caller else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let msg: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return Json(rpc_error(Value::Null, -32700, "parse error")).into_response(),
    };
    let Some(id) = msg.get("id").cloned() else {
        return StatusCode::ACCEPTED.into_response(); // a notification or response
    };
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let reply = match method {
        "initialize" => rpc_result(id, initialize_result(&params)),
        "ping" => rpc_result(id, json!({})),
        "tools/list" => rpc_result(id, json!({ "tools": tools() })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let machine = ref_arg(&args["machine"]);
            let target = if machine.trim().is_empty() {
                Ok(None)
            } else {
                let machines = crate::machines::load();
                crate::machines::resolve(&machines, &machine, crate::machines::self_host())
            };
            let outcome = match target {
                Err(e) => Err(e),
                Ok(Some(_)) if name == OWN_TOOL => Err(OWN_ONLY.into()),
                Ok(Some(m)) if is_tool(name) => {
                    crate::session_tools::forward(&app, &caller, m, name, args).await
                }
                Ok(_) if READ_TOOLS.contains(&name) => {
                    let (app, caller, name) = (app.clone(), caller.clone(), name.to_string());
                    crate::task::spawn_blocking(move || call_local(&app, &caller, &name, &args))
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r)
                }
                Ok(_) if crate::session_tools::TOOLS.contains(&name) => {
                    crate::session_tools::call(&app, &caller, name, args).await
                }
                Ok(_) => Err(format!("unknown tool {name}")),
            };
            rpc_result(id, tool_result(outcome))
        }
        _ => rpc_error(id, -32601, "method not found"),
    };
    Json(reply).into_response()
}

fn is_tool(name: &str) -> bool {
    READ_TOOLS.contains(&name) || crate::session_tools::TOOLS.contains(&name)
}

fn initialize_result(params: &Value) -> Value {
    let asked = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    let version = PROTOCOL_VERSIONS
        .iter()
        .find(|v| **v == asked)
        .unwrap_or(&PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "mandor", "version": env!("CARGO_PKG_VERSION") },
        "instructions": INSTRUCTIONS,
    })
}

fn tools() -> Value {
    let mut tools = json!([
        {
            "name": "create_session",
            "description": "Start a new claude session in Mandor. It appears in Mandor's sidebar \
    in the given group and runs `prompt` as its first message. The folder, name prefix, model and \
    worktree setting default to the group's. The new session is told who created it and can reply \
    with send_message. Returns the new session's id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "group": { "type": "string", "description": "Group name or id (see list_sessions). Omit to pick by folder." },
                    "name": { "type": "string", "description": "Short session name, e.g. the ticket and topic. The group's prefix is added." },
                    "prompt": { "type": "string", "description": "The first message: a self-contained brief of the work. It may start with a slash command, e.g. \"/some-skill args\" followed by the brief." },
                    "cwd": { "type": "string", "description": "Folder to run in. Defaults to the group's folder." },
                    "worktree": { "type": "boolean", "description": "Run in a new git worktree. Defaults to the group's setting." },
                    "model": { "type": "string", "description": "Model alias such as opus or sonnet. Defaults to the group's." },
                    "notify": { "type": "boolean", "description": "Set false to mute the new session's bell and notifications, for a worker that reports back to you rather than to the user. Defaults to true." }
                },
                "required": ["name", "prompt"]
            }
        },
        {
            "name": "send_message",
            "description": "Type a message into another running Mandor session and submit it, as if \
    the user typed it. If that session is busy, claude queues it. The message is prefixed with \
    your session's name and id so the recipient can reply.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": { "type": "string", "description": "Session id, or its exact name." },
                    "message": { "type": "string" }
                },
                "required": ["session", "message"]
            }
        },
        {
            "name": "resume_session",
            "description": "Start a suspended or not-running Mandor session again with its \
    conversation history, as if the user clicked it in the sidebar, without sending it anything. \
    Returns once it has loaded, so send_message can follow straight away.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": { "type": "string", "description": "Session id, or its exact name." }
                },
                "required": ["session"]
            }
        },
        {
            "name": "suspend_session",
            "description": "Suspend a running Mandor session that has finished its work, to free \
    its memory, as if the user clicked its suspend button. Its claude stops but the session stays in \
    the sidebar with its conversation, and resume_session starts it again. Refused while it is \
    working or waiting on a prompt, and for sessions the user exempted from suspending.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": { "type": "string", "description": "Session id, or its exact name." }
                },
                "required": ["session"]
            }
        },
        {
            "name": "read_session",
            "description": "Read what another Mandor session is showing: the last lines of its \
    terminal while it runs, or the end of its saved conversation when it isn't running. Use it to \
    check on a session's progress, an error, or a prompt it is waiting on, without messaging it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": { "type": "string", "description": "Session id, or its exact name." },
                    "lines": { "type": "integer", "description": "How many terminal lines to read, 1 to 400. Defaults to 80." }
                },
                "required": ["session"]
            }
        },
        {
            "name": "close_session",
            "description": "Remove sessions from Mandor's sidebar: stopped ones (exited, \
    suspended or not-running, e.g. ones whose worktree was deleted) or running ones that are idle, \
    which are stopped first. A working, incognito or prompt-waiting session is refused. Unless the \
    user turned approval off in Settings, Mandor asks them to approve first and waits up to a few \
    minutes; if they decline, nothing is closed. A closed session's conversation stays on disk and \
    can be reopened from Resume.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sessions": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "1 to 20 session ids or exact names, approved together."
                    }
                },
                "required": ["sessions"]
            }
        },
        {
            "name": OWN_TOOL,
            "description": "Compact your own conversation: once this turn has ended, claude \
    replaces it with a summary, as if the user ran /compact. Use it after a finished piece of work \
    in a long conversation, so that it doesn't happen in the middle of the next piece. Not in the \
    middle of work, and not in a short conversation. Write down first what must not get lost, in \
    files, `keep` or `next`, and end your turn right after calling it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "keep": { "type": "string", "description": "What the summary must hold on to, in a sentence or two." },
                    "next": { "type": "string", "description": "A message you get once it is done, to go on by yourself. Say what to do next and where to find what it needs. Omit to wait for the user." }
                }
            }
        },
        {
            "name": "list_sessions",
            "description": "List Mandor's groups and sessions with each session's id, name, group, \
    folder, status and who created it. Status is working, needs-attention (including \
    waiting on a prompt) or idle for a running session; suspended or not-running for one \
    resume_session can start again; exited when claude has quit.",
            "inputSchema": { "type": "object", "properties": {} }
        }
    ]);
    for t in tools.as_array_mut().into_iter().flatten() {
        if t["name"] != OWN_TOOL {
            t["inputSchema"]["properties"]["machine"] = json!({
                "type": "string",
                "description": "Another computer running Mandor, by name (list_sessions shows them under machines). Omit for this one."
            });
        }
        // In plan mode claude asks before every tool not marked read-only,
        // even one the user's settings allow.
        if t["name"].as_str().is_some_and(|n| READ_TOOLS.contains(&n)) {
            t["annotations"] = json!({ "readOnlyHint": true });
        }
    }
    tools
}

/// A session as the session tools see it: its saved record (or, for a live
/// session the store doesn't list, what it was spawned with) plus its status.
pub(crate) struct Entry {
    pub id: String,
    pub name: String,
    pub group_id: Option<String>,
    pub folder: Option<String>,
    pub status: &'static str,
    pub created_by: Option<String>,
    pub live: Option<RuntimeHandle>,
    /// None for a live session the store doesn't list yet.
    pub record: Option<SessionRecord>,
}

/// The one word for what a session is doing.
pub(crate) fn status_of(
    live: Option<&RuntimeHandle>,
    suspended: bool,
    exited: bool,
    now: Instant,
) -> &'static str {
    if let Some(rt) = live {
        // Seeing a session clears needs-attention, but one still on a prompt
        // can't take work, so a caller must not read it as idle.
        return rt.lock().map_or("idle", |mut rt| {
            let status = rt.status(now).as_str();
            if rt.waiting() {
                "needs-attention"
            } else {
                status
            }
        });
    }
    if suspended {
        "suspended"
    } else if exited {
        "exited"
    } else {
        "not-running"
    }
}

/// A saved session's name, or else its folder's.
fn display_name(name: Option<String>, cwd: Option<&str>) -> String {
    if let Some(name) = name.filter(|n| !n.is_empty()) {
        return name;
    }
    let cwd = cwd.unwrap_or("");
    match cwd.trim_end_matches('/').rsplit('/').next() {
        Some(last) if !last.is_empty() => last.to_string(),
        _ => cwd.to_string(),
    }
}

/// Blocking: may load the store from disk.
pub(crate) fn gather(app: &App, profile: Option<&str>) -> (Vec<GroupRecord>, Vec<Entry>) {
    let store = crate::store::read(app.state::<StoreState>(), profile.unwrap_or(""));
    let chat = Settings::from_store(&store).chat_by_default;
    let mut view = StoreView::from_value(store);
    view.name_missing_kinds(chat);
    let (pty, chat) = (app.state::<PtyState>(), app.state::<ChatState>());
    let now = Instant::now();
    let mut entries: Vec<Entry> = view
        .sessions
        .into_iter()
        .map(|r| {
            let live = crate::runtime::lookup(app, &r.id);
            let exited = pty.has_exited(&r.id) || chat.has_exited(&r.id);
            let status = status_of(live.as_ref(), r.suspended == Some(true), exited, now);
            Entry {
                id: r.id.clone(),
                name: display_name(r.name.clone(), r.cwd.as_deref()),
                group_id: r.group_id.clone(),
                folder: r.cwd.clone(),
                status,
                created_by: r.created_by.clone(),
                live,
                record: Some(r),
            }
        })
        .collect();
    let unsaved: Vec<_> = pty
        .live_sessions(profile)
        .into_iter()
        .chain(chat.live_sessions(profile))
        .filter(|l| !entries.iter().any(|e| e.id == l.id))
        .collect();
    for l in unsaved {
        let live = crate::runtime::lookup(app, &l.id);
        entries.push(Entry {
            name: l.name.unwrap_or_else(|| l.id.clone()),
            group_id: None,
            folder: Some(l.cwd),
            status: status_of(live.as_ref(), false, false, now),
            created_by: None,
            live,
            record: None,
            id: l.id,
        });
    }
    (view.groups, entries)
}

pub(crate) fn call_local(
    app: &App,
    caller: &Caller,
    tool: &str,
    args: &Value,
) -> Result<String, String> {
    let profile = caller.profile.as_deref();
    let (groups, entries) = gather(app, profile);
    match tool {
        "list_sessions" => {
            // A caller on another machine reached this one through its own list.
            let machines: Vec<String> = match caller.from {
                Some(_) => Vec::new(),
                None => crate::machines::load()
                    .into_iter()
                    .map(|m| m.name)
                    .collect(),
            };
            list_json(&caller.id, &machines, &groups, &entries)
        }
        "read_session" => {
            let target = find_ref(&entries, &ref_arg(&args["session"]))?;
            let lines = clamp_lines(&args["lines"]);
            let screen = target
                .live
                .as_ref()
                .and_then(|rt| rt.lock().ok().map(|mut rt| rt.text(lines)))
                .filter(|s| !s.is_empty());
            let tail = match screen {
                Some(_) => None,
                None => crate::sessions::transcript_tail(&target.id, profile, lines * 120),
            };
            Ok(read_text(target, lines, screen, tail))
        }
        _ => Err(format!("unknown tool {tool}")),
    }
}

#[derive(Serialize)]
struct ListOut<'a> {
    you: &'a str,
    /// Other machines the tools can act on (`machine`), when any are set up.
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    machines: &'a [String],
    groups: Vec<GroupOut<'a>>,
    sessions: Vec<SessionOut<'a>>,
}

#[derive(Serialize)]
struct GroupOut<'a> {
    id: &'a str,
    name: Option<&'a str>,
    folder: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionOut<'a> {
    id: &'a str,
    name: &'a str,
    group: Option<&'a str>,
    folder: Option<&'a str>,
    status: &'a str,
    created_by: Option<&'a str>,
}

/// What list_sessions returns, indented by one space to save tokens.
fn list_json(
    you: &str,
    machines: &[String],
    groups: &[GroupRecord],
    entries: &[Entry],
) -> Result<String, String> {
    let group_name = |id: Option<&str>| {
        let id = id?;
        groups.iter().find(|g| g.id == id)?.name.as_deref()
    };
    let out = ListOut {
        you,
        machines,
        groups: groups
            .iter()
            .map(|g| GroupOut {
                id: &g.id,
                name: g.name.as_deref(),
                folder: g.dir.as_deref().filter(|d| !d.is_empty()),
            })
            .collect(),
        sessions: entries
            .iter()
            .map(|e| SessionOut {
                id: &e.id,
                name: &e.name,
                group: group_name(e.group_id.as_deref()),
                folder: e.folder.as_deref(),
                status: e.status,
                created_by: e.created_by.as_deref(),
            })
            .collect(),
    };
    let mut buf = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    out.serialize(&mut ser).map_err(|e| e.to_string())?;
    String::from_utf8(buf).map_err(|e| e.to_string())
}

/// The session argument as text, whatever claude sent for it.
pub(crate) fn ref_arg(v: &Value) -> String {
    match v {
        Value::Null | Value::Bool(false) => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// By id first, then by exact name.
pub(crate) fn find_ref<'a>(entries: &'a [Entry], r: &str) -> Result<&'a Entry, String> {
    if let Some(e) = entries.iter().find(|e| e.id == r) {
        return Ok(e);
    }
    let mut named = entries.iter().filter(|e| e.name == r);
    match (named.next(), named.next()) {
        (Some(e), None) => Ok(e),
        (Some(_), Some(_)) => Err(format!("several sessions are named \"{r}\"; use its id")),
        _ => Err(format!("no session \"{r}\" (see list_sessions)")),
    }
}

/// `Math.min(Math.max(Math.round(Number(a.lines)) || 80, 1), 400)`.
fn clamp_lines(v: &Value) -> usize {
    let n = match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) if s.trim().is_empty() => Some(0.0),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    };
    let n = n.map(f64::round).filter(|n| *n != 0.0 && !n.is_nan());
    n.unwrap_or(80.0).clamp(1.0, 400.0) as usize
}

fn read_text(target: &Entry, lines: usize, screen: Option<String>, tail: Option<String>) -> String {
    let (name, status) = (&target.name, target.status);
    if let Some(screen) = screen {
        return format!("\"{name}\" is {status}. Its last {lines} terminal lines:\n\n{screen}");
    }
    match tail.filter(|t| !t.is_empty()) {
        Some(tail) => format!("\"{name}\" is {status}. The end of its conversation:\n\n{tail}"),
        None => format!("\"{name}\" is {status} and has no saved conversation to read."),
    }
}

fn tool_result(outcome: Result<String, String>) -> Value {
    let (text, is_error) = match outcome {
        Ok(t) => (t, false),
        Err(e) => (e, true),
    };
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_references_the_key_by_env_var() {
        let _ = PORT.set(4242);
        let cfg: Value = serde_json::from_str(&mcp_config().unwrap()).unwrap();
        let server = &cfg["mcpServers"]["mandor"];
        assert_eq!(server["url"], "http://127.0.0.1:4242/mcp");
        assert_eq!(
            server["headers"]["Authorization"],
            "Bearer ${MANDOR_MCP_KEY}"
        );
        assert_eq!(server["timeout"], 360_000, "the user has time to approve");
    }

    #[test]
    fn keys_are_long_random_hex() {
        let (a, b) = (new_key(), new_key());
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn negotiates_a_known_protocol_version() {
        let v = |asked: &str| {
            initialize_result(&json!({ "protocolVersion": asked }))["protocolVersion"].clone()
        };
        assert_eq!(v("2025-06-18"), "2025-06-18");
        assert_eq!(v("1999-01-01"), PROTOCOL_VERSIONS[0]);
    }

    #[test]
    fn errors_become_error_tool_results() {
        let r = tool_result(Err("boom".into()));
        assert_eq!(r["isError"], true);
        assert_eq!(r["content"][0]["text"], "boom");
    }

    fn entry(id: &str, name: &str, group: Option<&str>, status: &'static str) -> Entry {
        Entry {
            id: id.into(),
            name: name.into(),
            group_id: group.map(Into::into),
            folder: Some("/tmp/repo".into()),
            status,
            created_by: None,
            live: None,
            record: None,
        }
    }

    #[test]
    fn list_matches_the_windows_json() {
        let groups: Vec<GroupRecord> = serde_json::from_value(json!([
            {"id": "g1", "name": "Backend", "dir": "/tmp/repo"},
            {"id": "g2", "name": "Empty", "dir": ""}
        ]))
        .unwrap();
        let mut a = entry("s1", "one", Some("g1"), "idle");
        a.created_by = Some("s0".into());
        let b = entry("s2", "two", Some("gone"), "suspended");
        let out = list_json("s0", &[], &groups, &[a, b]).unwrap();
        let expected = [
            "{",
            " \"you\": \"s0\",",
            " \"groups\": [",
            "  {",
            "   \"id\": \"g1\",",
            "   \"name\": \"Backend\",",
            "   \"folder\": \"/tmp/repo\"",
            "  },",
            "  {",
            "   \"id\": \"g2\",",
            "   \"name\": \"Empty\",",
            "   \"folder\": null",
            "  }",
            " ],",
            " \"sessions\": [",
            "  {",
            "   \"id\": \"s1\",",
            "   \"name\": \"one\",",
            "   \"group\": \"Backend\",",
            "   \"folder\": \"/tmp/repo\",",
            "   \"status\": \"idle\",",
            "   \"createdBy\": \"s0\"",
            "  },",
            "  {",
            "   \"id\": \"s2\",",
            "   \"name\": \"two\",",
            "   \"group\": null,",
            "   \"folder\": \"/tmp/repo\",",
            "   \"status\": \"suspended\",",
            "   \"createdBy\": null",
            "  }",
            " ]",
            "}",
        ]
        .join("\n");
        assert_eq!(out, expected);
        assert_eq!(
            list_json("s0", &[], &[], &[]).unwrap(),
            "{\n \"you\": \"s0\",\n \"groups\": [],\n \"sessions\": []\n}"
        );
        assert_eq!(
            list_json("s0", &["M2".into()], &[], &[]).unwrap(),
            "{\n \"you\": \"s0\",\n \"machines\": [\n  \"M2\"\n ],\n \"groups\": [],\n \"sessions\": []\n}"
        );
    }

    #[test]
    fn sessions_are_found_by_id_then_unique_name() {
        let es = [
            entry("a", "dup", None, "idle"),
            entry("b", "dup", None, "idle"),
            entry("c", "a", None, "idle"),
        ];
        assert_eq!(find_ref(&es, "a").unwrap().id, "a");
        assert_eq!(find_ref(&es, "c").unwrap().id, "c");
        assert_eq!(
            find_ref(&es, "dup").err().unwrap(),
            "several sessions are named \"dup\"; use its id"
        );
        assert_eq!(
            find_ref(&es, "nope").err().unwrap(),
            "no session \"nope\" (see list_sessions)"
        );
        assert_eq!(ref_arg(&Value::Null), "");
        assert_eq!(ref_arg(&json!(5)), "5");
    }

    #[test]
    fn an_unnamed_session_is_named_after_its_folder() {
        assert_eq!(display_name(Some("x".into()), Some("/a/b")), "x");
        assert_eq!(display_name(Some(String::new()), Some("/a/repo/")), "repo");
        assert_eq!(display_name(None, Some("/")), "/");
        assert_eq!(display_name(None, None), "");
    }

    #[test]
    fn lines_clamp_like_the_window() {
        assert_eq!(clamp_lines(&Value::Null), 80);
        assert_eq!(clamp_lines(&json!(0)), 80);
        assert_eq!(clamp_lines(&json!("")), 80);
        assert_eq!(clamp_lines(&json!("abc")), 80);
        assert_eq!(clamp_lines(&json!(-5)), 1);
        assert_eq!(clamp_lines(&json!(2.5)), 3);
        assert_eq!(clamp_lines(&json!("12")), 12);
        assert_eq!(clamp_lines(&json!(9000)), 400);
        assert_eq!(clamp_lines(&json!(true)), 1);
    }

    #[test]
    fn read_text_prefers_the_screen_then_the_transcript() {
        let e = entry("a", "worker", None, "working");
        assert_eq!(
            read_text(&e, 5, Some("hi".into()), None),
            "\"worker\" is working. Its last 5 terminal lines:\n\nhi"
        );
        assert_eq!(
            read_text(&e, 5, None, Some("user: x".into())),
            "\"worker\" is working. The end of its conversation:\n\nuser: x"
        );
        let expected = "\"worker\" is working and has no saved conversation to read.";
        assert_eq!(read_text(&e, 5, None, Some(String::new())), expected);
        assert_eq!(read_text(&e, 5, None, None), expected);
    }

    #[test]
    fn status_falls_back_to_the_record_when_not_live() {
        let now = Instant::now();
        assert_eq!(status_of(None, true, true, now), "suspended");
        assert_eq!(status_of(None, false, true, now), "exited");
        assert_eq!(status_of(None, false, false, now), "not-running");
        let rt: RuntimeHandle = std::sync::Arc::new(std::sync::Mutex::new(
            crate::runtime::PtyRuntime::new(80, 24, None),
        ));
        assert_eq!(status_of(Some(&rt), true, false, now), "idle");
    }

    #[test]
    fn a_session_on_a_prompt_needs_attention_even_once_seen() {
        let now = Instant::now();
        let mut pty = crate::runtime::PtyRuntime::new(80, 24, None);
        pty.feed(b"Allow this command?\r\n1. Yes\r\nEsc to cancel", now);
        let rt: RuntimeHandle = std::sync::Arc::new(std::sync::Mutex::new(pty));
        rt.lock().unwrap().ack_attention(now);
        let later = now + std::time::Duration::from_secs(30);
        assert_eq!(status_of(Some(&rt), false, false, later), "needs-attention");
    }

    #[test]
    fn every_tool_has_a_handler() {
        let tools = tools();
        let mut names: Vec<&str> = tools
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        let mut handled: Vec<&str> = READ_TOOLS
            .iter()
            .chain(crate::session_tools::TOOLS)
            .copied()
            .collect();
        names.sort();
        handled.sort();
        assert_eq!(names, handled);
    }

    #[test]
    fn every_tool_but_the_own_one_takes_a_machine() {
        for t in tools().as_array().unwrap() {
            let machine = &t["inputSchema"]["properties"]["machine"]["type"];
            assert_eq!(machine == "string", t["name"] != OWN_TOOL, "{}", t["name"]);
        }
    }

    #[test]
    fn only_the_reading_tools_are_marked_read_only() {
        let tools = tools();
        let mut marked: Vec<&str> = Vec::new();
        for t in tools.as_array().unwrap() {
            if let Some(a) = t.get("annotations") {
                assert_eq!(a, &json!({ "readOnlyHint": true }));
                marked.push(t["name"].as_str().unwrap());
            }
        }
        marked.sort();
        assert_eq!(marked, ["list_sessions", "read_session"]);
    }

    #[test]
    fn every_tool_requires_an_object_schema() {
        for t in tools().as_array().unwrap() {
            assert_eq!(t["inputSchema"]["type"], "object", "{}", t["name"]);
        }
    }
}
