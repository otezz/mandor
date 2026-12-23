//! Client for a running Mandor's remote API (docs/api.md): `invoke` over HTTP and
//! one WebSocket for events and terminal input.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use futures::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest, http::HeaderValue};

#[derive(Clone)]
pub struct Api {
    inner: Arc<Inner>,
}

struct Inner {
    base: String,
    token: String,
    client_id: String,
    readonly: bool,
    agent: ureq::Agent,
    input: mpsc::UnboundedSender<String>,
    input_rx: std::sync::Mutex<Option<mpsc::UnboundedReceiver<String>>>,
}

/// The commands a read-only client may call: they never change the server's state.
const READ_COMMANDS: &[&str] = &[
    "session_list",
    "get_store",
    "get_profiles",
    "machines_list",
    "chat_snapshot",
    "chat_history",
    "chat_image",
    "chat_status",
    "chat_location",
    "running_ptys",
    "pending_approvals",
    "list_sessions",
    "browse_dir",
];

pub struct Event {
    pub name: String,
    pub payload: Value,
}

impl Api {
    /// `readonly` (MANDOR_READONLY=1) refuses every command that writes and drops
    /// terminal input, for pointing the client at a Mandor that must not be touched.
    pub fn new(base: String, token: String, readonly: bool) -> Self {
        let (input, input_rx) = mpsc::unbounded_channel();
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        Self {
            inner: Arc::new(Inner {
                base: base.trim_end_matches('/').to_owned(),
                token,
                client_id: format!("mandor-native-{}", uuid::Uuid::new_v4()),
                readonly,
                agent,
                input,
                input_rx: std::sync::Mutex::new(Some(input_rx)),
            }),
        }
    }

    pub fn readonly(&self) -> bool {
        self.inner.readonly
    }

    pub fn client_id(&self) -> &str {
        &self.inner.client_id
    }

    /// Blocking; call it off the UI thread.
    pub fn invoke(&self, command: &str, args: Value) -> Result<Value> {
        let what = match command {
            "machine_invoke" => args["command"].as_str().unwrap_or(command),
            _ => command,
        };
        if self.inner.readonly && !READ_COMMANDS.contains(&what) {
            return Err(anyhow!("{command}: refused, read-only client"));
        }
        let url = format!("{}/api/invoke/{command}", self.inner.base);
        let mut res = self
            .inner
            .agent
            .post(&url)
            .header("Authorization", &format!("Bearer {}", self.inner.token))
            .send_json(&args)
            .with_context(|| format!("invoke {command}"))?;
        let status = res.status().as_u16();
        let body: Value = res.body_mut().read_json().unwrap_or(Value::Null);
        if status == 200 {
            Ok(body)
        } else {
            let msg = body["error"]
                .as_str()
                .unwrap_or("request failed")
                .to_owned();
            Err(anyhow!("{command}: {status} {msg}"))
        }
    }

    /// Runs a command on another machine, or here for `None`. Blocking, like `invoke`.
    pub fn invoke_on(&self, machine: Option<&String>, command: &str, args: Value) -> Result<Value> {
        match machine {
            None => self.invoke(command, args),
            Some(m) => self.invoke(
                "machine_invoke",
                json!({ "machine": m, "command": command, "args": args }),
            ),
        }
    }

    /// Where a file of this computer is for a session on `machine`: copied there first unless
    /// it is this computer. Blocking.
    pub fn place_file(&self, machine: Option<&String>, path: &Path) -> Result<String> {
        let here = self.is_here();
        if machine.is_none() && here {
            return Ok(path.to_string_lossy().into_owned());
        }
        let path = if here {
            path.to_string_lossy().into_owned()
        } else {
            self.upload(path)?
        };
        let Some(machine) = machine else {
            return Ok(path);
        };
        let args = json!({ "machine": machine, "path": path });
        let there = self.invoke("machine_upload", args)?;
        there
            .as_str()
            .map(str::to_owned)
            .context("the machine didn't say where the file is")
    }

    /// Whether the Mandor runs on this computer.
    fn is_here(&self) -> bool {
        let host = self.inner.base.split("://").last().unwrap_or_default();
        ["127.0.0.1", "localhost", "[::1]"].iter().any(|h| {
            host.strip_prefix(h)
                .is_some_and(|r| r.is_empty() || r.starts_with([':', '/']))
        })
    }

    fn upload(&self, path: &Path) -> Result<String> {
        if self.inner.readonly {
            return Err(anyhow!("refused, read-only client"));
        }
        let bytes = std::fs::read(path)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let mut res = self
            .inner
            .agent
            .post(format!("{}/api/upload", self.inner.base))
            .query("name", name)
            .header("Authorization", &format!("Bearer {}", self.inner.token))
            .send(&bytes[..])?;
        let body: Value = res.body_mut().read_json().unwrap_or(Value::Null);
        match body["path"].as_str() {
            Some(path) => Ok(path.to_owned()),
            None => Err(anyhow!(
                "{}",
                body["error"].as_str().unwrap_or("upload failed")
            )),
        }
    }

    /// Asks for these sessions' events, instead of those asked for before.
    pub fn show<'a>(&self, ids: impl Iterator<Item = &'a str>) {
        let ids: Vec<&str> = ids.collect();
        let _ = self.inner.input.send(json!({ "show": ids }).to_string());
    }

    /// Asks for these machines' events, and for those of these sessions on them, until the
    /// socket closes.
    pub fn watch_machines<'a>(
        &self,
        ids: &[String],
        show: impl Iterator<Item = (&'a str, &'a str)>,
    ) {
        let show = show.map(|(machine, session)| json!({ "machine": machine, "session": session }));
        let show: Vec<Value> = show.collect();
        let msg = json!({ "machines": { "watch": ids, "show": show } }).to_string();
        let _ = self.inner.input.send(msg);
    }

    /// Terminal input over the socket: ordered and cheap per keystroke.
    pub fn send_input(&self, machine: Option<&str>, id: &str, data: &str) {
        if self.inner.readonly {
            return;
        }
        let mut input = json!({ "id": id, "data": data });
        if let Some(machine) = machine {
            input["machine"] = json!(machine);
        }
        let msg = json!({ "input": input }).to_string();
        let _ = self.inner.input.send(msg);
    }

    /// Runs the socket on its own thread and calls `on_event` there for each server event.
    /// Reconnects with a short backoff; `on_connect` runs after every (re)connect so the
    /// caller can reload state, since events are not replayed.
    pub fn start_events(
        &self,
        on_event: impl Fn(Event) + Send + 'static,
        on_connect: impl Fn() + Send + 'static,
    ) {
        let api = self.clone();
        let mut input_rx = self
            .inner
            .input_rx
            .lock()
            .unwrap()
            .take()
            .expect("start_events runs once");
        std::thread::Builder::new()
            .name("mandor-ws".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("tokio runtime");
                rt.block_on(async move {
                    loop {
                        match api.run_socket(&mut input_rx, &on_event, &on_connect).await {
                            Ok(()) => log::info!("socket closed"),
                            Err(e) => log::warn!("socket error: {e:#}"),
                        }
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                });
            })
            .expect("spawn socket thread");
    }

    async fn run_socket(
        &self,
        input_rx: &mut mpsc::UnboundedReceiver<String>,
        on_event: &impl Fn(Event),
        on_connect: &impl Fn(),
    ) -> Result<()> {
        let ws_base = self
            .inner
            .base
            .replacen("http://", "ws://", 1)
            .replacen("https://", "wss://", 1);
        let url = format!(
            "{ws_base}/ws?clientId={}&streams=shown",
            self.inner.client_id
        );
        let mut req = url.into_client_request()?;
        req.headers_mut().insert(
            "Authorization",
            HeaderValue::from_str(&format!("Bearer {}", self.inner.token))?,
        );
        let (ws, _) = tokio_tungstenite::connect_async(req).await?;
        let (mut tx, mut rx) = ws.split();
        on_connect();
        let mut ping = tokio::time::interval(Duration::from_secs(30));
        loop {
            tokio::select! {
                msg = rx.next() => {
                    let Some(msg) = msg else { return Ok(()) };
                    match msg? {
                        Message::Text(text) => {
                            let Ok(mut v) = serde_json::from_str::<Value>(&text) else { continue };
                            let name = v["event"].as_str().unwrap_or_default().to_owned();
                            on_event(Event { name, payload: v["payload"].take() });
                        }
                        Message::Close(_) => return Ok(()),
                        _ => {}
                    }
                }
                Some(input) = input_rx.recv() => tx.send(Message::Text(input.into())).await?,
                _ = ping.tick() => tx.send(Message::Ping(Vec::new().into())).await?,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_stays_where_it_is_on_this_computer() {
        let api = |url: &str| Api::new(url.into(), String::new(), true);
        let place = |url: &str| api(url).place_file(None, Path::new("/a/b.rs")).ok();
        assert_eq!(place("http://127.0.0.1:7420"), Some("/a/b.rs".into()));
        assert_eq!(place("http://localhost"), Some("/a/b.rs".into()));
        // Refused: it would have to be copied.
        assert_eq!(place("http://localhost.example"), None);
        assert_eq!(place("https://mandor.example"), None);
    }
}

/// The token from `MANDOR_TOKEN`, or from the `token` field of the JSON file at
/// `MANDOR_TOKEN_FILE` (a peer's remote.json). Never logged.
pub fn token_from_env() -> Result<String> {
    if let Ok(t) = std::env::var("MANDOR_TOKEN") {
        return Ok(t);
    }
    let path = std::env::var("MANDOR_TOKEN_FILE")
        .context("set MANDOR_TOKEN or MANDOR_TOKEN_FILE (a remote.json with a token field)")?;
    let v: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    v["token"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("no token in {path}"))
}
