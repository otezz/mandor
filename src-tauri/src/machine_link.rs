//! Other machines inside the main window: one event socket per machine it
//! shows, relayed as `machine-event`, and commands forwarded with
//! `machine_invoke`. Tokens stay here; the window only names a machine.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter, State};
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

#[derive(Default)]
pub struct Links(Mutex<HashMap<String, JoinHandle<()>>>);

fn ws_url(m: &Machine) -> Result<String, String> {
    let rest = m
        .url
        .strip_prefix("https://")
        .map(|r| format!("wss://{r}"))
        .or_else(|| m.url.strip_prefix("http://").map(|r| format!("ws://{r}")))
        .ok_or_else(|| format!("machine \"{}\" has an address Mandor can't use", m.name))?;
    let client = format!("machine-link-{}", machines::self_host());
    Ok(format!("{rest}/ws?clientId={client}"))
}

fn emit_link(app: &AppHandle, id: &str, connected: bool, error: Option<String>) {
    let _ = app.emit_to(
        "main",
        "machine-link",
        json!({ "machine": id, "connected": connected, "error": error }),
    );
}

/// What one socket message from a peer becomes in this window, if anything.
fn relayed(id: &str, text: &str) -> Option<Value> {
    let msg: Value = serde_json::from_str(text).ok()?;
    let event = msg.get("event")?.as_str()?;
    Some(
        json!({ "machine": id, "event": event, "payload": msg.get("payload").cloned().unwrap_or(Value::Null) }),
    )
}

async fn session(app: &AppHandle, m: &Machine) -> Result<(), String> {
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
    emit_link(app, &m.id, true, None);
    let (mut tx, mut rx) = ws.split();
    let mut ping = tokio::time::interval(PING_EVERY);
    let mut heard = tokio::time::Instant::now();
    loop {
        tokio::select! {
            msg = rx.next() => match msg {
                Some(Ok(Message::Text(text))) => {
                    heard = tokio::time::Instant::now();
                    if let Some(ev) = relayed(&m.id, &text) {
                        let _ = app.emit_to("main", "machine-event", ev);
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => heard = tokio::time::Instant::now(),
            },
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
async fn run(app: AppHandle, id: String) {
    let mut delay = FIRST_RETRY;
    loop {
        let Some(m) = machines::load().into_iter().find(|m| m.id == id) else {
            emit_link(&app, &id, false, Some("that machine was removed".into()));
            return;
        };
        let started = tokio::time::Instant::now();
        let error = session(&app, &m).await.err();
        emit_link(&app, &id, false, error);
        if started.elapsed() > MAX_RETRY {
            delay = FIRST_RETRY;
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(MAX_RETRY);
    }
}

/// The machines whose events the main window wants; others stop.
#[tauri::command]
pub fn machine_watch(app: AppHandle, links: State<Links>, ids: Vec<String>) {
    let mut tasks = links.0.lock().unwrap();
    tasks.retain(|id, task| {
        let keep = ids.contains(id);
        if !keep {
            task.abort();
        }
        keep
    });
    for id in ids {
        tasks
            .entry(id.clone())
            .or_insert_with(|| tauri::async_runtime::spawn(run(app.clone(), id)));
    }
}

/// Runs one of a machine's remote API commands and returns its result.
#[tauri::command]
pub async fn machine_invoke(
    machine: String,
    command: String,
    args: Option<Value>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let m = machines::load()
            .into_iter()
            .find(|m| m.id == machine)
            .ok_or("that machine was removed")?;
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
    fn peer_events_are_tagged_with_their_machine() {
        let ev = relayed(
            "m1",
            r#"{"event":"session-status","payload":{"id":"s","status":"idle"}}"#,
        );
        assert_eq!(
            ev,
            Some(
                json!({"machine": "m1", "event": "session-status", "payload": {"id": "s", "status": "idle"}})
            )
        );
        assert_eq!(relayed("m1", "not json"), None);
        assert_eq!(relayed("m1", r#"{"payload":{}}"#), None);
    }
}
