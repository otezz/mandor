//! Other Mandor instances ("machines"), each reached through its remote server
//! (webserver.rs) with that server's token. Their sessions show in the main
//! window's sidebar (machine_link.rs), a machine opens in its own window, which
//! loads that machine's web UI, and session tools can act on it
//! (session_tools.rs forwards a call that names one).
//!
//! A token gives full control of its machine, so it is handled like an SSH
//! key: kept in a file only the user can read, sent as a header rather than in
//! a URL, never returned to a client and never put in an error message.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

// A forwarded tool call: resuming a session there waits up to 15 s for it to load.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(60);
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(600);
/// The remote server's own limit (webserver.rs), checked before sending.
pub const MAX_UPLOAD_BYTES: u64 = 50 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    pub id: String,
    pub name: String,
    /// The remote server's address, without a path or query.
    pub url: String,
    #[serde(default)]
    pub token: String,
    /// The machine's own name for itself, learned from it; how a call that
    /// came from it is matched back to this record.
    #[serde(default)]
    pub host: Option<String>,
}

/// A machine as clients see it: never the token.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MachineView {
    pub id: String,
    pub name: String,
    pub url: String,
    pub host: Option<String>,
    pub has_token: bool,
}

impl From<&Machine> for MachineView {
    fn from(m: &Machine) -> Self {
        MachineView {
            id: m.id.clone(),
            name: m.name.clone(),
            url: m.url.clone(),
            host: m.host.clone(),
            has_token: !m.token.is_empty(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineInput {
    pub id: Option<String>,
    pub name: String,
    pub url: String,
    /// None or "" keeps the saved token (a client never has it to send back).
    pub token: Option<String>,
}

fn machines_file() -> Option<PathBuf> {
    let name = if cfg!(debug_assertions) {
        "machines-dev.json"
    } else {
        "machines.json"
    };
    crate::store::store_dir().map(|d| d.join(name))
}

pub fn load() -> Vec<Machine> {
    machines_file()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save(machines: &[Machine]) -> Result<(), String> {
    let path = machines_file().ok_or("no data directory available")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(machines).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    write_private(&tmp, &bytes)?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

fn write_private(path: &PathBuf, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path).map_err(|e| e.to_string())?;
    f.write_all(bytes).map_err(|e| e.to_string())
}

/// This machine's name for itself, sent with every forwarded call.
pub fn self_host() -> &'static str {
    static HOST: OnceLock<String> = OnceLock::new();
    HOST.get_or_init(|| {
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is valid for its length; gethostname NUL-terminates
        // when the name fits, and the length is capped either way.
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
        let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let name = if rc == 0 {
            String::from_utf8_lossy(&buf[..len]).trim().to_string()
        } else {
            String::new()
        };
        // macOS reports "name.local"; the short name is what people use.
        let short = name.strip_suffix(".local").unwrap_or(&name).to_string();
        if short.is_empty() {
            "this machine".into()
        } else {
            short
        }
    })
}

/// A remote server address as stored: scheme, host and port only. A pasted
/// URL may carry the token as `?token=`; it is split off and returned.
pub(crate) fn normalize_url(raw: &str) -> Result<(String, Option<String>), String> {
    let raw = raw.trim();
    let parsed = tauri::Url::parse(raw).map_err(|_| format!("not a URL: {raw}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("the address must start with http:// or https://".into());
    }
    let host = parsed.host_str().ok_or("the address has no host")?;
    let token = parsed
        .query_pairs()
        .find(|(k, _)| k == "token")
        .map(|(_, v)| v.into_owned())
        .filter(|t| !t.is_empty());
    let port = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
    Ok((format!("{}://{host}{port}", parsed.scheme()), token))
}

/// Applies a saved edit (or a new machine) to the list; returns the record.
pub(crate) fn apply_input(
    machines: &mut Vec<Machine>,
    input: MachineInput,
) -> Result<Machine, String> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err("a machine needs a name".into());
    }
    let (url, url_token) = normalize_url(&input.url)?;
    let id = input.id.filter(|i| !i.is_empty());
    if machines
        .iter()
        .any(|m| Some(&m.id) != id.as_ref() && m.name.eq_ignore_ascii_case(&name))
    {
        return Err(format!("there is already a machine named \"{name}\""));
    }
    let token = input
        .token
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .or(url_token);
    match id {
        Some(id) => {
            let m = machines
                .iter_mut()
                .find(|m| m.id == id)
                .ok_or("that machine was removed")?;
            if m.url != url {
                m.host = None;
            }
            m.name = name;
            m.url = url;
            if let Some(t) = token {
                m.token = t;
            }
            Ok(m.clone())
        }
        None => {
            let m = Machine {
                id: crate::chat::new_uuid(),
                name,
                url,
                token: token.unwrap_or_default(),
                host: None,
            };
            machines.push(m.clone());
            Ok(m)
        }
    }
}

/// The machine a tool call's `machine` argument means: another one by name,
/// this one by its own name, then another by the name it gives itself. None
/// is this machine.
pub fn resolve(machines: &[Machine], r: &str, self_name: &str) -> Result<Option<Machine>, String> {
    let r = r.trim();
    if r.is_empty() {
        return Ok(None);
    }
    if let Some(m) = machines.iter().find(|m| m.name.eq_ignore_ascii_case(r)) {
        return Ok(Some(m.clone()));
    }
    if r.eq_ignore_ascii_case(self_name) {
        return Ok(None);
    }
    if let Some(m) = machines
        .iter()
        .find(|m| m.host.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(r)))
    {
        return Ok(Some(m.clone()));
    }
    let names: Vec<&str> = machines.iter().map(|m| m.name.as_str()).collect();
    Err(if names.is_empty() {
        format!("no machine \"{r}\"; none are set up (Settings, Machines)")
    } else {
        format!("no machine \"{r}\"; machines: {}", names.join(", "))
    })
}

/// How a call from another machine names it here: the machine set up with
/// that name for itself, if any (true), else its own name (false).
pub fn name_for_host(machines: &[Machine], host: &str) -> (String, bool) {
    machines
        .iter()
        .find(|m| {
            m.host
                .as_deref()
                .is_some_and(|h| h.eq_ignore_ascii_case(host))
        })
        .or_else(|| machines.iter().find(|m| m.name.eq_ignore_ascii_case(host)))
        .map_or((host.to_string(), false), |m| (m.name.clone(), true))
}

/// Calls a command on a machine's remote API. Blocking: run it off the async
/// runtime. Errors name the machine, never its address's token.
pub fn call(m: &Machine, command: &str, args: &Value, timeout: Duration) -> Result<Value, String> {
    post(
        m,
        &format!("/api/invoke/{command}"),
        "application/json",
        args.to_string().as_bytes(),
        timeout,
        command,
    )
}

/// Saves a file on a machine (its /api/upload) and returns its path there.
/// Blocking, like `call`.
pub fn upload(m: &Machine, name: &str, bytes: &[u8]) -> Result<String, String> {
    let path = format!("/api/upload?name={}", query_escape(name));
    let saved = post(
        m,
        &path,
        "application/octet-stream",
        bytes,
        UPLOAD_TIMEOUT,
        "upload",
    )?;
    saved["path"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("machine \"{}\" didn't say where it saved the file", m.name))
}

fn query_escape(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn post(
    m: &Machine,
    path: &str,
    content_type: &str,
    body: &[u8],
    timeout: Duration,
    command: &str,
) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .into();
    let url = format!("{}{path}", m.url);
    let mut req = agent.post(&url).header("Content-Type", content_type);
    if !m.token.is_empty() {
        req = req.header("Authorization", &format!("Bearer {}", m.token));
    }
    let mut res = req.send(body).map_err(|e| offline_error(&m.name, &e))?;
    let status = res.status().as_u16();
    let body = res.body_mut().read_to_string().unwrap_or_default();
    match status {
        200 => serde_json::from_str(&body)
            .map_err(|_| format!("machine \"{}\" sent a reply Mandor can't read", m.name)),
        401 => Err(format!(
            "machine \"{}\" refused the token; update it under Settings, Machines",
            m.name
        )),
        404 => Err(format!(
            "machine \"{}\" doesn't know \"{command}\"; it may run an older Mandor",
            m.name
        )),
        _ => {
            let msg = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_string))
                .unwrap_or_else(|| format!("HTTP {status}"));
            Err(format!("machine \"{}\": {msg}", m.name))
        }
    }
}

fn offline_error(name: &str, e: &ureq::Error) -> String {
    let why = match e {
        ureq::Error::Timeout(_) => "didn't answer in time",
        ureq::Error::HostNotFound => "its address doesn't resolve",
        ureq::Error::Io(io) if io.kind() == std::io::ErrorKind::ConnectionRefused => {
            "nothing is listening at its address (is Mandor running there, with Remote access on?)"
        }
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => "the secure connection failed",
        _ => "it can't be reached",
    };
    format!("machine \"{name}\" is offline: {why}")
}

fn update_host(id: &str, host: &str) {
    let mut machines = load();
    if let Some(m) = machines.iter_mut().find(|m| m.id == id) {
        if m.host.as_deref() != Some(host) {
            m.host = Some(host.to_string());
            let _ = save(&machines);
        }
    }
}

/// Tells every window and client, and connects anew with what was changed.
fn changed(app: &AppHandle, id: &str) {
    app.state::<crate::machine_link::Links>().renew(app, id);
    let _ = app.emit("machines-changed", json!({}));
}

// --- commands ---

#[tauri::command]
pub fn machines_list() -> Vec<MachineView> {
    load().iter().map(MachineView::from).collect()
}

/// Saves a machine only once it answers with this address and token.
#[tauri::command]
pub async fn machine_save(app: AppHandle, machine: MachineInput) -> Result<MachineView, String> {
    let saved = tauri::async_runtime::spawn_blocking(move || {
        let mut machines = load();
        let m = checked_input(&mut machines, machine, |m| {
            let info = call(m, "app_info", &json!({}), CHECK_TIMEOUT)?;
            Ok(info["host"].as_str().map(str::to_string))
        })?;
        save(&machines)?;
        Ok::<_, String>(MachineView::from(&m))
    })
    .await
    .map_err(|e| e.to_string())??;
    changed(&app, &saved.id);
    Ok(saved)
}

/// `machine_save` for a client of the remote API. A saved token only goes to
/// the address it was given for, so a client that never had it can't learn it
/// by pointing the machine at itself.
pub async fn machine_save_from_client(
    app: AppHandle,
    machine: MachineInput,
) -> Result<MachineView, String> {
    needs_token(&load(), &machine)?;
    machine_save(app, machine).await
}

fn needs_token(machines: &[Machine], input: &MachineInput) -> Result<(), String> {
    let saved = machines
        .iter()
        .find(|m| Some(&m.id) == input.id.as_ref() && !m.token.is_empty());
    let Some(saved) = saved else { return Ok(()) };
    let (url, url_token) = normalize_url(&input.url)?;
    let given = input.token.as_ref().is_some_and(|t| !t.trim().is_empty());
    if url == saved.url || given || url_token.is_some() {
        return Ok(());
    }
    Err("a new address needs the access token again".into())
}

/// `apply_input`, kept only when `check` reaches the result; records the
/// host it reports. On failure `machines` is left as it was.
fn checked_input(
    machines: &mut Vec<Machine>,
    input: MachineInput,
    check: impl FnOnce(&Machine) -> Result<Option<String>, String>,
) -> Result<Machine, String> {
    let mut next = machines.clone();
    let mut m = apply_input(&mut next, input)?;
    let host = check(&m)?;
    if host.is_some() {
        m.host = host;
        if let Some(saved) = next.iter_mut().find(|x| x.id == m.id) {
            saved.host = m.host.clone();
        }
    }
    *machines = next;
    Ok(m)
}

#[tauri::command]
pub fn machine_delete(app: AppHandle, id: String) -> Result<(), String> {
    let mut machines = load();
    machines.retain(|m| m.id != id);
    save(&machines)?;
    if let Some(w) = app.get_webview_window(&window_label(&id)) {
        let _ = w.close();
    }
    changed(&app, &id);
    Ok(())
}

/// Reaches the machine and checks the token: `{ host, version }`.
#[tauri::command]
pub async fn machine_check(id: String) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let m = load()
            .into_iter()
            .find(|m| m.id == id)
            .ok_or("that machine was removed")?;
        let info = call(&m, "app_info", &json!({}), CHECK_TIMEOUT)?;
        let host = info["host"].as_str().map(str::to_string);
        if let Some(h) = &host {
            update_host(&m.id, h);
        }
        Ok(json!({ "host": host, "version": info["version"] }))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn window_label(id: &str) -> String {
    format!("machine-{id}")
}

/// The machine's web UI, with the token it needs to sign in, opening `session`
/// when one is given.
fn window_url(m: &Machine, session: Option<&str>) -> Result<tauri::Url, String> {
    let mut url = tauri::Url::parse(&m.url).map_err(|e| e.to_string())?;
    if !m.token.is_empty() {
        url.query_pairs_mut().append_pair("token", &m.token);
    }
    if let Some(s) = session {
        url.set_fragment(Some(&session_fragment(s)?));
    }
    Ok(url)
}

/// Session ids are claude's UUIDs; anything else isn't put in a URL.
fn session_fragment(id: &str) -> Result<String, String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("that isn't a session id".into());
    }
    Ok(format!("session={id}"))
}

/// Opens (or focuses) a window showing another machine's web UI, at `session`
/// when one is given. It is a plain web page there: no window label matches a
/// capability, so it gets no access to this machine's commands.
#[tauri::command]
pub fn open_machine_window(
    app: AppHandle,
    id: String,
    session: Option<String>,
) -> Result<(), String> {
    let label = window_label(&id);
    if let Some(w) = app.get_webview_window(&label) {
        if let Some(s) = &session {
            let hash = serde_json::to_string(&session_fragment(s)?).map_err(|e| e.to_string())?;
            let _ = w.eval(format!("location.hash = {hash}"));
        }
        let _ = w.set_focus();
        return Ok(());
    }
    let m = load()
        .into_iter()
        .find(|m| m.id == id)
        .ok_or("that machine was removed")?;
    let url = window_url(&m, session.as_deref())?;
    tauri::WebviewWindowBuilder::new(&app, &label, tauri::WebviewUrl::External(url))
        .title(format!("Mandor: {}", m.name))
        .inner_size(1200.0, 800.0)
        .min_inner_size(600.0, 400.0)
        .build()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(id: Option<&str>, name: &str, url: &str, token: Option<&str>) -> MachineInput {
        MachineInput {
            id: id.map(str::to_string),
            name: name.into(),
            url: url.into(),
            token: token.map(str::to_string),
        }
    }

    #[test]
    fn upload_names_are_escaped_for_the_query() {
        assert_eq!(query_escape("shot.png"), "shot.png");
        assert_eq!(query_escape("a b&c=d#e.txt"), "a%20b%26c%3Dd%23e.txt");
        assert_eq!(query_escape("é"), "%C3%A9");
    }

    #[test]
    fn addresses_keep_only_scheme_host_and_port() {
        assert_eq!(
            normalize_url(" https://m2.tail.ts.net/some/path/ ").unwrap(),
            ("https://m2.tail.ts.net".into(), None)
        );
        assert_eq!(
            normalize_url("http://100.64.0.2:7420/?token=s3cret#session=x").unwrap(),
            ("http://100.64.0.2:7420".into(), Some("s3cret".into()))
        );
        assert_eq!(
            normalize_url("http://[::1]:7420").unwrap().0,
            "http://[::1]:7420"
        );
        assert!(normalize_url("ftp://host").is_err());
        assert!(normalize_url("host:7420").is_err());
    }

    #[test]
    fn saving_keeps_the_token_unless_a_new_one_is_given() {
        let mut ms = Vec::new();
        let m = apply_input(&mut ms, input(None, "M2", "http://m2:7420/?token=t1", None)).unwrap();
        assert_eq!(m.token, "t1");
        let m = apply_input(
            &mut ms,
            input(Some(&m.id), "M2 Pro", "http://m2:7420", None),
        )
        .unwrap();
        assert_eq!((m.name.as_str(), m.token.as_str()), ("M2 Pro", "t1"));
        let m = apply_input(
            &mut ms,
            input(Some(&m.id), "M2 Pro", "http://m2:7420", Some(" t2 ")),
        )
        .unwrap();
        assert_eq!(m.token, "t2");
        assert_eq!(ms.len(), 1);
    }

    #[test]
    fn a_new_address_forgets_the_learned_host() {
        let mut ms = Vec::new();
        let id = apply_input(&mut ms, input(None, "pc", "http://pc:7420", None))
            .unwrap()
            .id;
        ms[0].host = Some("office-pc".into());
        apply_input(&mut ms, input(Some(&id), "pc", "http://pc:7420/", None)).unwrap();
        assert_eq!(ms[0].host.as_deref(), Some("office-pc"));
        apply_input(&mut ms, input(Some(&id), "pc", "http://pc2:7420", None)).unwrap();
        assert_eq!(ms[0].host, None);
    }

    #[test]
    fn a_client_cant_send_a_saved_token_to_another_address() {
        let mut ms = Vec::new();
        let new = input(None, "M2", "http://m2:7420", Some("t1"));
        assert!(needs_token(&ms, &new).is_ok());
        let id = apply_input(&mut ms, new).unwrap().id;
        let edit = |url, token| needs_token(&ms, &input(Some(&id), "Studio", url, token));
        assert!(edit("http://m2:7420/", None).is_ok());
        assert!(edit("http://other:7420", None).is_err());
        assert!(edit("https://m2:7420", Some(" ")).is_err());
        assert!(edit("http://other:7420", Some("t2")).is_ok());
        assert!(edit("http://other:7420/?token=t2", None).is_ok());
    }

    #[test]
    fn a_machine_is_saved_only_when_its_check_passes() {
        let mut ms = Vec::new();
        let refused = checked_input(
            &mut ms,
            input(None, "M2", "http://m2:7420", Some("t1")),
            |m| {
                assert_eq!((m.url.as_str(), m.token.as_str()), ("http://m2:7420", "t1"));
                Err("machine \"M2\" refused the token".into())
            },
        );
        assert_eq!(refused.unwrap_err(), "machine \"M2\" refused the token");
        assert!(ms.is_empty(), "a failed check saves nothing");

        let m = checked_input(
            &mut ms,
            input(None, "M2", "http://m2:7420", Some("t1")),
            |_| Ok(Some("studio-mac".into())),
        )
        .unwrap();
        assert_eq!(m.host.as_deref(), Some("studio-mac"));
        assert_eq!(ms[0].host.as_deref(), Some("studio-mac"));

        let edit = checked_input(
            &mut ms,
            input(Some(&m.id), "M2", "http://m2b:7420", Some("t2")),
            |m| {
                assert_eq!(m.token, "t2", "the check uses the new token");
                Err("offline".into())
            },
        );
        assert!(edit.is_err());
        assert_eq!(
            (ms[0].url.as_str(), ms[0].token.as_str()),
            ("http://m2:7420", "t1"),
            "a failed edit keeps the saved machine as it was"
        );

        let kept = checked_input(
            &mut ms,
            input(Some(&m.id), "M2", "http://m2:7420", None),
            |m| {
                assert_eq!(m.token, "t1", "a blank token checks with the saved one");
                Ok(None)
            },
        )
        .unwrap();
        assert_eq!(kept.host.as_deref(), Some("studio-mac"));
        assert!(
            checked_input(&mut ms, input(None, " ", "http://a", None), |_| {
                panic!("an invalid input isn't checked")
            })
            .is_err()
        );
    }

    #[test]
    fn names_are_required_and_unique() {
        let mut ms = Vec::new();
        assert!(apply_input(&mut ms, input(None, " ", "http://a", None)).is_err());
        let id = apply_input(&mut ms, input(None, "Mac", "http://a", None))
            .unwrap()
            .id;
        assert!(apply_input(&mut ms, input(None, "mac", "http://b", None)).is_err());
        assert!(apply_input(&mut ms, input(Some(&id), "MAC", "http://a", None)).is_ok());
        assert!(apply_input(&mut ms, input(Some("gone"), "x", "http://a", None)).is_err());
    }

    #[test]
    fn clients_never_see_the_token() {
        let m = Machine {
            id: "1".into(),
            name: "m2".into(),
            url: "http://m2".into(),
            token: "secret".into(),
            host: None,
        };
        let v = serde_json::to_string(&MachineView::from(&m)).unwrap();
        assert!(!v.contains("secret"));
        assert!(v.contains("\"hasToken\":true"));
    }

    fn two() -> Vec<Machine> {
        vec![
            Machine {
                id: "1".into(),
                name: "PC".into(),
                host: Some("office-pc".into()),
                ..Default::default()
            },
            Machine {
                id: "2".into(),
                name: "M2".into(),
                host: Some("studio-mac".into()),
                ..Default::default()
            },
        ]
    }

    #[test]
    fn a_machine_is_found_by_name_then_as_this_one_then_by_host() {
        let ms = two();
        let id = |r: &str, me: &str| resolve(&ms, r, me).map(|m| m.map(|m| m.id));
        assert_eq!(id("", "laptop"), Ok(None));
        assert_eq!(id("pc", "laptop"), Ok(Some("1".into())));
        assert_eq!(id("Studio-Mac", "laptop"), Ok(Some("2".into())));
        assert_eq!(id("LAPTOP", "laptop"), Ok(None));
        // A peer that learned this machine's own name doesn't shadow it.
        assert_eq!(id("office-pc", "office-pc"), Ok(None));
        let e = id("m3", "laptop").unwrap_err();
        assert!(e.contains("machines: PC, M2"), "{e}");
        assert!(resolve(&[], "m3", "laptop")
            .unwrap_err()
            .contains("none are set up"));
    }

    #[test]
    fn a_calling_machine_is_named_as_it_is_set_up_here() {
        let ms = two();
        assert_eq!(name_for_host(&ms, "STUDIO-MAC"), ("M2".into(), true));
        assert_eq!(name_for_host(&ms, "pc"), ("PC".into(), true));
        assert_eq!(name_for_host(&ms, "laptop"), ("laptop".into(), false));
    }

    #[test]
    fn the_window_url_carries_the_token() {
        let m = Machine {
            url: "https://m2.ts.net".into(),
            token: "a b".into(),
            ..Default::default()
        };
        assert_eq!(
            window_url(&m, None).unwrap().as_str(),
            "https://m2.ts.net/?token=a+b"
        );
        assert_eq!(
            window_url(&m, Some("6f1c-42ab")).unwrap().as_str(),
            "https://m2.ts.net/?token=a+b#session=6f1c-42ab"
        );
        assert!(window_url(&m, Some("x\";alert(1)//")).is_err());
    }
}
