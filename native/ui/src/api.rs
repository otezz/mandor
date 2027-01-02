//! Client for a running Mandor's remote API (docs/api.md): `invoke` over HTTP and
//! one WebSocket for events and terminal input.

#[cfg(not(target_arch = "wasm32"))]
#[path = "api/native.rs"]
mod net;
#[cfg(target_arch = "wasm32")]
#[path = "api/web.rs"]
mod net;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use rune::FileHandle;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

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
    client: net::Client,
    input: mpsc::UnboundedSender<String>,
    input_rx: std::sync::Mutex<Option<mpsc::UnboundedReceiver<String>>>,
    /// Has the socket's thread look whether it is still connected, or closed.
    nudge: Notify,
    closed: AtomicBool,
    up: AtomicBool,
    /// It is one of the `directs` of another.
    direct: bool,
    /// The other computers there is a connection of their own to, by their id.
    directs: std::sync::RwLock<HashMap<String, Api>>,
    /// Only those, as on a phone: nothing is passed on to the rest.
    only_directs: AtomicBool,
}

/// How long a connection may take, and stay silent although it was asked for a sign of life.
const PATIENCE: Duration = Duration::from_secs(15);
/// The same while somebody waits for it.
const HASTE: Duration = Duration::from_secs(2);
/// The least time from one try to connect to the next.
const PAUSE: Duration = Duration::from_secs(1);

/// The longest reply that is read, in bytes. A long conversation is a few MB; a phone has to hold
/// it in memory.
const MOST: u64 = 64 * 1024 * 1024;

/// The commands a read-only client may call: they never change the server's state.
const READ_COMMANDS: &[&str] = &[
    "app_info",
    "session_list",
    "get_store",
    "get_profiles",
    "machines_list",
    "chat_open",
    "chat_snapshot",
    "chat_history",
    "chat_image",
    "chat_status",
    "chat_location",
    "session_worktree",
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

/// Nothing answers at this address.
#[derive(Debug)]
pub struct Unreachable(String);

impl std::fmt::Display for Unreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Can't reach Mandor at {}.", self.0)
    }
}

impl std::error::Error for Unreachable {}

/// Mandor answered, but not in a way that can be understood.
#[derive(Debug)]
pub struct Unreadable;

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Mandor's answer is incomplete or too large.")
    }
}

impl std::error::Error for Unreadable {}

/// Whether an address is this computer's own.
pub fn is_local(base: &str) -> bool {
    let host = base.split("://").last().unwrap_or_default();
    ["127.0.0.1", "localhost", "[::1]"].iter().any(|h| {
        host.strip_prefix(h)
            .is_some_and(|r| r.is_empty() || r.starts_with([':', '/']))
    })
}

/// In words for the user; the log has the rest.
fn late(what: &str) -> anyhow::Error {
    match READ_COMMANDS.contains(&what) {
        true => anyhow!("Mandor didn't answer in time."),
        false => anyhow!("Mandor didn't answer in time. It may still have done this."),
    }
}

/// What came back for a request.
struct Reply {
    status: u16,
    /// Cloudflare Access answered instead of Mandor.
    barred: bool,
    /// As it came, unless it broke off.
    body: Result<Vec<u8>, NoReply>,
}

/// There was no answer, or not all of it, and whether that is because it took too long.
struct NoReply {
    late: bool,
}

/// As it is written in the query of an address.
fn in_query(words: &str) -> String {
    let safe = |b: u8| b.is_ascii_alphanumeric() || b"-._~".contains(&b);
    let one = |b: u8| match safe(b) {
        true => char::from(b).to_string(),
        false => format!("%{b:02X}"),
    };
    words.bytes().map(one).collect()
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
        Self {
            inner: Arc::new(Inner {
                access: std::sync::RwLock::new((base.trim_end_matches('/').to_owned(), token)),
                look_up: None,
                service_token: None,
                client_id: format!("mandor-native-{}", uuid::Uuid::new_v4()),
                readonly,
                client: net::Client::new(),
                input,
                input_rx: std::sync::Mutex::new(Some(input_rx)),
                nudge: Notify::new(),
                closed: AtomicBool::new(false),
                up: AtomicBool::new(false),
                direct: false,
                directs: std::sync::RwLock::default(),
                only_directs: AtomicBool::new(false),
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

    /// Has this Mandor pass nothing on to other computers.
    pub fn keep_to_directs(&self) {
        self.inner.only_directs.store(true, Ordering::Relaxed);
    }

    /// Reaches the computer `id` over `api` from now on, whenever that is connected.
    pub fn add_direct(&self, id: &str, mut api: Api) -> Api {
        if let Some(inner) = Arc::get_mut(&mut api.inner) {
            inner.direct = true;
            inner.client_id.clone_from(&self.inner.client_id);
        }
        let old = self
            .inner
            .directs
            .write()
            .unwrap()
            .insert(id.to_owned(), api.clone());
        old.into_iter().for_each(|old| old.close());
        api
    }

    pub fn drop_direct(&self, id: &str) {
        let old = self.inner.directs.write().unwrap().remove(id);
        old.into_iter().for_each(|old| old.close());
    }

    #[cfg(test)]
    pub(crate) fn pretend_up(&self, up: bool) {
        self.inner.up.store(up, Ordering::Relaxed);
    }

    pub fn is_up(&self) -> bool {
        self.inner.up.load(Ordering::Relaxed)
    }

    /// The Mandor to ask for something on `machine`, and the machine's id if it has to pass it on.
    pub fn reach(&self, machine: Option<&str>) -> Result<(Api, Option<String>)> {
        let Some(id) = machine else {
            return Ok((self.clone(), None));
        };
        if let Some(api) = self.inner.directs.read().unwrap().get(id) {
            return Ok((api.clone(), None));
        }
        if self.inner.only_directs.load(Ordering::Relaxed) {
            return Err(anyhow!("This phone has no connection to that computer."));
        }
        Ok((self.clone(), Some(id.to_owned())))
    }

    pub fn service_token(&self) -> Option<&ServiceToken> {
        self.inner.service_token.as_ref()
    }

    /// What every request says of who asks.
    fn credentials(&self, token: &str) -> Vec<(&'static str, String)> {
        let mut all = Vec::new();
        // A browser has a cookie instead.
        if !token.is_empty() {
            all.push(("Authorization", format!("Bearer {token}")));
        }
        if let Some(t) = &self.inner.service_token {
            all.push(("CF-Access-Client-Id", t.id.clone()));
            all.push(("CF-Access-Client-Secret", t.secret.clone()));
        }
        all
    }

    /// The status and what came with it. That is always something for a 200: whoever asked would
    /// take nothing for an empty answer.
    async fn post(
        &self,
        what: &str,
        path: &str,
        kind: &str,
        body: Vec<u8>,
    ) -> Result<(u16, Value)> {
        let (base, token) = self.access();
        let url = format!("{base}{path}");
        let mut own = self.credentials(&token);
        own.push(("Content-Type", kind.to_owned()));
        let reply = self.inner.client.post(what, &url, &own, body).await;
        let reply = reply.map_err(|e| match e.late {
            true => late(what),
            false => Unreachable(base).into(),
        })?;
        if reply.barred {
            return Err(Barred.into());
        }
        let read = match reply.body {
            // Taken apart it is several times as large. A browser has no limit of its own.
            Ok(body) if body.len() as u64 > MOST => Err(Unreadable.into()),
            Ok(body) => serde_json::from_slice(&body).map_err(|e| {
                log::warn!("{what}: {} bytes that can't be read: {e}", body.len());
                Unreadable.into()
            }),
            Err(e) if e.late => Err(late(what)),
            Err(_) => Err(Unreadable.into()),
        };
        match read {
            Err(e) if reply.status == 200 => Err(e),
            read => Ok((reply.status, read.unwrap_or_default())),
        }
    }

    fn access(&self) -> Access {
        self.inner.access.read().unwrap().clone()
    }

    pub fn token(&self) -> String {
        self.access().1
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
        directs.values().for_each(Api::check);
    }

    /// Ends the connection for good.
    pub fn close(&self) {
        self.inner.closed.store(true, Ordering::Relaxed);
        self.inner.nudge.notify_one();
        let directs = self.inner.directs.read().unwrap();
        directs.values().for_each(Api::close);
    }

    fn closed(&self) -> bool {
        self.inner.closed.load(Ordering::Relaxed)
    }

    /// Blocks except in a browser: only for `task::run`.
    pub async fn invoke(&self, command: &str, args: Value) -> Result<Value> {
        let what = match command {
            "machine_invoke" => args["command"].as_str().unwrap_or(command),
            _ => command,
        };
        if self.inner.readonly && !READ_COMMANDS.contains(&what) {
            return Err(anyhow!("{command}: refused, read-only client"));
        }
        let path = format!("/api/invoke/{command}");
        let args = serde_json::to_vec(&args)?;
        let (status, body) = self.post(what, &path, "application/json", args).await?;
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
    pub async fn invoke_on(
        &self,
        machine: Option<&String>,
        command: &str,
        args: Value,
    ) -> Result<Value> {
        let (api, relay) = self.reach(machine.map(String::as_str))?;
        match relay {
            None => api.invoke(command, args).await,
            Some(m) => {
                let args = json!({ "machine": m, "command": command, "args": args });
                api.invoke("machine_invoke", args).await
            }
        }
    }

    /// Where a file of this device is for a session on `machine`: copied there first unless
    /// it is this computer. Blocking.
    pub async fn place_file(&self, machine: Option<&String>, file: &FileHandle) -> Result<String> {
        let (api, machine) = self.reach(machine.map(String::as_str))?;
        // What a phone's file picker gives has no path.
        let path = match file.path().filter(|_| api.is_here()) {
            Some(path) => path.to_string_lossy().into_owned(),
            None => api.upload(file).await?,
        };
        let Some(machine) = machine else {
            return Ok(path);
        };
        let args = json!({ "machine": machine, "path": path });
        let there = api.invoke("machine_upload", args).await?;
        there
            .as_str()
            .map(str::to_owned)
            .context("the machine didn't say where the file is")
    }

    /// Whether the Mandor runs on this computer.
    fn is_here(&self) -> bool {
        is_local(&self.access().0)
    }

    async fn upload(&self, file: &FileHandle) -> Result<String> {
        if self.inner.readonly {
            return Err(anyhow!("refused, read-only client"));
        }
        let bytes = file.read().await?;
        let path = format!("/api/upload?name={}", in_query(file.name()));
        let (_, body) = self
            .post("upload", &path, "application/octet-stream", bytes)
            .await?;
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
        let show: Vec<_> = show.collect();
        let (mut watch, mut relayed) = (Vec::new(), Vec::new());
        for id in ids {
            let own = show.iter().filter(|(machine, _)| machine == id);
            let own = own.map(|(_, session)| *session);
            match self.reach(Some(id)) {
                Ok((_, Some(relay))) => {
                    relayed.extend(own.map(|s| json!({ "machine": relay, "session": s })));
                    watch.push(relay);
                }
                Ok((api, None)) if api.is_up() => api.show(own),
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
        let Ok((api, relay)) = self.reach(machine) else {
            return;
        };
        if let Some(machine) = relay {
            input["machine"] = json!(machine);
        }
        let msg = json!({ "input": input }).to_string();
        let _ = api.inner.input.send(msg);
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
    // Mandor makes the file when it first starts.
    let remote = match own_remote_file(var).filter(|path| path.exists()) {
        Some(path) => read(&path)?,
        None => Value::Null,
    };
    let port = remote["port"].as_u64().unwrap_or(7420);
    Ok((format!("http://127.0.0.1:{port}"), word(&remote)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use futures::executor::block_on;
    use tokio_tungstenite::tungstenite;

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
        let told = || {
            format!(
                "{:#}",
                block_on(api.invoke("chat_send", json!({}))).unwrap_err()
            )
        };
        assert_eq!(told(), "no such session");
        assert_eq!(told(), "Mandor couldn't do this (error 500).");
        answers.join().unwrap();
        assert_eq!(told(), format!("Can't reach Mandor at {base}."));
    }

    /// What Mandor answers when there is nothing to tell.
    const NOTHING: &str = "200 OK\r\nContent-Length: 4\r\n\r\nnull";

    /// A whole answer with this body.
    pub(crate) fn whole(body: &str) -> &'static str {
        let length = body.len();
        format!("200 OK\r\nContent-Length: {length}\r\n\r\n{body}").leak()
    }

    #[test]
    fn a_long_answer_is_read_whole() {
        for size in [11, 30] {
            let long = json!({ "text": "word ".repeat(size << 18) });
            let (base, _asked) = answering(Box::leak(Box::new([whole(&long.to_string())])));
            let api = Api::new(base, "t".into(), false);
            assert!(block_on(api.invoke("chat_open", json!({}))).unwrap() == long);
        }
    }

    #[test]
    fn an_answer_that_can_not_be_read_does_not_pass_for_an_empty_one() {
        let most = usize::try_from(MOST).unwrap();
        let answers = [
            "200 OK\r\nContent-Length: 900\r\n\r\n{\"history\":[",
            "200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nnull\r\n",
            whole("<html>Sign in</html>"),
            whole("{\"history\":["),
            whole(""),
            whole(&format!("{}null", " ".repeat(most))),
            "502 Bad\r\nContent-Length: 6\r\n\r\n<html>",
        ];
        let (base, _asked) = answering(Box::leak(Box::new(answers)));
        let api = Api::new(base, "t".into(), false);
        let why = || block_on(api.invoke("chat_open", json!({}))).unwrap_err();
        for answer in 0..6 {
            assert!(why().is::<Unreadable>(), "{answer}");
        }
        assert_eq!(why().to_string(), "Mandor couldn't do this (error 502).");
    }

    /// Answers each request with the next of `answers`, and tells what was asked.
    pub(crate) fn answering(
        answers: &'static [&str],
    ) -> (String, std::sync::mpsc::Receiver<String>) {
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
                // Whoever asked may not want all of it.
                let _ = write!(socket, "HTTP/1.1 {answer}\r\nConnection: close\r\n\r\n");
            }
        });
        (base, rx)
    }

    #[test]
    fn a_service_token_goes_with_every_request() {
        let (base, asked) = answering(&[NOTHING, "500 Oops"]);
        let service = ServiceToken {
            id: "id.access".into(),
            secret: "secret".into(),
        };
        let api = Api::new(base, "own".into(), false).with_service_token(Some(service));
        block_on(api.invoke("app_info", json!({}))).unwrap();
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
    fn a_request_and_a_token_go_only_to_their_own_computer() {
        let (main, passed_on) = answering(&[NOTHING]);
        let (there, direct) = answering(&["500 Oops\r\nContent-Length: 0", NOTHING]);
        let main = Api::new(main, "main-token".into(), false);
        let id = "own".to_owned();
        let api = main.add_direct(&id, Api::new(there, "own-token".into(), false));
        let send = || block_on(main.invoke_on(Some(&id), "chat_send", json!({})));

        main.pretend_up(true);
        for up in [true, false] {
            api.pretend_up(up);
            assert_eq!(send().is_err(), up);
            let asked = direct.recv().unwrap();
            assert!(asked.contains("/chat_send") && asked.contains("bearer own-token"));
            assert!(passed_on.try_recv().is_err(), "nobody passes it on");
        }
        main.drop_direct(&id);
        assert!(api.closed());
        send().unwrap();
        let asked = passed_on.recv().unwrap();
        assert!(asked.contains("/machine_invoke") && asked.contains("bearer main-token"));
        assert!(asked.contains("\"own\"") && !asked.contains("own-token"));
        main.keep_to_directs();
        assert!(send().is_err() && passed_on.try_recv().is_err());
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
        let why = || block_on(api.invoke("app_info", json!({}))).unwrap_err();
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
        let remote = json!({ "port": 7777, "token": "own" });
        std::fs::write(&file, remote.to_string()).unwrap();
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
        if !cfg!(target_os = "macos") {
            std::fs::write(&file, "{").unwrap();
            assert!(
                with(&[]).is_err(),
                "not the usual port, which may be another's"
            );
        }
        std::fs::remove_file(&file).unwrap();
        if !cfg!(target_os = "macos") {
            let first = with(&[]).ok();
            assert_eq!(
                first,
                is("http://127.0.0.1:7420", ""),
                "before its first start"
            );
        }
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn a_file_stays_where_it_is_on_this_computer() {
        let api = |url: &str| Api::new(url.into(), String::new(), true);
        let place = |url: &str| {
            let file = FileHandle::from_path("/a/b.rs");
            block_on(api(url).place_file(None, &file)).ok()
        };
        assert_eq!(place("http://127.0.0.1:7420"), Some("/a/b.rs".into()));
        assert_eq!(place("http://localhost"), Some("/a/b.rs".into()));
        // Refused: it would have to be copied.
        assert_eq!(place("http://localhost.example"), None);
        assert_eq!(place("https://mandor.example"), None);
    }

    #[test]
    fn a_file_without_a_path_is_always_copied() {
        let (base, asked) = answering(&[NOTHING]);
        let file = FileHandle::from_bytes("a note.txt", "{own words}");
        let api = Api::new(base, String::new(), false);
        assert!(
            block_on(api.place_file(None, &file)).is_err(),
            "no path came back"
        );
        let asked = asked.recv().unwrap();
        assert!(asked.contains("/api/upload?name=a%20note.txt"), "{asked}");
        assert!(asked.ends_with("{own words}"));
    }
}
