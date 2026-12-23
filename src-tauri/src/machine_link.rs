//! Other machines inside the main window and API clients: one event socket per
//! machine any of them shows, relayed as `machine-event`, and commands forwarded
//! with `machine_invoke`. Terminal input goes over the socket, in order. Tokens
//! stay here; a window or client only names a machine.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

use crate::machines::{self, Machine};

const FIRST_RETRY: Duration = Duration::from_secs(1);
const MAX_RETRY: Duration = Duration::from_secs(15);
/// A peer that sleeps or drops off the network never closes the socket, so a
/// ping that goes unanswered this long ends it.
const PING_EVERY: Duration = Duration::from_secs(30);
const SILENT_LIMIT: Duration = Duration::from_secs(75);

/// A session's live output is relayed only to who shows it: every event
/// crosses into a webview or a network, and a busy peer streams a lot.
const STREAMS: [&str; 2] = ["chat-event", "pty-output"];

/// A session on a machine: (machine, session).
type SessionOn = (String, String);

/// Sends one event to an API client.
pub type Send = Box<dyn Fn(&str, &Value) + std::marker::Send>;

/// What one of the machines' viewers wants to hear.
#[derive(Default)]
struct Viewer {
    watch: HashSet<String>,
    shown: HashSet<SessionOn>,
    /// None for the main window.
    send: Option<Send>,
}

impl Viewer {
    fn wants(&self, machine: &str, event: &str, payload: &Value) -> bool {
        self.watch.contains(machine)
            && (!STREAMS.contains(&event)
                || payload["id"].as_str().is_some_and(|session| {
                    self.shown
                        .contains(&(machine.to_string(), session.to_string()))
                }))
    }
}

const WINDOW: u64 = 0;

/// Everyone who watches machines, and how each machine's link is doing.
#[derive(Default)]
struct Audience {
    viewers: HashMap<u64, Viewer>,
    states: HashMap<String, Value>,
}

type Shared = Arc<Mutex<Audience>>;

struct Link {
    task: JoinHandle<()>,
    input: UnboundedSender<String>,
}

#[derive(Default)]
pub struct Links {
    links: Mutex<HashMap<String, Link>>,
    audience: Shared,
    next_viewer: AtomicU64,
}

impl Links {
    /// Adds an API client, which watches nothing until `watch`.
    pub fn join(&self, send: Send) -> u64 {
        let id = self.next_viewer.fetch_add(1, Ordering::Relaxed) + 1;
        let viewer = Viewer {
            send: Some(send),
            ..Default::default()
        };
        self.audience.lock().unwrap().viewers.insert(id, viewer);
        id
    }

    pub fn leave(&self, app: &AppHandle, viewer: u64) {
        self.audience.lock().unwrap().viewers.remove(&viewer);
        self.sync(app);
    }

    /// Replaces what an API client hears, and tells it how those links are doing.
    pub fn watch(
        &self,
        app: &AppHandle,
        viewer: u64,
        watch: HashSet<String>,
        shown: HashSet<SessionOn>,
    ) {
        {
            let mut audience = self.audience.lock().unwrap();
            let Audience { viewers, states } = &mut *audience;
            let Some(v) = viewers.get_mut(&viewer) else {
                return;
            };
            if let Some(send) = &v.send {
                for state in watch.iter().filter_map(|id| states.get(id)) {
                    send("machine-link", state);
                }
            }
            v.watch = watch;
            v.shown = shown;
        }
        self.sync(app);
    }

    /// Connects to `id` anew, if someone watches it: its address or token changed.
    pub fn renew(&self, app: &AppHandle, id: &str) {
        if let Some(link) = self.links.lock().unwrap().remove(id) {
            link.task.abort();
        }
        self.audience.lock().unwrap().states.remove(id);
        self.sync(app);
    }

    fn window(&self, change: impl FnOnce(&mut Viewer)) {
        change(
            self.audience
                .lock()
                .unwrap()
                .viewers
                .entry(WINDOW)
                .or_default(),
        );
    }

    /// Links exactly the machines someone watches.
    fn sync(&self, app: &AppHandle) {
        // Locked first, so two callers can't apply their lists out of order.
        let mut links = self.links.lock().unwrap();
        let mut audience = self.audience.lock().unwrap();
        let wanted: HashSet<String> = audience
            .viewers
            .values()
            .flat_map(|v| v.watch.iter().cloned())
            .collect();
        links.retain(|id, link| {
            let keep = wanted.contains(id);
            if !keep {
                link.task.abort();
            }
            keep
        });
        audience.states.retain(|id, _| wanted.contains(id));
        for id in wanted {
            links.entry(id.clone()).or_insert_with(|| {
                let (input, rx) = unbounded_channel();
                let task =
                    tauri::async_runtime::spawn(run(app.clone(), id, self.audience.clone(), rx));
                Link { task, input }
            });
        }
    }
}

/// How this Mandor names itself to a peer. The peer drops the terminal sizes
/// it reported when the socket closes (pty::client_disconnected).
fn client_id() -> String {
    format!("machine-link-{}", machines::self_host())
}

fn ws_url(m: &Machine) -> Result<String, String> {
    let rest = m
        .url
        .strip_prefix("https://")
        .map(|r| format!("wss://{r}"))
        .or_else(|| m.url.strip_prefix("http://").map(|r| format!("ws://{r}")))
        .ok_or_else(|| format!("machine \"{}\" has an address Mandor can't use", m.name))?;
    Ok(format!("{rest}/ws?clientId={}", client_id()))
}

/// Passes an event on to the viewers that want it.
fn relay(app: &AppHandle, audience: &Audience, machine: &str, event: &str, payload: Value) {
    let wanting = |v: &&Viewer| v.wants(machine, event, &payload);
    let viewers: Vec<&Viewer> = audience.viewers.values().filter(wanting).collect();
    if viewers.is_empty() {
        return;
    }
    let ev = json!({ "machine": machine, "event": event, "payload": payload });
    for v in viewers {
        send_to(app, v, "machine-event", &ev);
    }
}

fn send_to(app: &AppHandle, viewer: &Viewer, name: &str, payload: &Value) {
    match &viewer.send {
        Some(send) => send(name, payload),
        None => drop(app.emit_to("main", name, payload)),
    }
}

fn emit_link(app: &AppHandle, audience: &Shared, id: &str, connected: bool, error: Option<String>) {
    let state = json!({ "machine": id, "connected": connected, "error": error });
    let mut audience = audience.lock().unwrap();
    for v in audience.viewers.values().filter(|v| v.watch.contains(id)) {
        send_to(app, v, "machine-link", &state);
    }
    audience.states.insert(id.to_string(), state);
}

/// The event and payload in one socket message from a peer.
fn parsed(text: &str) -> Option<(String, Value)> {
    let mut msg: Value = serde_json::from_str(text).ok()?;
    let event = msg.get("event")?.as_str()?.to_string();
    let payload = msg.get_mut("payload").map(Value::take);
    Some((event, payload.unwrap_or(Value::Null)))
}

async fn session(
    app: &AppHandle,
    m: &Machine,
    audience: &Shared,
    input: &mut UnboundedReceiver<String>,
) -> Result<(), String> {
    let mut req = ws_url(m)?
        .into_client_request()
        .map_err(|e| e.to_string())?;
    if !m.token.is_empty() {
        let bearer = HeaderValue::from_str(&format!("Bearer {}", m.token))
            .map_err(|_| "the saved token isn't valid in a header".to_string())?;
        req.headers_mut().insert("Authorization", bearer);
    }
    let (ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .map_err(|e| link_error(&m.name, &e))?;
    emit_link(app, audience, &m.id, true, None);
    let (mut tx, mut rx) = ws.split();
    let mut ping = tokio::time::interval(PING_EVERY);
    let mut heard = tokio::time::Instant::now();
    loop {
        tokio::select! {
            msg = rx.next() => match msg {
                Some(Ok(Message::Text(text))) => {
                    heard = tokio::time::Instant::now();
                    if let Some((event, payload)) = parsed(&text) {
                        relay(app, &audience.lock().unwrap(), &m.id, &event, payload);
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => heard = tokio::time::Instant::now(),
            },
            Some(text) = input.recv() => {
                if tx.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
            _ = ping.tick() => {
                if heard.elapsed() > SILENT_LIMIT || tx.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
        }
    }
    Err(format!("machine \"{}\" disconnected", m.name))
}

fn link_error(name: &str, e: &tokio_tungstenite::tungstenite::Error) -> String {
    use tokio_tungstenite::tungstenite::Error;
    match e {
        Error::Http(res) if res.status() == 401 => {
            format!("machine \"{name}\" refused the token; update it under Settings, Machines")
        }
        Error::Http(res) => format!("machine \"{name}\" answered HTTP {}", res.status()),
        Error::Io(_) => format!("machine \"{name}\" is offline: it can't be reached"),
        Error::Tls(_) => format!("machine \"{name}\" is offline: the secure connection failed"),
        _ => format!("machine \"{name}\" is offline"),
    }
}

/// Keeps one machine's socket up until its task is aborted or the machine is
/// removed. Its record is read again on every attempt, so an edited address
/// or token applies on the next reconnect.
async fn run(app: AppHandle, id: String, audience: Shared, mut input: UnboundedReceiver<String>) {
    let mut delay = FIRST_RETRY;
    loop {
        // Keys typed while it was down would land late and out of context.
        while input.try_recv().is_ok() {}
        let Some(m) = machines::load().into_iter().find(|m| m.id == id) else {
            emit_link(
                &app,
                &audience,
                &id,
                false,
                Some("that machine was removed".into()),
            );
            return;
        };
        let started = tokio::time::Instant::now();
        let error = session(&app, &m, &audience, &mut input).await.err();
        emit_link(&app, &audience, &id, false, error);
        if started.elapsed() > MAX_RETRY {
            delay = FIRST_RETRY;
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(MAX_RETRY);
    }
}

/// The machines whose events the main window wants.
#[tauri::command]
pub fn machine_watch(app: AppHandle, links: State<Links>, ids: Vec<String>) {
    links.window(|v| v.watch = ids.into_iter().collect());
    links.sync(&app);
}

/// Types into a terminal session on a machine, over its socket so keys keep
/// their order.
#[tauri::command]
pub fn machine_input(
    links: State<Links>,
    machine: String,
    id: String,
    data: String,
) -> Result<(), String> {
    let map = links.links.lock().unwrap();
    let link = map.get(&machine).ok_or("that machine isn't connected")?;
    link.input
        .send(json!({ "input": { "id": id, "data": data } }).to_string())
        .map_err(|_| "that machine isn't connected".to_string())
}

/// This window's size for a terminal session on a machine, reported under the
/// link's own client id so the peer forgets it when the link closes. With
/// `claim`, this window's size wins over other clients' (Take over display).
#[tauri::command]
pub async fn machine_resize(
    machine: String,
    id: String,
    cols: u16,
    rows: u16,
    claim: Option<bool>,
) -> Result<(), String> {
    if claim == Some(true) {
        let args = json!({ "id": id, "clientId": client_id() });
        machine_invoke(machine.clone(), "claim_control".into(), Some(args)).await?;
    }
    let args = json!({ "id": id, "cols": cols, "rows": rows, "clientId": client_id() });
    machine_invoke(machine, "resize_pty".into(), Some(args)).await?;
    Ok(())
}

/// Copies a local file to a machine and returns its path there.
#[tauri::command]
pub async fn machine_upload(machine: String, path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let m = find(&machine)?;
        let file = std::path::Path::new(&path);
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let size = std::fs::metadata(file)
            .map_err(|e| format!("{name}: {e}"))?
            .len();
        if size > machines::MAX_UPLOAD_BYTES {
            return Err(format!("{name} is over 50 MB"));
        }
        let bytes = std::fs::read(file).map_err(|e| format!("{name}: {e}"))?;
        machines::upload(&m, &name, &bytes)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn find(machine: &str) -> Result<Machine, String> {
    machines::load()
        .into_iter()
        .find(|m| m.id == machine)
        .ok_or_else(|| "that machine was removed".to_string())
}

/// The other machine's session the main window shows, if any.
#[tauri::command]
pub fn machine_show(links: State<Links>, machine: Option<String>, session: Option<String>) {
    links.window(|v| v.shown = machine.zip(session).into_iter().collect());
}

/// Runs one of a machine's remote API commands and returns its result.
#[tauri::command]
pub async fn machine_invoke(
    machine: String,
    command: String,
    args: Option<Value>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let m = find(&machine)?;
        machines::call(
            &m,
            &command,
            &args.unwrap_or_else(|| json!({})),
            machines::CALL_TIMEOUT,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(url: &str) -> Machine {
        Machine {
            id: "m1".into(),
            name: "studio-mac".into(),
            url: url.into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_socket_address_follows_the_scheme() {
        let host = machines::self_host();
        assert_eq!(
            ws_url(&machine("https://mandor.example.test")).unwrap(),
            format!("wss://mandor.example.test/ws?clientId=machine-link-{host}")
        );
        assert_eq!(
            ws_url(&machine("http://100.64.0.2:7420")).unwrap(),
            format!("ws://100.64.0.2:7420/ws?clientId=machine-link-{host}")
        );
        assert!(ws_url(&machine("ftp://x")).is_err());
    }

    #[test]
    fn peer_messages_carry_an_event() {
        assert_eq!(
            parsed(r#"{"event":"session-status","payload":{"id":"s"}}"#),
            Some(("session-status".into(), json!({"id": "s"})))
        );
        assert_eq!(parsed(r#"{"event":"x"}"#), Some(("x".into(), Value::Null)));
        assert_eq!(parsed("not json"), None);
        assert_eq!(parsed(r#"{"payload":{}}"#), None);
    }

    #[test]
    fn a_viewer_hears_its_machines_and_streams_only_what_it_shows() {
        let on = |m: &str, s: &str| (m.to_string(), s.to_string());
        let viewer = Viewer {
            watch: ["m1".into(), "m2".into()].into(),
            shown: [on("m1", "s1"), on("m3", "s1")].into(),
            send: None,
        };
        let s1 = json!({"id": "s1"});
        assert!(viewer.wants("m1", "chat-event", &s1));
        assert!(viewer.wants("m1", "pty-output", &s1));
        assert!(!viewer.wants("m1", "chat-event", &json!({"id": "s2"})));
        assert!(!viewer.wants("m2", "chat-event", &s1));
        assert!(viewer.wants("m2", "chat-exit", &s1));
        assert!(viewer.wants("m2", "store-update", &json!({"profileId": ""})));
        assert!(!viewer.wants("m3", "chat-event", &s1), "not watched");
        assert!(!viewer.wants("m3", "session-status", &s1));
    }
}
