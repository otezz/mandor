//! Session management for any client (the window, a browser, a native app):
//! list, create, resume, suspend and close sessions in one call each, plus the
//! idle auto-suspend sweep. Each change starts or stops claude and saves the
//! session list, whose `store-update` brings every other client up to date.
//!
//! Unlike the session tools (`session_tools.rs`), these act for the user: no
//! approval, and a working session can be suspended or closed.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::app::App;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::chat::ChatState;
use crate::pty::PtyState;
use crate::session_tools::{
    add_recent_dir, auto_group_for, blocking, close_now, extra_flag, extra_str, idle_for,
    new_record, record_flag, refusal_of, running, snapshot, snapshot_now, spawn, start_saved,
    stop_and_wait, suspend_now, with_prefix, Fresh,
};
use crate::store::SessionRecord;

const SWEEP_EVERY: Duration = Duration::from_secs(60);
// Clients report what they show at least once a minute; a client that stops
// (a phone asleep, a closed window) stops protecting its sessions after this.
const VIEWING_TTL: Duration = Duration::from_secs(180);

pub async fn session_list(app: App, profile_id: Option<String>) -> Result<Value, String> {
    blocking(move || Ok(list(&app, profile_id.as_deref()))).await
}

/// Groups and sessions in sidebar order. A session is its saved record plus
/// its display name and live state.
fn list(app: &App, profile: Option<&str>) -> Value {
    let snap = snapshot_now(app, profile);
    let store = crate::store::read(app.state(), profile.unwrap_or(""));
    let idle: HashMap<&str, Duration> = snap
        .entries
        .iter()
        .filter_map(|e| Some((e.id.as_str(), idle_for(app, &e.id)?)))
        .collect();
    let ids: Vec<String> = snap.entries.iter().map(|e| e.id.clone()).collect();
    let said = crate::sessions::last_said(&ids, profile);
    let now_ms = now_ms();
    let sessions: Vec<Value> = snap
        .entries
        .iter()
        .map(|e| {
            let mut v = match &e.record {
                Some(r) => serde_json::to_value(r).unwrap_or_else(|_| json!({})),
                None => json!({ "cwd": e.folder }),
            };
            let (waiting, tasks) = e
                .live
                .as_ref()
                .and_then(|rt| {
                    rt.lock()
                        .ok()
                        .map(|mut rt| (rt.waiting(), rt.background_tasks()))
                })
                .unwrap_or_default();
            let kind = if app.state::<ChatState>().is_running(&e.id) {
                Some("chat")
            } else if app.state::<PtyState>().is_running(&e.id) {
                Some("terminal")
            } else {
                None
            };
            let obj = v.as_object_mut().expect("a record serializes to an object");
            let limit = e.record.as_ref();
            match limit.and_then(|r| crate::limits::shown(r, &snap.settings)) {
                Some(limit) => obj.insert("limitStop".into(), limit),
                None => obj.remove("limitStop"),
            };
            let record = e.record.as_ref();
            if let Some(cut_off) = record.and_then(|r| crate::cut_off::shown(app, r)) {
                obj.insert("cutOff".into(), cut_off);
            }
            if let Some(on) = record.and_then(|r| crate::cut_off::goes_on(r, &snap.settings)) {
                obj.insert(crate::cut_off::CHOICE.into(), json!(on));
            }
            obj.insert("id".into(), json!(e.id));
            obj.insert("name".into(), json!(e.name));
            if let Some(kind) = kind {
                obj.insert("kind".into(), json!(kind));
            }
            obj.insert("status".into(), json!(e.status));
            obj.insert("live".into(), json!(e.live.is_some()));
            obj.insert("waiting".into(), json!(waiting));
            obj.insert("backgroundTasks".into(), json!(tasks));
            if app.state::<PtyState>().is_incognito(&e.id) {
                obj.insert("incognito".into(), json!(true));
            }
            let idle = idle.get(e.id.as_str()).copied();
            obj.insert("idleMs".into(), json!(idle.map(|d| d.as_millis() as u64)));
            obj.insert(
                "lastActiveAt".into(),
                json!(last_active_at(now_ms, idle, said.get(&e.id).copied())),
            );
            v
        })
        .collect();
    json!({
        "rev": store.get("rev").cloned().unwrap_or(json!(0)),
        "groups": snap.groups,
        "sessions": sessions,
        "limits": app.state::<crate::limits::Known>().of(profile),
    })
}

pub(crate) fn now_ms() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |d| d.as_millis() as u64)
}

/// How long a session is idle: since something was last `said` in one that Mandor's own start
/// brought back, whose claude has not been there for as long.
fn idle_since(now_ms: u64, idle: Duration, said: Option<u64>) -> Duration {
    said.map_or(idle, |said| {
        Duration::from_millis(now_ms.saturating_sub(said))
    })
}

/// Epoch ms of a session's last activity: when something was last said in it, or
/// its idle time while nothing has been.
fn last_active_at(now_ms: u64, idle: Option<Duration>, said: Option<u64>) -> Option<u64> {
    said.or_else(|| Some(now_ms.saturating_sub(idle?.as_millis() as u64)))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NewSession {
    pub cwd: String,
    pub name: Option<String>,
    /// The group whose folder holds `cwd` when absent, none when empty.
    pub group_id: Option<String>,
    /// "chat", "terminal", or "incognito": a terminal session that keeps
    /// nothing on disk. The chat-by-default setting when absent.
    pub kind: Option<String>,
    pub model: Option<String>,
    pub worktree: Option<bool>,
    pub yolo: bool,
    pub remote_control: Option<bool>,
    /// The first message.
    pub prompt: Option<String>,
    /// A transcript's session id (from list_sessions) to continue instead of
    /// starting fresh; worktree, model and prompt then don't apply.
    pub resume: Option<String>,
}

/// Starts a fresh session and saves it; returns its saved record. Group,
/// worktree, model and remote control default to the settings.
pub async fn session_create(
    app: App,
    profile_id: Option<String>,
    options: NewSession,
) -> Result<SessionRecord, String> {
    blocking(move || create(&app, profile_id.as_deref(), options)).await
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn create(app: &App, profile: Option<&str>, o: NewSession) -> Result<SessionRecord, String> {
    let cwd = o.cwd.trim().to_string();
    if cwd.is_empty() {
        return Err("cwd is required".into());
    }
    if !Path::new(&cwd).is_dir() {
        return Err(format!("no folder {cwd}"));
    }
    let snap = snapshot_now(app, profile);
    let group = match o.group_id.as_deref().map(str::trim) {
        Some("") => None,
        Some(id) => Some(
            snap.groups
                .iter()
                .find(|g| g.id == id)
                .ok_or_else(|| format!("no group {id}"))?,
        ),
        None => auto_group_for(&snap.groups, &cwd)
            .and_then(|id| snap.groups.iter().find(|g| g.id == id)),
    };
    let group_extra = group.map(|g| &g.extra);
    let incognito = o.kind.as_deref() == Some("incognito");
    let chat = match o.kind.as_deref() {
        Some("incognito") => false,
        None => snap.settings.chat_by_default,
        Some("chat") => true,
        Some("terminal") => false,
        Some(k) => return Err(format!("unknown kind {k}; use chat, terminal or incognito")),
    };
    let name = non_empty(o.name)
        .map(|n| with_prefix(group_extra.map_or("", |x| extra_str(x, "namePrefix")), &n));
    let worktree = o
        .worktree
        .unwrap_or_else(|| group_extra.is_some_and(|x| extra_flag(x, "worktree")));
    if worktree && o.resume.is_none() {
        crate::worktree::can_be_made(&cwd, profile)?;
    }
    let model = non_empty(match o.model {
        // An empty one asks for claude's own default, over the group's.
        Some(m) => Some(m),
        None => group_extra.map(|x| extra_str(x, "model").to_string()),
    });
    let remote = o.remote_control.unwrap_or(snap.settings.remote_by_default);
    let group_id = group.map(|g| g.id.clone());
    let resume = non_empty(o.resume);
    if let Some(r) = &resume {
        if incognito {
            return Err("an incognito session can't continue another".into());
        }
        if !is_session_id(r) {
            return Err(format!("not a session id: {r}"));
        }
        if snap.entries.iter().any(|e| &e.id == r) {
            return Err("that session is already in the list; open it there".into());
        }
    }
    let fresh = resume.is_none().then(|| Fresh {
        name: name.clone(),
        worktree,
        model,
        prompt: non_empty(o.prompt),
        incognito,
    });
    let id = resume.unwrap_or_else(crate::chat::new_uuid);

    // Started before it is saved, so every client shows it live from the first.
    spawn(app, chat, &id, &cwd, profile, o.yolo, remote, fresh)
        .map_err(|e| format!("claude failed to start in {cwd}: {e}"))?;
    let mut record = new_record(
        &id,
        name.as_deref(),
        &cwd,
        chat,
        group_id,
        None,
        remote,
        false,
        o.yolo,
    );
    if incognito {
        record.extra.insert("incognito".into(), json!(true));
        return Ok(record);
    }
    let saved = record.clone();
    crate::store::update(app, profile.unwrap_or(""), |view| {
        view.sessions.push(saved);
        add_recent_dir(&mut view.extra, &cwd);
        Ok(())
    })?;
    Ok(record)
}

/// A transcript id as claude names them: hex and dashes, nothing that could
/// reach outside the store as a path or a flag.
fn is_session_id(s: &str) -> bool {
    s.len() == 36 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// Starts a suspended, stopped or exited session again with its history. Does
/// nothing when it is already running.
pub async fn session_resume(
    app: App,
    profile_id: Option<String>,
    id: String,
) -> Result<(), String> {
    let snap = snapshot(&app, profile_id.clone()).await?;
    let e = snap
        .entries
        .iter()
        .find(|e| e.id == id)
        .ok_or_else(|| format!("no session {id}"))?;
    if e.live.is_some() {
        return Ok(());
    }
    let record = e
        .record
        .clone()
        .ok_or_else(|| format!("session {id} isn't saved"))?;
    drop(snap);
    start_saved(&app, profile_id, record).await
}

/// Starts a session again with its history, stopping it first if it runs, so
/// a changed YOLO or view takes effect. With `kind`, it switches to that view;
/// a session that isn't running then only saves it, to start in it later.
pub async fn session_restart(
    app: App,
    profile_id: Option<String>,
    id: String,
    kind: Option<String>,
) -> Result<(), String> {
    let kind = match kind.as_deref() {
        None | Some("chat") | Some("terminal") => kind,
        Some(k) => return Err(format!("unknown kind {k}; use chat or terminal")),
    };
    if app.state::<PtyState>().is_incognito(&id) {
        return Err("an incognito session can't be restarted; it would be lost".into());
    }
    let snap = snapshot(&app, profile_id.clone()).await?;
    let mut record = snap
        .entries
        .iter()
        .find(|e| e.id == id)
        .ok_or_else(|| format!("no session {id}"))?
        .record
        .clone()
        .ok_or_else(|| format!("session {id} isn't saved yet; try again shortly"))?;
    drop(snap);
    let switching = kind.is_some();
    if let Some(k) = kind {
        record.kind = Some(k);
    }
    if switching && !running(&app, &id) {
        let (kind, profile) = (record.kind, profile_id.unwrap_or_default());
        return blocking(move || {
            crate::store::update(&app, &profile, |view| {
                if let Some(r) = view.sessions.iter_mut().find(|r| r.id == id) {
                    r.kind = kind;
                }
                Ok(())
            })
        })
        .await;
    }
    stop_and_wait(&app, std::slice::from_ref(&id)).await;
    start_saved(&app, profile_id, record).await
}

/// Stops a running session, keeping it in the list to resume later. Does
/// nothing when it isn't running.
pub async fn session_suspend(
    app: App,
    profile_id: Option<String>,
    id: String,
) -> Result<(), String> {
    if app.state::<PtyState>().is_incognito(&id) {
        return Err("an incognito session can't be suspended; close it instead".into());
    }
    if !running(&app, &id) {
        return Ok(());
    }
    let snap = snapshot(&app, profile_id.clone()).await?;
    if !snap
        .entries
        .iter()
        .any(|e| e.id == id && e.record.is_some())
    {
        return Err(format!("session {id} isn't saved yet; try again shortly"));
    }
    drop(snap);
    suspend_now(&app, profile_id, id).await
}

/// Stops the session if it runs and removes it from the list. Its transcript
/// stays on disk, so Resume can still open it.
pub async fn session_close(app: App, profile_id: Option<String>, id: String) -> Result<(), String> {
    close_now(&app, profile_id, vec![id]).await
}

// --- what clients show, which the idle sweep leaves running ---

#[derive(Default)]
pub struct Viewing(Mutex<HashMap<String, View>>);

struct View {
    ids: Vec<String>,
    /// The user is at this client now.
    focused: bool,
    at: Instant,
}

impl Viewing {
    fn set(&self, client_id: String, ids: Vec<String>, focused: bool, at: Instant) {
        if let Ok(mut m) = self.0.lock() {
            if ids.is_empty() && !focused {
                m.remove(&client_id);
            } else {
                m.insert(client_id, View { ids, focused, at });
            }
        }
    }

    /// Drops a disconnected client's reports: its own and its pages'
    /// (`<clientId>:<page>`).
    pub fn forget(&self, client_id: &str) {
        if let Ok(mut m) = self.0.lock() {
            m.retain(|k, _| {
                k != client_id
                    && !k
                        .strip_prefix(client_id)
                        .is_some_and(|rest| rest.starts_with(':'))
            });
        }
    }

    fn shown(&self, now: Instant) -> HashSet<String> {
        let Ok(mut m) = self.0.lock() else {
            return HashSet::new();
        };
        m.retain(|_, v| now.duration_since(v.at) < VIEWING_TTL);
        m.values().flat_map(|v| v.ids.iter().cloned()).collect()
    }

    /// The user is at one of the clients, which shows them what happens.
    pub fn focused(&self, now: Instant) -> bool {
        let fresh = |v: &View| v.focused && now.duration_since(v.at) < VIEWING_TTL;
        self.0.lock().is_ok_and(|m| m.values().any(fresh))
    }
}

/// The sessions a client shows now (all of them, replacing its last report).
/// Report again at least once a minute while they stay shown.
pub fn set_viewing(state: &Viewing, client_id: String, ids: Vec<String>, focused: Option<bool>) {
    state.set(client_id, ids, focused == Some(true), Instant::now());
}

/// The sessions that Mandor's own start brought back. Nobody used them for that, so they stay as
/// idle as they were.
#[derive(Default)]
pub struct CarriedOn(Mutex<HashSet<String>>);

impl CarriedOn {
    fn add(&self, id: String) {
        if let Ok(mut ids) = self.0.lock() {
            ids.insert(id);
        }
    }

    /// The next start of this session is the user's.
    pub fn forget(&self, id: &str) {
        if let Ok(mut ids) = self.0.lock() {
            ids.remove(id);
        }
    }

    fn has(&self, id: &str) -> bool {
        self.0.lock().is_ok_and(|ids| ids.contains(id))
    }
}

/// "Resume sessions on start", which each profile sets for itself: starts each saved session
/// that isn't running or suspended, in sidebar order and spaced out.
pub async fn resume_on_start(app: App) {
    let Ok(profiles) = blocking(|| Ok(crate::pull_requests::profiles())).await else {
        return;
    };
    for profile in profiles {
        resume_profile(&app, Some(profile).filter(|p| !p.is_empty())).await;
    }
}

async fn resume_profile(app: &App, profile: Option<String>) {
    let store = crate::store::read(app.state(), profile.as_deref().unwrap_or(""));
    if store["settings"]["resumeOnStart"] != true {
        return;
    }
    let Ok(snap) = snapshot(app, profile.clone()).await else {
        return;
    };
    let records: Vec<SessionRecord> = snap.entries.into_iter().filter_map(|e| e.record).collect();
    for record in to_resume(records, |id| running(app, id)) {
        let id = record.id.clone();
        match start_saved(app, profile.clone(), record).await {
            Ok(()) => app.state::<CarriedOn>().add(id),
            Err(e) => eprintln!("[mandor] couldn't resume {id} on start: {e}"),
        }
        tokio::time::sleep(RESUME_GAP).await;
    }
}

const RESUME_GAP: Duration = Duration::from_millis(400);

fn to_resume(records: Vec<SessionRecord>, running: impl Fn(&str) -> bool) -> Vec<SessionRecord> {
    records
        .into_iter()
        .filter(|r| r.suspended != Some(true) && !running(&r.id))
        .collect()
}

/// Suspends sessions idle longer than their profile's auto-suspend setting,
/// skipping any a client shows, one the user exempted, and one that is
/// working or waiting on a prompt. Has those go on that a limit stopped, too,
/// and looks at what claude's own files say of the limits.
pub fn spawn_idle_sweep(app: App) {
    crate::task::spawn(async move {
        let mut tick = tokio::time::interval(SWEEP_EVERY);
        tick.tick().await;
        crate::limits::look_in_files(&app).await;
        loop {
            tick.tick().await;
            crate::limits::look_in_files(&app).await;
            sweep(&app).await;
            crate::limits::go_on_when_reset(&app).await;
            crate::restart::for_update(&app).await;
        }
    });
}

async fn sweep(app: &App) {
    let mut profiles = app.state::<PtyState>().live_profiles();
    profiles.extend(app.state::<ChatState>().live_profiles());
    profiles.sort();
    profiles.dedup();
    for profile in profiles {
        let (app2, p) = (app.clone(), profile.clone());
        let Ok(due) = blocking(move || Ok(idle_due(&app2, p.as_deref()))).await else {
            continue;
        };
        for id in due {
            if let Err(e) = suspend_now(app, profile.clone(), id.clone()).await {
                eprintln!("[mandor] auto-suspend {id}: {e}");
            }
        }
    }
}

/// Suspending would kill them.
fn has_background_tasks(e: &crate::mcp::Entry) -> bool {
    let live = e.live.as_ref();
    live.is_some_and(|rt| rt.lock().is_ok_and(|rt| rt.background_tasks() > 0))
}

fn idle_due(app: &App, profile: Option<&str>) -> Vec<String> {
    let snap = snapshot_now(app, profile);
    let Some(limit) = snap.settings.suspend_idle else {
        return Vec::new();
    };
    let shown = app.state::<Viewing>().shown(Instant::now());
    let carried_on = app.state::<CarriedOn>();
    let ids = snap.entries.iter().map(|e| e.id.clone());
    let ids: Vec<String> = ids.filter(|id| carried_on.has(id)).collect();
    let said = crate::sessions::last_said(&ids, profile);
    let now_ms = now_ms();
    let idle = |id: &str| {
        Some(idle_since(
            now_ms,
            idle_for(app, id)?,
            said.get(id).copied(),
        ))
    };
    snap.entries
        .iter()
        .filter(|e| e.live.is_some() && e.record.is_some())
        .filter(|e| !shown.contains(&e.id) && !record_flag(e, "noSuspend"))
        .filter(|e| !has_background_tasks(e))
        .filter(|e| idle(&e.id).is_some_and(|idle| idle >= limit))
        .filter(|e| refusal_of(app, e).is_none())
        .map(|e| e.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_on_start_skips_suspended_and_running_sessions() {
        let rec = |id: &str, suspended: Option<bool>| -> SessionRecord {
            serde_json::from_value(json!({ "id": id, "suspended": suspended })).unwrap()
        };
        let picked = to_resume(
            vec![
                rec("a", None),
                rec("b", Some(true)),
                rec("c", Some(false)),
                rec("d", None),
            ],
            |id| id == "d",
        );
        let ids: Vec<&str> = picked.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["a", "c"]);
    }

    #[test]
    fn last_active_at_is_the_last_message_even_right_after_a_resume() {
        let now = 1_800_000_000_000;
        let idle = Some(Duration::from_secs(61));
        assert_eq!(last_active_at(now, idle, Some(5)), Some(5));
        assert_eq!(last_active_at(now, None, Some(5)), Some(5));
        assert_eq!(last_active_at(now, idle, None), Some(now - 61_000));
        assert_eq!(last_active_at(now, None, None), None);
        assert_eq!(last_active_at(10, idle, None), Some(0));
    }

    #[test]
    fn a_session_that_mandor_brought_back_stays_as_idle_as_it_was() {
        let (now, day) = (1_800_000_000_000, Duration::from_secs(86_400));
        let idle = Duration::from_secs(60);
        let said = now - day.as_millis() as u64;
        assert_eq!(idle_since(now, idle, Some(said)), day);
        assert_eq!(idle_since(now, idle, None), idle);
        assert_eq!(idle_since(now, idle, Some(now + 5)), Duration::ZERO);

        let carried_on = CarriedOn::default();
        carried_on.add("a".into());
        assert!(carried_on.has("a") && !carried_on.has("b"));
        carried_on.forget("a");
        assert!(!carried_on.has("a"));
    }

    #[test]
    fn a_focused_client_counts_until_its_report_is_old() {
        let v = Viewing::default();
        let t0 = Instant::now();
        v.set("a".into(), vec!["s1".into()], false, t0);
        assert!(!v.focused(t0));
        v.set("a".into(), vec![], true, t0);
        assert!(v.focused(t0), "with nothing shown too");
        assert!(!v.focused(t0 + VIEWING_TTL));
        v.forget("a");
        assert!(!v.focused(t0));
    }

    #[test]
    fn viewing_replaces_expires_and_forgets() {
        let v = Viewing::default();
        let t0 = Instant::now();
        v.set("a".into(), vec!["s1".into(), "s2".into()], false, t0);
        v.set("b".into(), vec!["s3".into()], false, t0);
        v.set("a".into(), vec!["s2".into()], false, t0);
        let ids = |now| {
            let mut ids: Vec<String> = v.shown(now).into_iter().collect();
            ids.sort();
            ids
        };
        assert_eq!(ids(t0), ["s2", "s3"]);
        v.set("b".into(), vec![], false, t0);
        assert_eq!(ids(t0), ["s2"]);
        v.set("b".into(), vec!["s3".into()], false, t0 + VIEWING_TTL);
        assert_eq!(ids(t0 + VIEWING_TTL), ["s3"]);
        v.forget("b");
        assert!(ids(t0 + VIEWING_TTL).is_empty());
    }

    #[test]
    fn forget_drops_the_clients_pages_only() {
        let v = Viewing::default();
        let t0 = Instant::now();
        v.set("c".into(), vec!["s1".into()], false, t0);
        v.set("c:p1".into(), vec!["s2".into()], false, t0);
        v.set("cx:p1".into(), vec!["s3".into()], false, t0);
        v.forget("c");
        assert_eq!(v.shown(t0).into_iter().collect::<Vec<_>>(), ["s3"]);
    }

    #[test]
    fn new_session_options_default_when_absent() {
        let o: NewSession = serde_json::from_value(json!({ "cwd": "/x" })).unwrap();
        assert_eq!(o.cwd, "/x");
        assert!(o.kind.is_none() && o.worktree.is_none() && o.remote_control.is_none());
        assert!(!o.yolo);
        let o: NewSession = serde_json::from_value(json!({
            "cwd": "/x", "groupId": "g", "kind": "terminal", "remoteControl": true, "yolo": true
        }))
        .unwrap();
        assert_eq!(o.group_id.as_deref(), Some("g"));
        assert_eq!(o.remote_control, Some(true));
        assert!(o.yolo);
    }

    #[test]
    fn a_resume_id_must_look_like_a_session_id() {
        assert!(is_session_id("d1047d24-164e-4fb2-9c26-3e3e3ba62f1a"));
        for bad in [
            "",
            "--help",
            "../../etc/passwd",
            "d1047d24-164e-4fb2-9c26-3e3e3ba62f1",
        ] {
            assert!(!is_session_id(bad), "{bad}");
        }
    }

    #[test]
    fn non_empty_trims_and_drops_blanks() {
        assert_eq!(non_empty(Some("  a ".into())), Some("a".into()));
        assert_eq!(non_empty(Some("   ".into())), None);
        assert_eq!(non_empty(None), None);
    }
}
