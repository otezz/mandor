//! The session tools that change sessions: create, message, resume, suspend and
//! close. Each acts like one more client: it starts or stops claude, then saves
//! the session list to the shared store, whose `store-update` brings every client
//! up to date.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::app::App;
use serde_json::{json, Map, Value};
use tokio::sync::oneshot;

use crate::chat::ChatState;
use crate::mcp::{find_ref, gather, ref_arg, Entry};
use crate::pty::PtyState;
use crate::store::{GroupRecord, SessionRecord, StoreView};

/// The session a tool call comes from.
#[derive(Clone)]
pub(crate) struct Caller {
    pub id: String,
    pub profile: Option<String>,
    /// Set when it is a session on another machine (see forward and peer_call).
    pub from: Option<PeerFrom>,
}

#[derive(Clone)]
pub(crate) struct PeerFrom {
    /// The calling machine as it is named here, or its own name for itself
    /// when it isn't set up here.
    pub machine: String,
    /// Whether this machine has it set up, so a reply can reach it.
    pub routable: bool,
    pub name: String,
    pub yolo: bool,
}

impl Caller {
    pub(crate) fn local((id, profile): (String, Option<String>)) -> Self {
        Caller {
            id,
            profile,
            from: None,
        }
    }
}

const MAX_CLOSE: usize = 20;
const RECENT_DIRS: usize = 12;
// A window resizes the terminal to fit once it shows the session.
const COLS: u16 = 120;
const ROWS: u16 = 40;
const PASTE_SETTLE: Duration = Duration::from_millis(150);
const RESUME_QUIET: Duration = Duration::from_millis(1500);
const RESUME_SETTLE_MAX: Duration = Duration::from_secs(15);
const STOP_WAIT_MAX: Duration = Duration::from_secs(5);
// Lets the stopped session's exit event reach the clients before the store
// marks it suspended; a client that saw the store first would take the exit
// for a crash.
const EXIT_SETTLE: Duration = Duration::from_millis(200);
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(270);
/// How long claude must wait for a tool: for the user's approval, then for the other machine.
pub const TOOL_TIMEOUT: Duration =
    Duration::from_secs(APPROVAL_TIMEOUT.as_secs() + crate::machines::CALL_TIMEOUT.as_secs() + 30);

pub const TOOLS: &[&str] = &[
    "create_session",
    "send_message",
    "resume_session",
    "suspend_session",
    "close_session",
    OWN_TOOL,
];

/// The one tool that only acts on the session that calls it, so on no other machine either.
pub const OWN_TOOL: &str = "compact_session";

pub async fn call(app: &App, caller: &Caller, tool: &str, args: Value) -> Result<String, String> {
    match tool {
        "create_session" => {
            let (app, caller) = (app.clone(), caller.clone());
            blocking(move || create(&app, &caller, &args)).await
        }
        "send_message" => send_message(app, caller, &args).await,
        "resume_session" => resume(app, caller, &args).await,
        "suspend_session" => suspend(app, caller, &args).await,
        "close_session" => close(app, caller, &args).await,
        OWN_TOOL => compact(app, caller, &args),
        _ => Err(format!("unknown tool {tool}")),
    }
}

pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    crate::task::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

/// Groups, sessions and settings as one profile's store has them now.
pub(crate) struct Snapshot {
    pub groups: Vec<GroupRecord>,
    pub entries: Vec<Entry>,
    pub settings: Settings,
}

pub(crate) async fn snapshot(app: &App, profile: Option<String>) -> Result<Snapshot, String> {
    let app = app.clone();
    blocking(move || Ok(snapshot_now(&app, profile.as_deref()))).await
}

pub(crate) fn snapshot_now(app: &App, profile: Option<&str>) -> Snapshot {
    let (groups, entries) = gather(app, profile);
    let store = crate::store::read(app.state(), profile.unwrap_or(""));
    Snapshot {
        groups,
        entries,
        settings: Settings::from_store(&store),
    }
}

/// The settings the backend follows, with their defaults.
#[derive(Debug, PartialEq)]
pub(crate) struct Settings {
    pub chat_by_default: bool,
    pub remote_by_default: bool,
    close_without_approval: bool,
    pub message_without_asking: bool,
    pub notifications: bool,
    pub notify_turn_done: bool,
    pub push_while_focused: bool,
    /// Sessions that a usage limit stopped go on by themselves once it has reset.
    pub continue_after_limit: bool,
    /// Sessions that a restart cut off go on by themselves.
    pub continue_after_restart: bool,
    /// Auto-suspend a session idle this long; None when the setting is off.
    pub suspend_idle: Option<Duration>,
}

impl Settings {
    pub(crate) fn from_store(store: &Value) -> Self {
        let s = &store["settings"];
        let get = |k: &str, default: bool| s.get(k).map_or(default, truthy);
        Settings {
            chat_by_default: get("chatByDefault", true),
            remote_by_default: get("remoteByDefault", false),
            close_without_approval: get("closeWithoutApproval", false),
            message_without_asking: get("messageWithoutAsking", false),
            notifications: s.get("notifications") != Some(&Value::Bool(false)),
            notify_turn_done: get("notifyTurnDone", false),
            push_while_focused: get("pushWhileFocused", false),
            continue_after_limit: get("continueAfterLimit", false),
            continue_after_restart: get("continueAfterRestart", false),
            suspend_idle: suspend_idle(s),
        }
    }
}

/// Off unless both are set. The hours may be saved as text.
fn suspend_idle(s: &Value) -> Option<Duration> {
    if !s.get("suspendIdle").is_some_and(truthy) {
        return None;
    }
    let hours = match s.get("suspendIdleHours") {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(t)) => t.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|h| h.is_finite() && *h > 0.0)?;
    Some(Duration::from_secs_f64(hours * 3600.0))
}

/// JavaScript truthiness: claude and older saved lists aren't strict about types.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

pub(crate) fn extra_flag(extra: &Map<String, Value>, key: &str) -> bool {
    extra.get(key).is_some_and(truthy)
}

pub(crate) fn extra_str<'a>(extra: &'a Map<String, Value>, key: &str) -> &'a str {
    extra.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn record_flag(e: &Entry, key: &str) -> bool {
    e.record.as_ref().is_some_and(|r| extra_flag(&r.extra, key))
}

/// By id, or by name ignoring case.
fn find_group<'a>(groups: &'a [GroupRecord], r: &str) -> Option<&'a GroupRecord> {
    let lower = r.trim().to_lowercase();
    groups
        .iter()
        .find(|g| g.id == r || g.name.as_deref().is_some_and(|n| n.to_lowercase() == lower))
}

/// The group whose folder holds `cwd`.
pub(crate) fn auto_group_for(groups: &[GroupRecord], cwd: &str) -> Option<String> {
    groups
        .iter()
        .find(|g| {
            g.dir
                .as_deref()
                .is_some_and(|d| !d.is_empty() && (cwd == d || cwd.starts_with(&format!("{d}/"))))
        })
        .map(|g| g.id.clone())
}

pub(crate) fn with_prefix(prefix: &str, name: &str) -> String {
    if name.starts_with(prefix) {
        name.to_string()
    } else {
        format!("{prefix}{name}")
    }
}

/// Who a tool call comes from, for the session it reaches.
fn caller_label(caller: &Caller, entry: Option<&Entry>) -> String {
    match (&caller.from, entry) {
        (Some(f), _) => format!(
            "\"{}\" (id {}) on machine \"{}\"",
            f.name, caller.id, f.machine
        ),
        (None, Some(e)) => format!("\"{}\" (id {})", e.name, e.id),
        (None, None) => format!("id {}", caller.id),
    }
}

/// The send_message arguments that reach the caller.
fn reply_to(caller: &Caller) -> String {
    match &caller.from {
        None => format!("session \"{}\"", caller.id),
        Some(f) if f.routable => format!("session \"{}\" and machine \"{}\"", caller.id, f.machine),
        Some(f) => format!(
            "session \"{}\" and machine \"{}\" (this machine doesn't have \"{}\" set up yet; \
             ask the user to add it under Settings, Machines)",
            caller.id, f.machine, f.machine
        ),
    }
}

/// The first message of a created session: the brief, plus who to report to.
/// claude only runs a slash command that starts the message, so one keeps the
/// front.
fn first_message(prompt: &str, from: &str, reply: &str) -> String {
    let header = format!(
        "[Mandor: this session was created by session {from}. To report back or ask it \
         something, use the mandor send_message tool with {reply}.]"
    );
    let trimmed = prompt.trim_start();
    if trimmed.starts_with('/') {
        format!("{trimmed}\n\n{header}")
    } else {
        format!("{header}\n\n{prompt}")
    }
}

pub(crate) fn add_recent_dir(extra: &mut Map<String, Value>, dir: &str) {
    let mut dirs: Vec<Value> = match extra.remove("recentDirs") {
        Some(Value::Array(a)) => a,
        _ => Vec::new(),
    };
    dirs.retain(|d| d.as_str() != Some(dir));
    dirs.insert(0, json!(dir));
    dirs.truncate(RECENT_DIRS);
    extra.insert("recentDirs".into(), Value::Array(dirs));
}

fn set_suspended(view: &mut StoreView, id: &str, suspended: bool) {
    if let Some(r) = view.sessions.iter_mut().find(|r| r.id == id) {
        r.suspended = Some(suspended);
    }
}

/// Why a session tool may not stop a running session now, or None when idle.
fn stop_refusal(name: &str, incognito: bool, status: &str, waiting: bool) -> Option<String> {
    if incognito {
        Some(format!(
            "session \"{name}\" is incognito; stopping it would lose it"
        ))
    } else if status == "working" {
        Some(format!("session \"{name}\" is working; try again later"))
    } else if waiting {
        // needs-attention also follows a finished turn the user hasn't seen, so
        // only an open prompt refuses.
        Some(format!(
            "session \"{name}\" is waiting on a prompt; check it with read_session"
        ))
    } else {
        None
    }
}

pub(crate) fn refusal_of(app: &App, e: &Entry) -> Option<String> {
    let waiting = e
        .live
        .as_ref()
        .is_some_and(|rt| rt.lock().is_ok_and(|mut rt| rt.waiting()));
    let incognito = app.state::<PtyState>().is_incognito(&e.id);
    stop_refusal(&e.name, incognito, e.status, waiting)
}

/// What a fresh session starts with; a resumed one takes all of it from its
/// transcript.
pub(crate) struct Fresh {
    pub name: Option<String>,
    pub worktree: bool,
    pub model: Option<String>,
    pub prompt: Option<String>,
    /// Keeps nothing on disk. Only for a terminal session.
    pub incognito: bool,
}

/// Starts claude for a session in the chosen view: fresh, or resuming its
/// transcript when `fresh` is None.
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn(
    app: &App,
    chat: bool,
    id: &str,
    cwd: &str,
    profile: Option<&str>,
    yolo: bool,
    remote: bool,
    fresh: Option<Fresh>,
) -> Result<(), String> {
    let resume = fresh.is_none().then(|| id.to_string());
    let session_id = fresh.is_some().then(|| id.to_string());
    let (name, worktree, model, prompt, incognito) = match fresh {
        Some(f) => (f.name, f.worktree, f.model, f.prompt, f.incognito),
        None => (None, false, None, None, false),
    };
    let profile = profile.map(str::to_string);
    if chat {
        crate::chat::open_chat(
            app.state(),
            app.state(),
            app.clone(),
            id.to_string(),
            cwd.to_string(),
            resume,
            session_id,
            name,
            worktree,
            model,
            profile,
            yolo,
            prompt,
        )?;
        // Unlike a terminal session, a chat can turn it on when resumed too.
        if remote {
            let _ = crate::chat::chat_control_now(
                app.state(),
                id,
                json!({ "subtype": "remote_control", "enabled": true }),
            );
        }
        Ok(())
    } else {
        // --remote-control with --resume fails to reattach, so fresh only.
        let remote = remote && resume.is_none();
        crate::pty::open_pty(
            app.state(),
            app.state(),
            app.clone(),
            id.to_string(),
            cwd.to_string(),
            COLS,
            ROWS,
            resume,
            name,
            worktree,
            session_id,
            model,
            remote,
            incognito,
            profile,
            yolo,
            prompt,
        )
    }
}

fn create(app: &App, caller: &Caller, a: &Value) -> Result<String, String> {
    let profile = caller.profile.as_deref();
    let name = ref_arg(&a["name"]).trim().to_string();
    let prompt = ref_arg(&a["prompt"]).trim().to_string();
    if name.is_empty() || prompt.is_empty() {
        return Err("name and prompt are required".into());
    }
    let snap = snapshot_now(app, profile);
    let group_ref = ref_arg(&a["group"]);
    let g = if group_ref.is_empty() {
        None
    } else {
        let names: Vec<&str> = snap
            .groups
            .iter()
            .map(|g| g.name.as_deref().unwrap_or(""))
            .collect();
        let list = if names.is_empty() {
            "none".to_string()
        } else {
            names.join(", ")
        };
        Some(
            find_group(&snap.groups, &group_ref)
                .ok_or_else(|| format!("no group \"{group_ref}\"; groups: {list}"))?,
        )
    };
    let cwd_arg = ref_arg(&a["cwd"]);
    let cwd = if cwd_arg.is_empty() {
        g.and_then(|g| g.dir.clone()).unwrap_or_default()
    } else {
        cwd_arg
    };
    let cwd = cwd.trim().to_string();
    if cwd.is_empty() {
        return Err(match g {
            Some(g) => format!(
                "group \"{}\" has no folder; pass cwd",
                g.name.as_deref().unwrap_or("")
            ),
            None => "pass a group or a cwd".into(),
        });
    }
    let group_extra = g.map(|g| &g.extra);
    let prefix = group_extra.map_or("", |x| extra_str(x, "namePrefix"));
    let full_name = with_prefix(prefix, &name);
    let worktree = match a.get("worktree") {
        None | Some(Value::Null) => group_extra.is_some_and(|x| extra_flag(x, "worktree")),
        Some(v) => truthy(v),
    };
    if worktree {
        crate::worktree::can_be_made(&cwd, profile)?;
    }
    let model = Some(ref_arg(&a["model"]))
        .filter(|m| !m.is_empty())
        .or_else(|| {
            group_extra
                .map(|x| extra_str(x, "model").to_string())
                .filter(|m| !m.is_empty())
        });
    let parent = snap
        .entries
        .iter()
        .find(|e| caller.from.is_none() && e.id == caller.id);
    let from = caller_label(caller, parent);
    let yolo = match &caller.from {
        Some(f) => f.yolo,
        None => parent.is_some_and(|p| record_flag(p, "wantYolo")),
    };
    let muted = a.get("notify") == Some(&Value::Bool(false));
    let group_id = g
        .map(|g| g.id.clone())
        .or_else(|| auto_group_for(&snap.groups, &cwd));
    let chat = snap.settings.chat_by_default;
    let remote = snap.settings.remote_by_default;
    let id = crate::chat::new_uuid();
    let message = first_message(&prompt, &from, &reply_to(caller));

    // Started before it is saved, so every client shows it live from the first.
    spawn(
        app,
        chat,
        &id,
        &cwd,
        profile,
        yolo,
        remote,
        Some(Fresh {
            name: Some(full_name.clone()),
            worktree,
            model,
            prompt: Some(message),
            incognito: false,
        }),
    )
    .map_err(|e| format!("claude failed to start in {cwd}: {e}"))?;
    let record = new_record(
        &id,
        Some(&full_name),
        &cwd,
        chat,
        group_id,
        Some(&caller.id),
        remote,
        muted,
        yolo,
    );
    crate::store::update(app, profile.unwrap_or(""), |view| {
        view.sessions.push(record);
        add_recent_dir(&mut view.extra, &cwd);
        Ok(())
    })?;
    let where_ = match g {
        Some(g) => format!("group \"{}\"", g.name.as_deref().unwrap_or("")),
        None => "no group".into(),
    };
    Ok(format!(
        "Created session \"{full_name}\" (id {id}) in {where_}, folder {cwd}{}{}. Your prompt is \
         its first message, and it knows to report back to you with send_message.",
        if worktree {
            ", in a new git worktree"
        } else {
            ""
        },
        if muted {
            ", with notifications muted"
        } else {
            ""
        },
    ))
}

/// A session as it is saved.
#[allow(clippy::too_many_arguments)]
pub(crate) fn new_record(
    id: &str,
    name: Option<&str>,
    cwd: &str,
    chat: bool,
    group_id: Option<String>,
    created_by: Option<&str>,
    remote: bool,
    muted: bool,
    yolo: bool,
) -> SessionRecord {
    let extra = json!({
        "wantRemote": remote,
        "noSuspend": false,
        "muted": muted,
        "wantYolo": yolo,
        "pr": null,
    });
    SessionRecord {
        id: id.into(),
        name: name.map(str::to_string),
        cwd: Some(cwd.into()),
        kind: Some(if chat { "chat" } else { "terminal" }.into()),
        group_id,
        suspended: Some(false),
        created_by: created_by.map(str::to_string),
        extra: match extra {
            Value::Object(m) => m,
            _ => Map::new(),
        },
    }
}

/// A message as claude should see one from another session. A reply to one
/// on another machine needs that machine named.
fn peer_text(from: &str, reply: Option<&str>, message: &str) -> String {
    match reply {
        None => {
            format!("[Mandor: message from session {from}; reply with send_message]\n{message}")
        }
        Some(r) => format!(
            "[Mandor: message from session {from}; reply with send_message, {r}]\n{message}"
        ),
    }
}

/// Text typed into a terminal as one paste, so its newlines don't submit early.
fn paste(text: &str, bracketed: bool) -> String {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        format!("\x1b[200~{text}\x1b[201~")
    } else {
        text
    }
}

async fn send_message(app: &App, caller: &Caller, a: &Value) -> Result<String, String> {
    let snap = snapshot(app, caller.profile.clone()).await?;
    let target = find_ref(&snap.entries, &ref_arg(&a["session"]))?;
    let message = ref_arg(&a["message"]).trim().to_string();
    if message.is_empty() {
        return Err("message is empty".into());
    }
    if target.id == caller.id {
        return Err("that is your own session".into());
    }
    if target.live.is_none() {
        return Err(format!(
            "session \"{}\" is {}; resume it first with resume_session",
            target.name, target.status
        ));
    }
    let from = match &caller.from {
        Some(_) => caller_label(caller, None),
        None => {
            let name = snap
                .entries
                .iter()
                .find(|e| e.id == caller.id)
                .map_or(caller.id.as_str(), |e| e.name.as_str());
            format!("\"{name}\" (id {})", caller.id)
        }
    };
    let reply = caller.from.as_ref().map(|_| reply_to(caller));
    let text = peer_text(&from, reply.as_deref(), &message);
    let id = target.id.clone();
    if app.state::<ChatState>().is_running(&id) {
        crate::chat::chat_send(app.clone(), id, text, None).await?;
    } else {
        let pty = app.state::<PtyState>();
        let data = paste(&text, pty.bracketed_paste(&id));
        crate::pty::write_pty(app.state(), id.clone(), data)?;
        // Enter on its own, which claude would otherwise take as part of the paste.
        tokio::time::sleep(PASTE_SETTLE).await;
        crate::pty::write_pty(app.state(), id, "\r".into())?;
    }
    Ok(if target.status == "working" {
        format!(
            "Sent to \"{}\". It was busy, so claude queued the message.",
            target.name
        )
    } else {
        format!("Sent to \"{}\".", target.name)
    })
}

pub(crate) fn idle_for(app: &App, id: &str) -> Option<Duration> {
    app.state::<PtyState>()
        .idle_for(id)
        .or_else(|| app.state::<ChatState>().idle_for(id))
}

fn live_status(app: &App, id: &str) -> &'static str {
    crate::runtime::lookup(app, id)
        .and_then(|rt| {
            rt.lock()
                .ok()
                .map(|mut rt| rt.status(Instant::now()).as_str())
        })
        .unwrap_or("exited")
}

/// The same as clicking a cold session in the sidebar, without focusing it.
/// Waits for the resumed claude to finish replaying, so a message sent next
/// lands in a ready prompt.
async fn resume(app: &App, caller: &Caller, a: &Value) -> Result<String, String> {
    let snap = snapshot(app, caller.profile.clone()).await?;
    let target = find_ref(&snap.entries, &ref_arg(&a["session"]))?;
    let name = target.name.clone();
    if target.live.is_some() {
        return Ok(format!(
            "\"{name}\" is already running ({}).",
            target.status
        ));
    }
    if target.status == "exited" {
        return Err(format!(
            "session \"{name}\" has exited; ask the user to restart it"
        ));
    }
    let Some(record) = target.record.clone() else {
        return Err(format!("session \"{name}\" has no history to resume"));
    };
    let id = record.id.clone();
    start_saved(app, caller.profile.clone(), record)
        .await
        .map_err(|e| format!("claude failed to resume \"{name}\": {e}"))?;
    let deadline = Instant::now() + RESUME_SETTLE_MAX;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let quiet = idle_for(app, &id).is_none_or(|idle| idle >= RESUME_QUIET);
        if quiet || Instant::now() >= deadline {
            break;
        }
    }
    Ok(format!(
        "Resumed \"{name}\" with its history; it is {}.",
        live_status(app, &id)
    ))
}

/// Starts a saved session again from its transcript, with the view and flags
/// its record keeps, and saves it so: not suspended, in that view.
pub(crate) async fn start_saved(
    app: &App,
    profile: Option<String>,
    record: SessionRecord,
) -> Result<(), String> {
    let cwd = record.cwd.clone().unwrap_or_default();
    let chat = record.kind.as_deref() == Some("chat");
    let yolo = extra_flag(&record.extra, "wantYolo");
    let remote = extra_flag(&record.extra, "wantRemote");
    let (app, id, kind) = (app.clone(), record.id, record.kind);
    blocking(move || {
        spawn(
            &app,
            chat,
            &id,
            &cwd,
            profile.as_deref(),
            yolo,
            remote,
            None,
        )?;
        crate::store::update(&app, profile.as_deref().unwrap_or(""), |view| {
            set_suspended(view, &id, false);
            if let Some(r) = view.sessions.iter_mut().find(|r| r.id == id) {
                r.kind = kind;
            }
            Ok(())
        })
    })
    .await
}

fn stop(app: &App, id: &str) {
    if app.state::<ChatState>().is_running(id) {
        crate::cut_off::stopped(app, id);
        let _ = crate::chat::close_chat(app.state(), id.to_string());
    } else {
        let _ = crate::pty::close_pty(app.state(), id.to_string());
    }
}

pub(crate) fn running(app: &App, id: &str) -> bool {
    app.state::<PtyState>().is_running(id) || app.state::<ChatState>().is_running(id)
}

async fn suspend(app: &App, caller: &Caller, a: &Value) -> Result<String, String> {
    let snap = snapshot(app, caller.profile.clone()).await?;
    let target = find_ref(&snap.entries, &ref_arg(&a["session"]))?;
    let name = target.name.clone();
    if target.id == caller.id {
        return Err("that is your own session".into());
    }
    if target.live.is_none() {
        return Ok(format!("\"{name}\" isn't running ({}).", target.status));
    }
    if record_flag(target, "noSuspend") {
        return Err(format!(
            "the user exempted \"{name}\" from suspending; leave it running"
        ));
    }
    if let Some(refusal) = refusal_of(app, target) {
        return Err(refusal);
    }
    if target.record.is_none() {
        return Err(format!(
            "session \"{name}\" isn't saved yet; try again shortly"
        ));
    }
    suspend_now(app, caller.profile.clone(), target.id.clone()).await?;
    Ok(format!(
        "Suspended \"{name}\"; resume_session starts it again with its history."
    ))
}

/// Stops the sessions and waits until they have exited (or a few seconds
/// pass), so the store changes after them: a client that saw the store first
/// would take a still-running session for one it doesn't list yet.
pub(crate) async fn stop_and_wait(app: &App, ids: &[String]) {
    if !ids.iter().any(|id| running(app, id)) {
        return;
    }
    for id in ids {
        stop(app, id);
    }
    let deadline = Instant::now() + STOP_WAIT_MAX;
    while ids.iter().any(|id| running(app, id)) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(EXIT_SETTLE).await;
}

/// Stops a running session and marks it suspended, resumable later.
pub(crate) async fn suspend_now(
    app: &App,
    profile: Option<String>,
    id: String,
) -> Result<(), String> {
    stop_and_wait(app, std::slice::from_ref(&id)).await;
    app.state::<crate::client_api::CarriedOn>().forget(&id);
    let app = app.clone();
    blocking(move || {
        crate::store::update(&app, profile.as_deref().unwrap_or(""), |view| {
            set_suspended(view, &id, true);
            Ok(())
        })
    })
    .await
}

/// A list of sessions as text, whatever claude sent for each.
fn refs_arg(v: &Value) -> Vec<String> {
    match v {
        Value::Array(items) => items
            .iter()
            .map(|i| match i {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn quoted(names: &[String]) -> String {
    names
        .iter()
        .map(|n| format!("\"{n}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

async fn close(app: &App, caller: &Caller, a: &Value) -> Result<String, String> {
    let refs = refs_arg(&a["sessions"]);
    if refs.is_empty() {
        return Err("sessions is empty".into());
    }
    if refs.len() > MAX_CLOSE {
        return Err(format!("at most {MAX_CLOSE} sessions at a time"));
    }
    let snap = snapshot(app, caller.profile.clone()).await?;
    let mut targets: Vec<&Entry> = Vec::new();
    for r in &refs {
        let t = find_ref(&snap.entries, r)?;
        if !targets.iter().any(|x| x.id == t.id) {
            targets.push(t);
        }
    }
    if targets.iter().any(|t| t.id == caller.id) {
        return Err("that includes your own session".into());
    }
    let running_count = targets.iter().filter(|t| t.live.is_some()).count();
    let refusals: Vec<String> = targets
        .iter()
        .filter(|t| t.live.is_some())
        .filter_map(|t| refusal_of(app, t))
        .collect();
    if !refusals.is_empty() {
        return Err(refusals.join("; "));
    }
    let ids: Vec<String> = targets.iter().map(|t| t.id.clone()).collect();
    // A call from another machine was approved there, before it was sent.
    if !snap.settings.close_without_approval && caller.from.is_none() {
        let from = snap
            .entries
            .iter()
            .find(|e| e.id == caller.id)
            .map_or(caller.id.clone(), |e| e.name.clone());
        let request = ApprovalRequest {
            title: if targets.len() > 1 {
                format!("Close {} sessions?", targets.len())
            } else {
                format!("Close \"{}\"?", targets[0].name)
            },
            text: format!(
                "Session \"{from}\" wants to remove these from the sidebar{}. Their \
                 conversations stay on disk and can be reopened from Resume.",
                if running_count > 0 {
                    ", stopping the running ones"
                } else {
                    ""
                }
            ),
            items: targets
                .iter()
                .map(|t| {
                    format!(
                        "{} ({}) {}",
                        t.name,
                        t.status,
                        t.folder.as_deref().unwrap_or("")
                    )
                    .trim()
                    .to_string()
                })
                .collect(),
            ok_label: "Close".into(),
            deny_label: "Keep".into(),
        };
        if !ask_approval(
            app,
            caller.profile.clone(),
            snap.settings.notifications,
            request,
        )
        .await
        {
            return Err("the user declined or didn't answer; nothing was closed".into());
        }
    }
    drop(snap);
    // Re-checked: one may have been closed or got busy while the user decided.
    let now = snapshot(app, caller.profile.clone()).await?;
    let mut closed = Vec::new();
    let mut skipped = Vec::new();
    for id in &ids {
        match now.entries.iter().find(|e| &e.id == id) {
            Some(e) if !(e.live.is_some() && refusal_of(app, e).is_some()) => {
                closed.push((e.id.clone(), e.name.clone()))
            }
            Some(e) => skipped.push(e.name.clone()),
            None => skipped.push(id.clone()),
        }
    }
    drop(now);
    let gone: Vec<String> = closed.iter().map(|(id, _)| id.clone()).collect();
    close_now(app, caller.profile.clone(), gone).await?;
    let names: Vec<String> = closed.into_iter().map(|(_, n)| n).collect();
    let mut out = format!(
        "Closed {}.",
        if names.is_empty() {
            "nothing".into()
        } else {
            quoted(&names)
        }
    );
    if !skipped.is_empty() {
        out.push_str(&format!(
            " Skipped {}: closed or got busy meanwhile.",
            quoted(&skipped)
        ));
    }
    Ok(out)
}

/// Stops the running ones and removes them all from the session list.
pub(crate) async fn close_now(
    app: &App,
    profile: Option<String>,
    ids: Vec<String>,
) -> Result<(), String> {
    stop_and_wait(app, &ids).await;
    let app = app.clone();
    blocking(move || {
        ids.iter().for_each(|id| crate::unsent::forget(id));
        crate::store::update(&app, profile.as_deref().unwrap_or(""), |view| {
            view.sessions.retain(|r| !ids.contains(&r.id));
            Ok(())
        })
    })
    .await
}

fn compact(app: &App, caller: &Caller, a: &Value) -> Result<String, String> {
    if caller.from.is_some() {
        return Err(OWN_ONLY.into());
    }
    if !app.state::<ChatState>().is_running(&caller.id) {
        return Err(
            "this only works in the chat view: in the terminal view Mandor could mix it \
                    up with what the user is typing. Ask the user to run /compact"
                .into(),
        );
    }
    let next = ref_arg(&a["next"]);
    crate::chat::ask_compaction(app.state(), &caller.id, &ref_arg(&a["keep"]), &next)?;
    Ok(format!(
        "Your conversation will be compacted once this turn has ended, so end it now. {}",
        if next.trim().is_empty() {
            "After that the session waits for the user."
        } else {
            "After that you get your `next` message."
        }
    ))
}

pub const OWN_ONLY: &str = "a session can only compact itself, so this takes no other machine";

// --- other machines ---

/// The approval a call to another machine needs here, where the user is, before
/// it goes: creating a session there, and closing sessions unless approval is
/// off. The other machine then doesn't ask.
fn remote_approval(
    tool: &str,
    args: &Value,
    from: &str,
    machine: &str,
    settings: &Settings,
) -> Option<ApprovalRequest> {
    match tool {
        "create_session" => {
            let name = ref_arg(&args["name"]);
            let place = [ref_arg(&args["group"]), ref_arg(&args["cwd"])]
                .into_iter()
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            Some(ApprovalRequest {
                title: format!("Start \"{name}\" on {machine}?"),
                text: format!(
                    "Session \"{from}\" wants to start a new session on machine \"{machine}\", \
                     with this session's permission mode."
                ),
                items: vec![if place.is_empty() {
                    name
                } else {
                    format!("{name} ({place})")
                }],
                ok_label: "Start".into(),
                deny_label: "Don't start".into(),
            })
        }
        "close_session" if !settings.close_without_approval => Some(ApprovalRequest {
            title: format!("Close sessions on {machine}?"),
            text: format!(
                "Session \"{from}\" wants to remove these from the sidebar on machine \
                 \"{machine}\", stopping the running ones. Their conversations stay on disk \
                 there and can be reopened from Resume."
            ),
            items: refs_arg(&args["sessions"]),
            ok_label: "Close".into(),
            deny_label: "Keep".into(),
        }),
        _ => None,
    }
}

/// Runs a tool call that names another machine on that machine, through its
/// remote server (`peer_tool`), as the calling session.
pub async fn forward(
    app: &App,
    caller: &Caller,
    machine: crate::machines::Machine,
    tool: &str,
    mut args: Value,
) -> Result<String, String> {
    if let Some(a) = args.as_object_mut() {
        a.remove("machine");
    }
    let snap = snapshot(app, caller.profile.clone()).await?;
    let me = snap.entries.iter().find(|e| e.id == caller.id);
    let name = me.map_or_else(|| caller.id.clone(), |e| e.name.clone());
    let yolo = me.is_some_and(|e| record_flag(e, "wantYolo"));
    if let Some(req) = remote_approval(tool, &args, &name, &machine.name, &snap.settings) {
        let notifications = snap.settings.notifications;
        drop(snap);
        if !ask_approval(app, caller.profile.clone(), notifications, req).await {
            return Err("the user declined or didn't answer; nothing was sent".into());
        }
    }
    let body = json!({
        "tool": tool,
        "args": args,
        "from": {
            "host": crate::machines::self_host(),
            "session": caller.id,
            "name": name,
            "yolo": yolo,
        },
    });
    let reply = blocking(move || {
        crate::machines::call(&machine, "peer_tool", &body, crate::machines::CALL_TIMEOUT)
    })
    .await?;
    reply["text"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "the other machine sent no answer".into())
}

/// A tool call forwarded from a session on another machine. It runs here as
/// that session would locally, except that nothing is forwarded on again and
/// the approval it needed was asked there.
pub async fn peer_call(app: &App, a: &Value, profile: Option<String>) -> Result<Value, String> {
    let tool = ref_arg(&a["tool"]);
    let from = &a["from"];
    let host = ref_arg(&from["host"]);
    let session = ref_arg(&from["session"]);
    if host.is_empty() || session.is_empty() {
        return Err("a forwarded call must say which machine and session it is from".into());
    }
    let (machine, routable) = crate::machines::name_for_host(&crate::machines::load(), &host);
    let caller = Caller {
        id: session,
        profile,
        from: Some(PeerFrom {
            machine,
            routable,
            name: ref_arg(&from["name"]),
            yolo: from["yolo"] == Value::Bool(true),
        }),
    };
    let mut args = a["args"].clone();
    if let Some(o) = args.as_object_mut() {
        o.remove("machine");
    }
    let text = if crate::mcp::READ_TOOLS.contains(&tool.as_str()) {
        let app = app.clone();
        blocking(move || crate::mcp::call_local(&app, &caller, &tool, &args)).await?
    } else if TOOLS.contains(&tool.as_str()) {
        call(app, &caller, &tool, args).await?
    } else {
        return Err(format!("unknown tool {tool}"));
    };
    Ok(json!({ "text": text }))
}

// --- approval ---

/// Asks the user, in whichever Mandor client they answer first, to approve a session tool's action, whatever the
/// calling claude's own permission settings allow.
#[derive(Default)]
pub struct Approvals {
    pending: Mutex<HashMap<u64, Pending>>,
    next_id: AtomicU64,
}

struct Pending {
    payload: Value,
    profile_id: Option<String>,
    answer: oneshot::Sender<bool>,
}

struct ApprovalRequest {
    title: String,
    text: String,
    items: Vec<String>,
    ok_label: String,
    deny_label: String,
}

/// Takes the question back once it is answered, too old, or the caller is gone.
struct Asked<'a> {
    app: &'a App,
    id: u64,
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        if let Ok(mut pending) = self.app.state::<Approvals>().pending.lock() {
            pending.remove(&self.id);
        }
        self.app.emit("approval-closed", json!({ "id": self.id }));
    }
}

async fn ask_approval(
    app: &App,
    profile: Option<String>,
    notifications: bool,
    req: ApprovalRequest,
) -> bool {
    let state = app.state::<Approvals>();
    let id = state.next_id.fetch_add(1, Ordering::Relaxed) + 1;
    let payload = json!({
        "id": id,
        "profileId": profile,
        "title": req.title,
        "text": req.text,
        "items": req.items,
        "okLabel": req.ok_label,
        "denyLabel": req.deny_label,
    });
    let (tx, rx) = oneshot::channel();
    if let Ok(mut pending) = state.pending.lock() {
        pending.insert(
            id,
            Pending {
                payload: payload.clone(),
                profile_id: profile.clone(),
                answer: tx,
            },
        );
    }
    let _asked = Asked { app, id };
    app.emit("approval-request", payload);
    crate::notifier::send(
        app,
        profile.as_deref(),
        notifications,
        "Mandor needs your approval".into(),
        req.title,
        crate::outbox::About::Approval(id),
        crate::notifier::Kind::Approval,
    );
    matches!(
        tokio::time::timeout(APPROVAL_TIMEOUT, rx).await,
        Ok(Ok(true))
    )
}

/// A client's answer to an `approval-request`; the first answer wins.
pub fn approval_reply(state: &Approvals, id: u64, approved: bool) {
    let pending = state.pending.lock().ok().and_then(|mut p| p.remove(&id));
    if let Some(p) = pending {
        let _ = p.answer.send(approved);
    }
}

pub fn is_pending(state: &Approvals, id: u64) -> bool {
    state.pending.lock().is_ok_and(|p| p.contains_key(&id))
}

/// The approvals still waiting, for a client that opened after they were asked.
pub fn pending_approvals(state: &Approvals, profile_id: Option<String>) -> Vec<Value> {
    let profile_id = profile_id.filter(|p| !p.is_empty());
    let Ok(pending) = state.pending.lock() else {
        return Vec::new();
    };
    let mut out: Vec<_> = pending
        .iter()
        .filter(|(_, p)| p.profile_id == profile_id)
        .map(|(id, p)| (*id, p.payload.clone()))
        .collect();
    out.sort_by_key(|(id, _)| *id);
    out.into_iter().map(|(_, v)| v).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups() -> Vec<GroupRecord> {
        serde_json::from_value(json!([
            {"id": "g1", "name": "Backend", "dir": "/tmp/repo", "namePrefix": "be-", "worktree": true, "model": "opus"},
            {"id": "g2", "name": "Frontend", "dir": "/tmp/repo-web"},
            {"id": "g3", "name": "Empty", "dir": ""}
        ]))
        .unwrap()
    }

    #[test]
    fn groups_are_found_by_id_or_name_ignoring_case() {
        let gs = groups();
        assert_eq!(find_group(&gs, "g2").unwrap().id, "g2");
        assert_eq!(find_group(&gs, " backend ").unwrap().id, "g1");
        assert!(find_group(&gs, "nope").is_none());
    }

    #[test]
    fn a_folder_picks_the_group_that_holds_it() {
        let gs = groups();
        assert_eq!(auto_group_for(&gs, "/tmp/repo").as_deref(), Some("g1"));
        assert_eq!(auto_group_for(&gs, "/tmp/repo/sub").as_deref(), Some("g1"));
        // A sibling sharing the prefix is a different folder.
        assert_eq!(
            auto_group_for(&gs, "/tmp/repo-web/x").as_deref(),
            Some("g2")
        );
        assert_eq!(auto_group_for(&gs, "/elsewhere"), None);
    }

    #[test]
    fn the_group_prefix_is_added_once() {
        assert_eq!(with_prefix("be-", "auth"), "be-auth");
        assert_eq!(with_prefix("be-", "be-auth"), "be-auth");
        assert_eq!(with_prefix("", "auth"), "auth");
    }

    #[test]
    fn the_first_message_keeps_a_slash_command_in_front() {
        let m = first_message("do the thing", "\"lead\" (id a)", "session \"a\"");
        assert!(m.starts_with("[Mandor: this session was created by session \"lead\" (id a)."));
        assert!(m.ends_with("\n\ndo the thing"));
        assert!(m.contains("with session \"a\".]"));
        let m = first_message("  /review now", "id a", "session \"a\"");
        assert!(m.starts_with("/review now\n\n[Mandor:"));
    }

    #[test]
    fn recent_dirs_move_to_the_front_capped() {
        let mut extra = Map::new();
        extra.insert(
            "recentDirs".into(),
            json!(["/a", "/b", "/c", "/d", "/e", "/f", "/g", "/h", "/i", "/j", "/k", "/l"]),
        );
        add_recent_dir(&mut extra, "/c");
        assert_eq!(extra["recentDirs"][0], "/c");
        assert_eq!(extra["recentDirs"].as_array().unwrap().len(), 12);
        add_recent_dir(&mut extra, "/new");
        let dirs = extra["recentDirs"].as_array().unwrap();
        assert_eq!(dirs.len(), 12);
        assert_eq!(dirs[0], "/new");
        assert!(!dirs.contains(&json!("/l")));
        let mut empty = Map::new();
        add_recent_dir(&mut empty, "/x");
        assert_eq!(empty["recentDirs"], json!(["/x"]));
    }

    #[test]
    fn settings_default_like_the_window() {
        let s = Settings::from_store(&json!({}));
        assert_eq!(
            s,
            Settings {
                chat_by_default: true,
                remote_by_default: false,
                close_without_approval: false,
                message_without_asking: false,
                notifications: true,
                notify_turn_done: false,
                push_while_focused: false,
                continue_after_limit: false,
                continue_after_restart: false,
                suspend_idle: None,
            }
        );
        let s = Settings::from_store(&json!({"settings": {
            "chatByDefault": false, "remoteByDefault": true,
            "closeWithoutApproval": true, "notifications": false,
            "notifyTurnDone": true, "pushWhileFocused": true,
            "messageWithoutAsking": true
        }}));
        assert!(!s.chat_by_default && s.remote_by_default);
        assert!(s.close_without_approval && !s.notifications);
        assert!(s.message_without_asking);
        assert!(s.notify_turn_done && s.push_while_focused);
    }

    #[test]
    fn suspend_idle_needs_the_toggle_and_positive_hours() {
        let idle =
            |settings: Value| Settings::from_store(&json!({ "settings": settings })).suspend_idle;
        assert_eq!(idle(json!({"suspendIdleHours": 3})), None);
        assert_eq!(idle(json!({"suspendIdle": true})), None);
        assert_eq!(
            idle(json!({"suspendIdle": true, "suspendIdleHours": 0})),
            None
        );
        assert_eq!(
            idle(json!({"suspendIdle": true, "suspendIdleHours": -1})),
            None
        );
        assert_eq!(
            idle(json!({"suspendIdle": true, "suspendIdleHours": "x"})),
            None
        );
        assert_eq!(
            idle(json!({"suspendIdle": true, "suspendIdleHours": 3})),
            Some(Duration::from_secs(3 * 3600))
        );
        assert_eq!(
            idle(json!({"suspendIdle": true, "suspendIdleHours": " 0.5 "})),
            Some(Duration::from_secs(1800))
        );
    }

    #[test]
    fn a_new_record_round_trips_like_the_windows() {
        let r = new_record(
            "id1",
            Some("be-x"),
            "/tmp/repo",
            true,
            Some("g1".into()),
            Some("p"),
            false,
            true,
            true,
        );
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["id"], "id1");
        assert_eq!(v["kind"], "chat");
        assert_eq!(v["groupId"], "g1");
        assert_eq!(v["createdBy"], "p");
        assert_eq!(v["suspended"], false);
        assert_eq!(v["muted"], true);
        assert_eq!(v["wantYolo"], true);
        assert_eq!(v["wantRemote"], false);
        assert_eq!(v["noSuspend"], false);
        assert!(v["pr"].is_null());
    }

    #[test]
    fn store_changes_keep_unknown_fields() {
        let mut view = StoreView::from_value(json!({
            "rev": 3,
            "settings": {"theme": "x"},
            "groups": [{"id": "g1", "name": "A", "dir": "/a", "color": "red"}],
            "sessions": [
                {"id": "s1", "cwd": "/a", "name": "one", "groupId": "g1", "suspended": false, "pr": {"prNumber": 2}},
                {"id": "s2", "cwd": "/a", "name": "two", "groupId": null, "suspended": true}
            ]
        }));
        set_suspended(&mut view, "s1", true);
        set_suspended(&mut view, "nope", true);
        view.sessions.retain(|r| r.id != "s2");
        let v = serde_json::to_value(view).unwrap();
        assert_eq!(v["settings"]["theme"], "x");
        assert_eq!(v["groups"][0]["color"], "red");
        assert_eq!(v["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(v["sessions"][0]["suspended"], true);
        assert_eq!(v["sessions"][0]["pr"]["prNumber"], 2);
    }

    #[test]
    fn stopping_is_refused_while_busy_or_asking() {
        assert_eq!(stop_refusal("w", false, "idle", false), None);
        assert_eq!(stop_refusal("w", false, "needs-attention", false), None);
        assert!(stop_refusal("w", true, "idle", false)
            .unwrap()
            .contains("incognito"));
        assert!(stop_refusal("w", false, "working", false)
            .unwrap()
            .contains("is working"));
        assert!(stop_refusal("w", false, "needs-attention", true)
            .unwrap()
            .contains("waiting on a prompt"));
    }

    #[test]
    fn a_paste_is_one_bracketed_block_with_carriage_returns() {
        assert_eq!(paste("a\nb\r\nc", true), "\x1b[200~a\rb\rc\x1b[201~");
        assert_eq!(paste("a\nb", false), "a\rb");
    }

    #[test]
    fn arguments_read_like_javascript() {
        assert!(!truthy(&json!(null)) && !truthy(&json!("")) && !truthy(&json!(0)));
        assert!(truthy(&json!("x")) && truthy(&json!(1)) && truthy(&json!([])));
        assert_eq!(refs_arg(&json!(["a", 5])), vec!["a", "5"]);
        assert!(refs_arg(&json!("a")).is_empty());
        assert_eq!(quoted(&["a".into(), "b".into()]), "\"a\", \"b\"");
    }

    #[test]
    fn peer_messages_carry_the_sender() {
        assert_eq!(
            peer_text("\"lead\" (id a1)", None, "hi"),
            "[Mandor: message from session \"lead\" (id a1); reply with send_message]\nhi"
        );
    }

    fn remote(routable: bool) -> Caller {
        Caller {
            id: "a1".into(),
            profile: None,
            from: Some(PeerFrom {
                machine: "Office PC".into(),
                routable,
                name: "lead".into(),
                yolo: false,
            }),
        }
    }

    #[test]
    fn creating_or_closing_on_another_machine_is_approved_here() {
        let mut settings = Settings::from_store(&json!({}));
        let create = remote_approval(
            "create_session",
            &json!({ "name": "FE-1", "group": "Web" }),
            "lead",
            "M2",
            &settings,
        )
        .unwrap();
        assert_eq!(create.title, "Start \"FE-1\" on M2?");
        assert_eq!(create.items, ["FE-1 (Web)"]);
        let args = json!({ "sessions": ["a", "b"] });
        let close = remote_approval("close_session", &args, "lead", "M2", &settings).unwrap();
        assert_eq!(close.items, ["a", "b"]);
        settings.close_without_approval = true;
        assert!(remote_approval("close_session", &args, "lead", "M2", &settings).is_none());
        for tool in [
            "send_message",
            "read_session",
            "list_sessions",
            "resume_session",
        ] {
            assert!(remote_approval(tool, &json!({}), "lead", "M2", &settings).is_none());
        }
    }

    #[test]
    fn a_caller_on_another_machine_is_told_apart_and_reachable() {
        let c = remote(true);
        let from = caller_label(&c, None);
        assert_eq!(from, "\"lead\" (id a1) on machine \"Office PC\"");
        assert_eq!(
            peer_text(&from, Some(&reply_to(&c)), "hi"),
            "[Mandor: message from session \"lead\" (id a1) on machine \"Office PC\"; reply with \
             send_message, session \"a1\" and machine \"Office PC\"]\nhi"
        );
        let m = first_message("brief", &from, &reply_to(&c));
        assert!(
            m.contains("with session \"a1\" and machine \"Office PC\".]"),
            "{m}"
        );
        assert!(reply_to(&remote(false)).contains("add it under Settings, Machines"));
        assert_eq!(
            reply_to(&Caller::local(("a1".into(), None))),
            "session \"a1\""
        );
    }
}
