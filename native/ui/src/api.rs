//! Client for a running Mandor's remote API (docs/api.md): `invoke` over HTTP and
//! one WebSocket for events and terminal input.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use futures::{SinkExt as _, StreamExt as _};
use rune::FileHandle;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::{
    self, Message,
    client::IntoClientRequest,
    http::{HeaderMap, HeaderValue},
};

#[derive(Clone)]
pub struct Api {
    inner: Arc<Inner>,
}

/// The address and the token.
type Access = (String, String);

struct Inner {
    access: std::sync::RwLock<Access>,
    /// Looks up the access again, as it can change while Mandor is away.
    look_up: Option<Box<dyn Fn() -> Option<Access> + Send + Sync>>,
    service_token: Option<ServiceToken>,
    client_id: String,
    readonly: bool,
    agent: ureq::Agent,
    input: mpsc::UnboundedSender<String>,
    input_rx: std::sync::Mutex<Option<mpsc::UnboundedReceiver<String>>>,
    /// Has the socket's thread look whether it is still connected, or closed.
    nudge: Notify,
    closed: AtomicBool,
    up: AtomicBool,
    /// It is one of the `directs` of another.
    direct: bool,
    /// The other computers there is a connection of their own to, by their id.
    directs: std::sync::RwLock<HashMap<String, Direct>>,
}

struct Direct {
    api: Api,
    /// What this Mandor calls that computer, when it can pass things on to it.
    relay: Option<String>,
}

/// The commands a read-only client may call: they never change the server's state.
type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// How long a connection may take, and stay silent although it was asked for a sign of life.
const PATIENCE: Duration = Duration::from_secs(15);
/// The same while somebody waits for it.
const HASTE: Duration = Duration::from_secs(2);
/// The least time from one try to connect to the next.
const PAUSE: Duration = Duration::from_secs(1);
/// That time for another computer that stays away, which may well be off.
const LONG_PAUSE: Duration = Duration::from_secs(15);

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
    "detect_editors",
    "detect_terminals",
    "remote_config",
];

/// Mandor is there, but the token isn't its own.
#[derive(Debug)]
pub struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Mandor doesn't accept this token.")
    }
}

impl std::error::Error for Refused {}

/// Cloudflare Access is in front of Mandor and didn't let the request through.
#[derive(Debug)]
pub struct Barred;

impl std::fmt::Display for Barred {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "Cloudflare Access doesn't let this through. It needs a service token that it accepts.",
        )
    }
}

impl std::error::Error for Barred {}

/// What Cloudflare Access lets a program through with, instead of somebody signing in.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceToken {
    pub id: String,
    pub secret: String,
}

/// Whether Cloudflare Access answered instead of Mandor: it sends a browser to its sign-in page,
/// and says no to a wrong service token.
fn barred(status: u16, headers: &HeaderMap) -> bool {
    let sign_in = || {
        let to = headers.get("location")?.to_str().ok()?.split_once("://")?.1;
        let host = to.split(['/', '?', '#', ':']).next()?.to_lowercase();
        Some(host == "cloudflareaccess.com" || host.ends_with(".cloudflareaccess.com"))
    };
    let own = |names: &[&str]| names.iter().any(|name| headers.contains_key(*name));
    match status {
        300..=399 => sign_in().unwrap_or(false),
        401 => own(&["cf-access-aud", "cf-access-domain"]),
        403 => own(&["cf-access-aud", "cf-access-domain", "cf-ray"]),
        _ => false,
    }
}

/// In words for the user; the log has the rest.
fn no_answer(base: &str, command: &str, e: &ureq::Error) -> anyhow::Error {
    log::warn!("{command}: {e}");
    match e {
        ureq::Error::Timeout(_) => {
            anyhow!("Mandor didn't answer in time. It may still have done this.")
        }
        _ => anyhow!("Can't reach Mandor at {base}."),
    }
}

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
            // Mandor sends nobody elsewhere; a sign-in page would pass for its answer.
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        Self {
            inner: Arc::new(Inner {
                access: std::sync::RwLock::new((base.trim_end_matches('/').to_owned(), token)),
                look_up: None,
                service_token: None,
                client_id: format!("mandor-native-{}", uuid::Uuid::new_v4()),
                readonly,
                agent,
                input,
                input_rx: std::sync::Mutex::new(Some(input_rx)),
                nudge: Notify::new(),
                closed: AtomicBool::new(false),
                up: AtomicBool::new(false),
                direct: false,
                directs: std::sync::RwLock::default(),
            }),
        }
    }

    /// Asks `look_up` where Mandor is whenever it can't be reached. Only before it is cloned.
    pub fn following(
        mut self,
        look_up: impl Fn() -> Option<Access> + Send + Sync + 'static,
    ) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.look_up = Some(Box::new(look_up));
        }
        self
    }

    /// Sends this along for Cloudflare Access. Only before it is cloned.
    pub fn with_service_token(mut self, token: Option<ServiceToken>) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.service_token = token;
        }
        self
    }

    /// Reaches the computer `id` over `api` from now on, whenever that is connected.
    pub fn add_direct(&self, id: &str, mut api: Api) -> Api {
        if let Some(inner) = Arc::get_mut(&mut api.inner) {
            inner.direct = true;
            inner.client_id.clone_from(&self.inner.client_id);
        }
        let direct = Direct {
            api: api.clone(),
            relay: None,
        };
        let old = self
            .inner
            .directs
            .write()
            .unwrap()
            .insert(id.to_owned(), direct);
        old.into_iter().for_each(|old| old.api.close());
        api
    }

    pub fn drop_direct(&self, id: &str) {
        let old = self.inner.directs.write().unwrap().remove(id);
        old.into_iter().for_each(|old| old.api.close());
    }

    /// This Mandor can pass things on to the computer `id`, which it calls `relay`.
    pub fn relay_direct(&self, id: &str, relay: Option<String>) {
        if let Some(direct) = self.inner.directs.write().unwrap().get_mut(id) {
            direct.relay = relay;
        }
    }

    #[cfg(test)]
    pub(crate) fn pretend_up(&self, up: bool) {
        self.inner.up.store(up, Ordering::Relaxed);
    }

    pub fn is_up(&self) -> bool {
        self.inner.up.load(Ordering::Relaxed)
    }

    /// The Mandor to ask for something on `machine`, and what it calls that computer if it has
    /// to pass it on. Each request goes one way only: it may have been done even if it fails.
    pub fn reach(&self, machine: Option<&str>) -> (Api, Option<String>) {
        let Some(id) = machine else {
            return (self.clone(), None);
        };
        let directs = self.inner.directs.read().unwrap();
        match directs.get(id) {
            None => (self.clone(), Some(id.to_owned())),
            Some(d) => match &d.relay {
                Some(relay) if self.is_up() && !d.api.is_up() => {
                    (self.clone(), Some(relay.clone()))
                }
                _ => (d.api.clone(), None),
            },
        }
    }

    pub fn service_token(&self) -> Option<&ServiceToken> {
        self.inner.service_token.as_ref()
    }

    /// What every request says of who asks.
    fn credentials(&self, token: &str) -> Vec<(&'static str, String)> {
        let mut all = vec![("Authorization", format!("Bearer {token}"))];
        if let Some(t) = &self.inner.service_token {
            all.push(("CF-Access-Client-Id", t.id.clone()));
            all.push(("CF-Access-Client-Secret", t.secret.clone()));
        }
        all
    }

    fn post(&self, url: &str, token: &str) -> ureq::RequestBuilder<ureq::typestate::WithBody> {
        let post = self.inner.agent.post(url);
        let all = self.credentials(token).into_iter();
        all.fold(post, |post, (name, value)| post.header(name, value))
    }

    fn access(&self) -> Access {
        self.inner.access.read().unwrap().clone()
    }

    fn look_again(&self) {
        if let Some(found) = self.inner.look_up.as_ref().and_then(|look| look()) {
            *self.inner.access.write().unwrap() = found;
        }
    }

    pub fn readonly(&self) -> bool {
        self.inner.readonly
    }

    pub fn client_id(&self) -> &str {
        &self.inner.client_id
    }

    /// Where Mandor is.
    pub fn address(&self) -> String {
        self.access().0
    }

    /// Finds out soon whether the connection still works, and connects again if not: a phone
    /// comes back from the background with one that ended unnoticed.
    pub fn check(&self) {
        self.inner.nudge.notify_one();
        let directs = self.inner.directs.read().unwrap();
        directs.values().for_each(|d| d.api.check());
    }

    /// Ends the connection for good.
    pub fn close(&self) {
        self.inner.closed.store(true, Ordering::Relaxed);
        self.inner.nudge.notify_one();
        let directs = self.inner.directs.read().unwrap();
        directs.values().for_each(|d| d.api.close());
    }

    fn closed(&self) -> bool {
        self.inner.closed.load(Ordering::Relaxed)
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
        let (base, token) = self.access();
        let url = format!("{base}/api/invoke/{command}");
        let mut res = self
            .post(&url, &token)
            .send_json(&args)
            .map_err(|e| no_answer(&base, command, &e))?;
        let status = res.status().as_u16();
        if barred(status, res.headers()) {
            return Err(Barred.into());
        }
        let body: Value = res.body_mut().read_json().unwrap_or(Value::Null);
        if status == 200 {
            Ok(body)
        } else if status == 401 {
            Err(Refused.into())
        } else {
            let msg = body["error"].as_str().filter(|m| !m.is_empty());
            log::warn!("{what}: {status} {}", msg.unwrap_or_default());
            Err(match msg {
                Some(msg) => anyhow!("{msg}"),
                None => anyhow!("Mandor couldn't do this (error {status})."),
            })
        }
    }

    /// Runs a command on another machine, or here for `None`. Blocking, like `invoke`.
    pub fn invoke_on(&self, machine: Option<&String>, command: &str, args: Value) -> Result<Value> {
        let (api, relay) = self.reach(machine.map(String::as_str));
        match relay {
            None => api.invoke(command, args),
            Some(m) => api.invoke(
                "machine_invoke",
                json!({ "machine": m, "command": command, "args": args }),
            ),
        }
    }

    /// Where a file of this device is for a session on `machine`: copied there first unless
    /// it is this computer. Blocking.
    pub fn place_file(&self, machine: Option<&String>, file: &FileHandle) -> Result<String> {
        let (api, machine) = self.reach(machine.map(String::as_str));
        // What a phone's file picker gives has no path.
        let path = match file.path().filter(|_| api.is_here()) {
            Some(path) => path.to_string_lossy().into_owned(),
            None => api.upload(file)?,
        };
        let Some(machine) = machine else {
            return Ok(path);
        };
        let args = json!({ "machine": machine, "path": path });
        let there = api.invoke("machine_upload", args)?;
        there
            .as_str()
            .map(str::to_owned)
            .context("the machine didn't say where the file is")
    }

    /// Whether the Mandor runs on this computer.
    fn is_here(&self) -> bool {
        let (base, _) = self.access();
        let host = base.split("://").last().unwrap_or_default();
        ["127.0.0.1", "localhost", "[::1]"].iter().any(|h| {
            host.strip_prefix(h)
                .is_some_and(|r| r.is_empty() || r.starts_with([':', '/']))
        })
    }

    fn upload(&self, file: &FileHandle) -> Result<String> {
        if self.inner.readonly {
            return Err(anyhow!("refused, read-only client"));
        }
        let bytes = file.read_bytes()?;
        let (base, token) = self.access();
        let mut res = self
            .post(&format!("{base}/api/upload"), &token)
            .query("name", file.name())
            .send(&bytes[..])
            .map_err(|e| no_answer(&base, "upload", &e))?;
        if barred(res.status().as_u16(), res.headers()) {
            return Err(Barred.into());
        }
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
    /// socket closes. Of each machine only over the way it is reached now.
    pub fn watch_machines<'a>(
        &self,
        ids: &[String],
        show: impl Iterator<Item = (&'a str, &'a str)>,
    ) {
        let show: Vec<_> = show.collect();
        let (mut watch, mut relayed) = (Vec::new(), Vec::new());
        for id in ids {
            let own = show.iter().filter(|(machine, _)| machine == id);
            let own = own.map(|(_, session)| *session);
            match self.reach(Some(id)) {
                (_, Some(relay)) => {
                    relayed.extend(own.map(|s| json!({ "machine": relay, "session": s })));
                    watch.push(relay);
                }
                (api, None) if api.is_up() => api.show(own),
                _ => {}
            }
        }
        let msg = json!({ "machines": { "watch": watch, "show": relayed } }).to_string();
        let _ = self.inner.input.send(msg);
    }

    /// Terminal input over the socket: ordered and cheap per keystroke.
    pub fn send_input(&self, machine: Option<&str>, id: &str, data: &str) {
        if self.inner.readonly {
            return;
        }
        let mut input = json!({ "id": id, "data": data });
        let (api, relay) = self.reach(machine);
        if let Some(machine) = relay {
            input["machine"] = json!(machine);
        }
        let msg = json!({ "input": input }).to_string();
        let _ = api.inner.input.send(msg);
    }

    /// Runs the socket on its own thread and calls `on_event` there for each server event.
    /// Reconnects with a short backoff; `on_connect` runs after every (re)connect so the
    /// caller can reload state, since events are not replayed. `on_lost` runs whenever trying to
    /// connect fails, not when a connection that ends can be made again at once; for one of the
    /// `directs` also then, as there may be another way meanwhile.
    pub fn start_events(
        &self,
        on_event: impl Fn(Event) + Send + 'static,
        on_connect: impl Fn() + Send + 'static,
        on_lost: impl Fn(&anyhow::Error) + Send + 'static,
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
                    let nudge = &api.inner.nudge;
                    let up = |up| api.inner.up.store(up, Ordering::Relaxed);
                    let most = if api.inner.direct { LONG_PAUSE } else { PAUSE };
                    let mut pause = PAUSE;
                    while !api.closed() {
                        let began = Instant::now();
                        let connected = tokio::select! {
                            connected = api.connect() => connected,
                            () = nudge.notified() => continue,
                        };
                        match connected {
                            Ok(ws) => {
                                pause = PAUSE;
                                up(true);
                                on_connect();
                                let ended = run_socket(ws, &api, &mut input_rx, &on_event).await;
                                up(false);
                                match &ended {
                                    Ok(()) => log::info!("socket closed"),
                                    Err(e) => log::warn!("socket error: {e:#}"),
                                }
                                if api.inner.direct && !api.closed() {
                                    on_lost(&anyhow!("the connection ended"));
                                }
                            }
                            Err(e) => {
                                log::warn!("can't connect: {e:#}");
                                on_lost(&e);
                                api.look_again();
                            }
                        }
                        tokio::select! {
                            () = tokio::time::sleep_until(began + pause) => {
                                pause = (pause * 2).min(most);
                            }
                            () = nudge.notified() => pause = PAUSE,
                        }
                    }
                });
            })
            .expect("spawn socket thread");
    }

    async fn connect(&self) -> Result<Socket> {
        let (base, token) = self.access();
        let ws_base = base
            .replacen("http://", "ws://", 1)
            .replacen("https://", "wss://", 1);
        let url = format!(
            "{ws_base}/ws?clientId={}&streams=shown",
            self.inner.client_id
        );
        let mut req = url.into_client_request()?;
        for (name, value) in self.credentials(&token) {
            req.headers_mut()
                .insert(name, HeaderValue::from_str(&value)?);
        }
        let connecting = tokio_tungstenite::connect_async(req);
        match tokio::time::timeout(PATIENCE, connecting).await? {
            Ok((ws, _)) => Ok(ws),
            Err(tungstenite::Error::Http(res)) if barred(res.status().as_u16(), res.headers()) => {
                Err(Barred.into())
            }
            Err(tungstenite::Error::Http(res)) if res.status().as_u16() == 401 => {
                Err(Refused.into())
            }
            Err(e) => Err(e.into()),
        }
    }
}

/// Passes events and input on until the connection ends.
async fn run_socket(
    ws: Socket,
    api: &Api,
    input_rx: &mut mpsc::UnboundedReceiver<String>,
    on_event: &impl Fn(Event),
) -> Result<()> {
    let (mut tx, mut rx) = ws.split();
    let mut ping = tokio::time::interval(PATIENCE);
    let mut heard = true;
    // When a sign of life that was asked for in haste has to be there.
    let mut due = None;
    loop {
        tokio::select! {
            msg = rx.next() => {
                let Some(msg) = msg else { return Ok(()) };
                heard = true;
                due = None;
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
            () = api.inner.nudge.notified() => {
                if api.closed() {
                    return Ok(());
                }
                due = Some(Instant::now() + HASTE);
                tx.send(Message::Ping(Vec::new().into())).await?;
            }
            () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                return Err(anyhow!("no answer any more"));
            }
            Some(input) = input_rx.recv() => tx.send(Message::Text(input.into())).await?,
            _ = ping.tick() => {
                // A network that went away doesn't end the connection.
                if !std::mem::take(&mut heard) {
                    return Err(anyhow!("no answer any more"));
                }
                tx.send(Message::Ping(Vec::new().into())).await?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_of_a_connection_that_is_lost_and_of_one_that_is_back() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = server.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let (connected, lost) = (tx.clone(), tx);
        let api = Api::new(format!("http://{at}"), "t".into(), true);
        api.start_events(
            |_| {},
            move || connected.send("connected").unwrap_or(()),
            move |_| lost.send("lost").unwrap_or(()),
        );
        let next = || rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let socket = tungstenite::accept(server.accept().unwrap().0).unwrap();
        assert_eq!(next(), "connected");
        drop((socket, server));
        assert_eq!(next(), "lost");
        let server = std::net::TcpListener::bind(at).unwrap();
        let _socket = tungstenite::accept(server.accept().unwrap().0).unwrap();
        assert_eq!(rx.iter().find(|s| *s == "connected"), Some("connected"));
    }

    #[test]
    fn a_failure_is_told_in_words() {
        use std::io::{Read as _, Write as _};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.local_addr().unwrap());
        let api = Api::new(base.clone(), "t".into(), false);
        let answers = std::thread::spawn(move || {
            for body in [r#"{"error":"no such session"}"#, "{}"] {
                let mut socket = server.accept().unwrap().0;
                let mut asked = Vec::new();
                while !asked.windows(2).any(|w| w == b"{}") {
                    let mut part = [0; 4096];
                    let n = socket.read(&mut part).unwrap();
                    asked.extend_from_slice(&part[..n]);
                }
                let head = "HTTP/1.1 500 Oops\r\nConnection: close\r\nContent-Length: ";
                write!(socket, "{head}{}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let told = || format!("{:#}", api.invoke("chat_send", json!({})).unwrap_err());
        assert_eq!(told(), "no such session");
        assert_eq!(told(), "Mandor couldn't do this (error 500).");
        answers.join().unwrap();
        assert_eq!(told(), format!("Can't reach Mandor at {base}."));
    }

    /// Answers each request with the next of `answers`, and tells what was asked.
    fn answering(answers: &'static [&str]) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read as _, Write as _};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for answer in answers {
                let mut socket = server.accept().unwrap().0;
                let mut asked = Vec::new();
                let whole = |asked: &[u8]| {
                    let get = asked.starts_with(b"GET") && asked.ends_with(b"\r\n\r\n");
                    get || asked.ends_with(b"}")
                };
                while !whole(&asked) {
                    let mut part = [0; 4096];
                    let n = socket.read(&mut part).unwrap();
                    asked.extend_from_slice(&part[..n]);
                }
                let asked = String::from_utf8(asked).unwrap().to_lowercase();
                tx.send(asked).unwrap();
                write!(socket, "HTTP/1.1 {answer}\r\nConnection: close\r\n\r\n").unwrap();
            }
        });
        (base, rx)
    }

    #[test]
    fn a_service_token_goes_with_every_request() {
        let (base, asked) = answering(&["200 OK\r\nContent-Length: 0", "500 Oops"]);
        let service = ServiceToken {
            id: "id.access".into(),
            secret: "secret".into(),
        };
        let api = Api::new(base, "own".into(), false).with_service_token(Some(service));
        api.invoke("app_info", json!({})).unwrap();
        api.start_events(|_| {}, || {}, |_| {});
        for _ in 0..2 {
            let asked = asked.recv_timeout(Duration::from_secs(10)).unwrap();
            for header in [
                "authorization: bearer own",
                "cf-access-client-id: id.access",
                "cf-access-client-secret: secret",
            ] {
                assert!(asked.contains(header), "{header}");
            }
        }
        api.close();
    }

    #[test]
    fn a_request_goes_one_way_only_and_a_token_only_to_its_own_computer() {
        const OK: &str = "200 OK\r\nContent-Length: 0";
        let (main, passed_on) = answering(&[OK]);
        let (there, direct) = answering(&["500 Oops\r\nContent-Length: 0", OK]);
        let main = Api::new(main, "main-token".into(), false);
        let id = "own".to_owned();
        let api = main.add_direct(&id, Api::new(there, "own-token".into(), false));
        main.relay_direct(&id, Some("m1".into()));
        let send = || main.invoke_on(Some(&id), "chat_send", json!({}));

        main.pretend_up(true);
        api.pretend_up(true);
        assert!(send().is_err());
        let asked = direct.recv().unwrap();
        assert!(asked.contains("/chat_send") && asked.contains("bearer own-token"));
        assert!(passed_on.try_recv().is_err(), "it may have been done");

        api.pretend_up(false);
        send().unwrap();
        let asked = passed_on.recv().unwrap();
        assert!(asked.contains("/machine_invoke") && asked.contains("bearer main-token"));
        assert!(asked.contains("\"m1\"") && !asked.contains("own-token"));

        main.pretend_up(false);
        send().unwrap();
        assert!(direct.recv().unwrap().contains("/chat_send"));
        main.drop_direct(&id);
        assert!(api.closed() && main.reach(Some(&id)).1.is_some());
    }

    #[test]
    fn cloudflare_access_does_not_pass_for_mandor() {
        let sign_in = "302 Found\r\nLocation: https://team.cloudflareaccess.com/cdn-cgi/access/login/x\r\nContent-Length: 0";
        let (base, _asked) = answering(Box::leak(Box::new([
            sign_in,
            "403 Forbidden\r\ncf-ray: 1\r\nContent-Length: 0",
            "401 Unauthorized\r\ncf-access-aud: a\r\nContent-Length: 0",
            "401 Unauthorized\r\nContent-Length: 0",
            "302 Found\r\nLocation: https://cloudflareaccess.com.example/\r\nContent-Length: 0",
            sign_in,
        ])));
        let api = Api::new(base, "t".into(), false);
        let why = || api.invoke("app_info", json!({})).unwrap_err();
        for _ in 0..3 {
            assert!(why().is::<Barred>());
        }
        assert!(why().is::<Refused>());
        assert!(!why().is::<Barred>());
        let (tx, rx) = std::sync::mpsc::channel();
        api.start_events(
            |_| {},
            || {},
            move |e| tx.send(e.is::<Barred>()).unwrap_or(()),
        );
        assert!(rx.recv_timeout(Duration::from_secs(10)).unwrap());
        api.close();
    }

    #[test]
    fn a_connection_that_ended_unnoticed_is_found_when_checked_and_closing_ends_it() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = Api::new(
            format!("http://{}", server.local_addr().unwrap()),
            "t".into(),
            true,
        );
        api.start_events(|_| {}, || {}, |_| {});
        // Never read from again, so it answers nothing.
        let _silent = tungstenite::accept(server.accept().unwrap().0).unwrap();
        let began = std::time::Instant::now();
        api.check();
        let mut next = tungstenite::accept(server.accept().unwrap().0).unwrap();
        assert!(began.elapsed() < HASTE + PAUSE + Duration::from_secs(1));
        api.close();
        while next.read().is_ok() {}
        server.set_nonblocking(true).unwrap();
        std::thread::sleep(PAUSE + Duration::from_millis(200));
        assert!(server.accept().is_err(), "it stays closed");
    }

    #[test]
    fn follows_a_mandor_that_comes_back_somewhere_else() {
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let old = format!("http://{}", gone.local_addr().unwrap());
        drop(gone);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let new = format!("http://{}", server.local_addr().unwrap());
        let found = new.clone();
        let api = Api::new(old, "t".into(), true)
            .following(move || Some((found.clone(), "other".into())));
        let (tx, rx) = std::sync::mpsc::channel();
        api.start_events(|_| {}, move || tx.send(()).unwrap_or(()), |_| {});
        let _socket = tungstenite::accept(server.accept().unwrap().0).unwrap();
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(api.access(), (new, "other".into()));
    }

    #[test]
    fn finds_the_mandor_on_this_computer_unless_told_otherwise() {
        let data = std::env::temp_dir().join(format!("mandor-access-{}", std::process::id()));
        let file = data.join("mandor/store/remote.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let write = |enabled: bool| {
            let remote = json!({ "enabled": enabled, "port": 7777, "token": "own" });
            std::fs::write(&file, remote.to_string()).unwrap();
        };
        let with = |set: &[(&str, &str)]| {
            let set: Vec<_> = set
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            let home = data.to_string_lossy().into_owned();
            access(move |name| match name {
                "XDG_DATA_HOME" => Some(home.clone()),
                _ => Some(set.iter().find(|(k, _)| k == name)?.1.clone()),
            })
        };
        let is = |url: &str, token: &str| Some((url.to_owned(), token.to_owned()));
        write(true);
        if !cfg!(target_os = "macos") {
            assert_eq!(with(&[]).ok(), is("http://127.0.0.1:7777", "own"));
        }
        let other = ("MANDOR_URL", "https://other");
        assert!(with(&[other]).is_err(), "the own token stays here");
        let token = ("MANDOR_TOKEN", "t");
        assert_eq!(with(&[other, token]).ok(), is("https://other", "t"));
        assert_eq!(with(&[token]).ok(), is("http://127.0.0.1:7420", "t"));
        let named = ("MANDOR_TOKEN_FILE", file.to_str().unwrap());
        assert_eq!(with(&[named]).ok(), is("http://127.0.0.1:7420", "own"));
        write(false);
        assert!(with(&[]).is_err());
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn a_file_stays_where_it_is_on_this_computer() {
        let api = |url: &str| Api::new(url.into(), String::new(), true);
        let place = |url: &str| {
            api(url)
                .place_file(None, &FileHandle::from_path("/a/b.rs"))
                .ok()
        };
        assert_eq!(place("http://127.0.0.1:7420"), Some("/a/b.rs".into()));
        assert_eq!(place("http://localhost"), Some("/a/b.rs".into()));
        // Refused: it would have to be copied.
        assert_eq!(place("http://localhost.example"), None);
        assert_eq!(place("https://mandor.example"), None);
    }

    #[test]
    fn a_file_without_a_path_is_always_copied() {
        let (base, asked) = answering(&["200 OK\r\nContent-Length: 0"]);
        let file = FileHandle::from_bytes("a note.txt", "{own words}");
        let api = Api::new(base, String::new(), false);
        assert!(api.place_file(None, &file).is_err(), "no path came back");
        let asked = asked.recv().unwrap();
        assert!(asked.contains("/api/upload?name=a%20note.txt"), "{asked}");
        assert!(asked.ends_with("{own words}"));
    }
}

/// Where Mandor keeps how it is reached, on this computer (`store_dir` in the backend).
fn own_remote_file(var: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let home = || var("HOME").map(PathBuf::from);
    let data = if cfg!(target_os = "macos") {
        home()?.join("Library/Application Support")
    } else {
        match var("XDG_DATA_HOME") {
            Some(data) => data.into(),
            None => home()?.join(".local/share"),
        }
    };
    Some(data.join("mandor/store/remote.json"))
}

/// The address and token of the Mandor to talk to: the one on this computer, unless
/// `MANDOR_URL`, `MANDOR_TOKEN` or `MANDOR_TOKEN_FILE` say otherwise. Never logged.
pub fn access(var: impl Fn(&str) -> Option<String>) -> Result<(String, String)> {
    let usual = || "http://127.0.0.1:7420".to_owned();
    let url = var("MANDOR_URL");
    if let Some(token) = var("MANDOR_TOKEN") {
        return Ok((url.unwrap_or_else(usual), token));
    }
    let named = var("MANDOR_TOKEN_FILE").map(PathBuf::from);
    let read = |path: &Path| -> Result<Value> {
        let file = std::fs::read(path).with_context(|| format!("can't read {}", path.display()))?;
        Ok(serde_json::from_slice(&file)?)
    };
    let word = |remote: &Value| remote["token"].as_str().unwrap_or_default().to_owned();
    if let Some(path) = named {
        return Ok((url.unwrap_or_else(usual), word(&read(&path)?)));
    }
    if url.is_some() {
        // This computer's token is no business of another address.
        return Err(anyhow!("set MANDOR_TOKEN or MANDOR_TOKEN_FILE too"));
    }
    let remote = own_remote_file(var).and_then(|path| read(&path).ok());
    let remote = remote.filter(|r| r["enabled"] == true);
    let remote = remote.context("Turn on Remote access in Mandor, then start this again")?;
    let port = remote["port"].as_u64().unwrap_or(7420);
    Ok((format!("http://127.0.0.1:{port}"), word(&remote)))
}
