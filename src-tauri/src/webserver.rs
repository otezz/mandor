//! Remote access: an optional HTTP+WebSocket server that serves the exact same
//! `ui/` frontend. By default it binds loopback only, reachable through a
//! tunnel you already trust (an SSH port-forward, or `tailscale serve`
//! publishing this loopback port onto your tailnet) — the tunnel is the whole
//! security boundary, the same principle as the outbound SSH-host feature.
//! `RemoteConfig::bind_lan` is a separate, explicit opt-in to bind every
//! interface instead, so any device on the same LAN can connect directly with
//! no tunnel at all; that's a real widening of who can reach this, not a
//! default.
//!
//! `ui/app.js` has exactly one seam where it reaches the backend:
//! `window.__TAURI__.core.invoke` / `.event.listen`. When that global is absent
//! (a plain browser tab, not the Tauri webview) the frontend's own transport
//! shim switches to `fetch()` for commands and one shared WebSocket for events —
//! see the top of `ui/app.js`. This module is the server side of that shim: a
//! generic `/api/invoke/{command}` dispatcher that calls the *exact same*
//! `#[tauri::command]` functions the desktop app calls (no duplicated logic),
//! and a `/ws` bridge that re-publishes Tauri's own `pty-output` / `pty-exit` /
//! `store-update` events to connected browsers.
//!
//! Deliberately out of scope here (see `ui/app.js`'s `IS_REMOTE` gating): native
//! window chrome, opening new OS windows, the native folder-picker dialog
//! (replaced by the `browse_dir` command, a plain directory listing) and the
//! autostart toggle (switching profile reloads the tab on `?profile=<id>` instead
//! of opening a window).

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use axum::{
    body::Bytes,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        DefaultBodyLimit, Path as AxumPath, Query, State,
    },
    http::{header, HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tauri::{AppHandle, Listener, Manager};

use crate::chat::{self, ChatState};
use crate::machine_link::Links;
use crate::pty::{self, PtyState};
use crate::store::{self, RemoteConfig, StoreState};

#[derive(rust_embed::RustEmbed)]
#[folder = "../ui"]
struct UiAssets;

/// Start the remote server in the background. Fire-and-forget: a bind failure
/// (e.g. the port is already in use) is logged, not fatal to the app — Mandor
/// works fully offline either way, remote access is strictly additive.
pub fn spawn(app: AppHandle, config: RemoteConfig) {
    if !config.enabled {
        return;
    }
    tauri::async_runtime::spawn(async move {
        if let Err(e) = run(app, config).await {
            eprintln!("[mandor] remote server: {e}");
        }
    });
}

async fn run(app: AppHandle, config: RemoteConfig) -> Result<(), String> {
    if let Some(dir) = uploads_dir() {
        tauri::async_runtime::spawn_blocking(move || purge_old_uploads(&dir, UPLOAD_RETENTION));
    }
    let token = config.token.trim().to_string();
    let cookie = token_cookie_name(config.port);
    let router = crate::page::mount(Router::new());
    let router = crate::webeditor::mount(router, editor_proxy)
        .route("/ws", get(ws_handler))
        // Above the 2 MB default: a chat message can carry pasted images.
        .route(
            "/api/invoke/{command}",
            post(invoke_handler)
                .layer::<_, std::convert::Infallible>(DefaultBodyLimit::max(MAX_INVOKE_BYTES))
                .layer(tower_http::compression::CompressionLayer::new()),
        )
        .route("/api/upload", upload_route())
        .fallback(get(asset_handler).layer(tower_http::compression::CompressionLayer::new()))
        .layer(axum::middleware::from_fn(move |req, next| {
            check_token(token.clone(), cookie.clone(), req, next)
        }))
        .with_state(app);

    // Bind every interface only when the user explicitly opted into LAN access
    // (see RemoteConfig::bind_lan) — the default stays loopback-only, so a
    // fresh install or an unmodified config never becomes reachable from the
    // network just because "enabled" is on.
    let host = if config.bind_lan {
        [0, 0, 0, 0]
    } else {
        [127, 0, 0, 1]
    };
    let addr = SocketAddr::from((host, config.port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("bind {addr}: {e}"))?;
    if config.bind_lan {
        println!(
            "[mandor] remote server listening on http://{addr} (LAN — reachable by any device on this network)"
        );
    } else {
        println!("[mandor] remote server listening on http://{addr}");
    }
    axum::serve(listener, router)
        .await
        .map_err(|e| e.to_string())
}

#[derive(Debug, PartialEq)]
enum TokenAuth {
    Refused,
    /// In the URL: a page load, whose scripts and styles then can't carry it.
    Query,
    /// A header or the cookie set by a page load.
    Carried,
}

/// One cookie per port: cookies are scoped to a host, not a port, so two
/// Mandors reached at one address would otherwise overwrite each other's.
fn token_cookie_name(port: u16) -> String {
    format!("mandor_token_{port}")
}

/// Hex, so any token is a valid cookie value.
fn token_cookie_value(token: &str) -> String {
    token.bytes().map(|b| format!("{b:02x}")).collect()
}

fn token_auth(
    token: &str,
    cookie: &str,
    headers: &axum::http::HeaderMap,
    query: &str,
) -> TokenAuth {
    // Another Mandor sends the token as a header, which stays out of URLs and
    // so out of access logs.
    let bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let want = token_cookie_value(token);
    let has_cookie = headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .any(|(k, v)| k == cookie && v == want);
    if bearer == Some(token) || has_cookie {
        TokenAuth::Carried
    } else if query_param(query, "token") == Some(token) {
        TokenAuth::Query
    } else {
        TokenAuth::Refused
    }
}

async fn check_token(
    token: String,
    cookie: String,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if token.is_empty() || is_install_asset(req.uri().path()) {
        return next.run(req).await;
    }
    let query = req.uri().query().unwrap_or("");
    match token_auth(&token, &cookie, req.headers(), query) {
        TokenAuth::Refused => {
            (StatusCode::UNAUTHORIZED, "missing or wrong ?token=").into_response()
        }
        TokenAuth::Carried => next.run(req).await,
        TokenAuth::Query => {
            let mut res = next.run(req).await;
            let set = format!(
                "{cookie}={}; Path=/; HttpOnly; SameSite=Strict; Max-Age=31536000",
                token_cookie_value(&token)
            );
            if let Ok(v) = axum::http::HeaderValue::from_str(&set) {
                res.headers_mut().append(axum::http::header::SET_COOKIE, v);
            }
            res
        }
    }
}

/// Home-screen install files: iOS fetches the manifest and icons without the
/// page's query string, so they can't carry the token. They're static and hold
/// nothing private.
fn is_install_asset(path: &str) -> bool {
    let path = path.strip_prefix("/old").unwrap_or(path);
    !path.contains("..")
        && (path == "/manifest.webmanifest" || path == "/sw.js" || path.starts_with("/icons/"))
}

fn query_param<'q>(query: &'q str, key: &str) -> Option<&'q str> {
    query.split('&').find_map(|pair| {
        let mut it = pair.splitn(2, '=');
        let k = it.next()?;
        (k == key).then(|| it.next().unwrap_or(""))
    })
}

// --- static assets (the same ui/ the desktop webview loads) ---

async fn asset_handler(uri: Uri, headers: HeaderMap) -> Response {
    asset(uri.path().trim_start_matches('/'), &headers)
}

/// A file of the old window's page.
pub fn asset(path: &str, headers: &HeaderMap) -> Response {
    let Some(file) = UiAssets::get(path) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let etag = asset_etag(&file.metadata.sha256_hash());
    // no-cache, not no-store: the browser must revalidate on every load, so a
    // stale app.js can't linger (mobile heuristic caching did that before), but
    // an unchanged file costs a 304 instead of a full download on a slow link.
    let cache = [
        (header::ETAG, etag.clone()),
        (header::CACHE_CONTROL, "no-cache".to_string()),
    ];
    if etag_matches(headers, &etag) {
        return (StatusCode::NOT_MODIFIED, cache).into_response();
    }
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    (
        [(header::CONTENT_TYPE, mime.as_ref().to_string())],
        cache,
        file.data.into_owned(),
    )
        .into_response()
}

pub fn asset_etag(hash: &[u8; 32]) -> String {
    let hex: String = hash[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("\"{hex}\"")
}

pub fn etag_matches(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*"))
}

// --- file uploads: browser paste / drop / picker -> a path claude can read ---

const MAX_UPLOAD_BYTES: usize = 50 * 1024 * 1024;
const MAX_INVOKE_BYTES: usize = 32 * 1024 * 1024;
const UPLOAD_RETENTION: Duration = Duration::from_secs(14 * 24 * 60 * 60);

fn uploads_dir() -> Option<PathBuf> {
    pty::mandor_cache_dir().map(|c| c.join("uploads"))
}

async fn editor_proxy(State(app): State<AppHandle>, req: axum::extract::Request) -> Response {
    crate::webeditor::proxy(app, req).await
}

fn upload_route<S: Clone + Send + Sync + 'static>() -> axum::routing::MethodRouter<S> {
    post(upload_handler).layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES))
}

async fn upload_handler(Query(query): Query<HashMap<String, String>>, body: Bytes) -> Response {
    if body.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "empty upload" })),
        )
            .into_response();
    }
    let Some(dir) = uploads_dir() else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "no cache directory" })),
        )
            .into_response();
    };
    let name = query.get("name").cloned().unwrap_or_default();
    let saved = tauri::async_runtime::spawn_blocking(move || {
        purge_old_uploads(&dir, UPLOAD_RETENTION);
        save_upload(&dir, &name, &body)
    })
    .await;
    match saved {
        Ok(Ok(path)) => Json(json!({ "path": path.to_string_lossy() })).into_response(),
        Ok(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// Reduce a client-supplied name to a safe single path component: no
/// directories, no leading dot, and only characters that never need quoting
/// when the path is typed into a terminal.
fn sanitize_upload_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let name: String = cleaned.trim_start_matches('.').chars().take(100).collect();
    if name.is_empty() {
        "file".to_string()
    } else {
        name
    }
}

/// Write `bytes` to a fresh, owner-only file in `dir`. The random prefix plus
/// `create_new` means an upload can never overwrite or be confused with another.
fn save_upload(dir: &Path, raw_name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    use std::io::Write;
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)?;

    let name = sanitize_upload_name(raw_name);
    loop {
        let prefix = std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish();
        let path = dir.join(format!("{prefix:016x}-{name}"));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&path) {
            Ok(mut f) => {
                f.write_all(bytes)?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

fn purge_old_uploads(dir: &Path, retention: Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let expired = entry
            .metadata()
            .ok()
            .filter(|m| m.is_file())
            .and_then(|m| m.modified().ok())
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > retention);
        if expired {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

// --- generic command dispatch: mirrors the Tauri IPC surface over HTTP ---

async fn invoke_handler(
    State(app): State<AppHandle>,
    AxumPath(command): AxumPath<String>,
    body: Bytes,
) -> Response {
    let args: Value = if body.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
        }
    };
    let reply = match command.as_str() {
        // Serialized as it is kept: through a Value, every logged event would be
        // parsed back first.
        "chat_snapshot" => match req_str(&args, "id") {
            Ok(id) => chat::chat_snapshot(app.clone(), id)
                .await
                .map(|s| Json(s).into_response()),
            Err(e) => Err(e),
        },
        _ => dispatch(&app, &command, args)
            .await
            .map(|v| Json(v).into_response()),
    };
    reply.unwrap_or_else(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response())
}

fn opt_str(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_string)
}
fn req_str(v: &Value, k: &str) -> Result<String, String> {
    opt_str(v, k).ok_or_else(|| format!("missing field: {k}"))
}
fn req_map(v: &Value, k: &str) -> Result<serde_json::Map<String, Value>, String> {
    v.get(k)
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| format!("missing/invalid field: {k}"))
}
fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}
fn num_u16(v: &Value, k: &str) -> Result<u16, String> {
    v.get(k)
        .and_then(Value::as_u64)
        .and_then(|n| u16::try_from(n).ok())
        .ok_or_else(|| format!("missing/invalid field: {k}"))
}
fn to_value<T: serde::Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

/// The command surface exposed remotely. Window-chrome and native-dialog
/// commands (hide_to_tray, minimize_window, toggle_maximize, is_maximized,
/// open_session_window, open_profile_window, the autostart/dialog plugins) are
/// deliberately absent — `ui/app.js` hides the UI that would call them when
/// `IS_REMOTE` is set, per the module doc comment above.
async fn dispatch(app: &AppHandle, command: &str, args: Value) -> Result<Value, String> {
    let pty_state = app.state::<PtyState>();
    let chat_state = app.state::<ChatState>();
    let store_state = app.state::<StoreState>();
    match command {
        "open_pty" => {
            pty::open_pty(
                app.clone(),
                req_str(&args, "id")?,
                req_str(&args, "cwd")?,
                num_u16(&args, "cols")?,
                num_u16(&args, "rows")?,
                opt_str(&args, "resume"),
                opt_str(&args, "name"),
                flag(&args, "worktree"),
                opt_str(&args, "sessionId"),
                opt_str(&args, "model"),
                flag(&args, "remoteControl"),
                flag(&args, "incognito"),
                opt_str(&args, "profileId"),
                flag(&args, "yolo"),
                opt_str(&args, "prompt"),
            )
            .await?;
            Ok(Value::Null)
        }
        "write_pty" => {
            pty::write_pty(pty_state, req_str(&args, "id")?, req_str(&args, "data")?)?;
            Ok(Value::Null)
        }
        "resize_pty" => {
            pty::resize_pty(
                pty_state,
                req_str(&args, "id")?,
                num_u16(&args, "cols")?,
                num_u16(&args, "rows")?,
                req_str(&args, "clientId")?,
            )?;
            Ok(Value::Null)
        }
        "claim_control" => {
            pty::claim_control(
                pty_state,
                req_str(&args, "id")?,
                req_str(&args, "clientId")?,
            )?;
            Ok(Value::Null)
        }
        "close_pty" => {
            pty::close_pty(pty_state, req_str(&args, "id")?)?;
            Ok(Value::Null)
        }
        "set_claude_path" => {
            pty::set_claude_path(pty_state, opt_str(&args, "path"));
            Ok(Value::Null)
        }
        "running_ptys" => to_value(pty::running_ptys(pty_state)),
        "approval_reply" => {
            crate::session_tools::approval_reply(
                app.state(),
                args.get("id")
                    .and_then(Value::as_u64)
                    .ok_or("missing/invalid field: id")?,
                flag(&args, "approved"),
            );
            Ok(Value::Null)
        }
        "pending_approvals" => to_value(crate::session_tools::pending_approvals(
            app.state(),
            opt_str(&args, "profileId"),
        )),
        "session_list" => {
            crate::client_api::session_list(app.clone(), opt_str(&args, "profileId")).await
        }
        // A session tool call from a session on another Mandor (machines.rs).
        "peer_tool" => {
            crate::session_tools::peer_call(app, &args, opt_str(&args, "profileId")).await
        }
        "machines_list" => to_value(crate::machines::machines_list()),
        "machine_save" => to_value(
            crate::machines::machine_save_from_client(
                app.clone(),
                serde_json::from_value(args.get("machine").cloned().unwrap_or(Value::Null))
                    .map_err(|_| "invalid machine: it needs a name and a url")?,
            )
            .await?,
        ),
        "machine_delete" => {
            crate::machines::machine_delete(app.clone(), req_str(&args, "id")?)?;
            Ok(Value::Null)
        }
        "machine_check" => crate::machines::machine_check(req_str(&args, "id")?).await,
        "machine_invoke" => {
            let command = req_str(&args, "command")?;
            // One hop: a machine's own machines are its business, and two that
            // name each other would forward for ever.
            if command.starts_with("machine") {
                return Err(format!("{command} can't be run on another machine"));
            }
            crate::machine_link::machine_invoke(
                req_str(&args, "machine")?,
                command,
                args.get("args").cloned(),
            )
            .await
        }
        "machine_resize" => {
            crate::machine_link::machine_resize(
                req_str(&args, "machine")?,
                req_str(&args, "id")?,
                num_u16(&args, "cols")?,
                num_u16(&args, "rows")?,
                args.get("claim").and_then(Value::as_bool),
            )
            .await?;
            Ok(Value::Null)
        }
        "session_create" => to_value(
            crate::client_api::session_create(
                app.clone(),
                opt_str(&args, "profileId"),
                serde_json::from_value(args.get("options").cloned().unwrap_or(Value::Null))
                    .map_err(|e| format!("invalid options: {e}"))?,
            )
            .await?,
        ),
        "session_resume" => {
            crate::client_api::session_resume(
                app.clone(),
                opt_str(&args, "profileId"),
                req_str(&args, "id")?,
            )
            .await?;
            Ok(Value::Null)
        }
        "session_restart" => {
            crate::client_api::session_restart(
                app.clone(),
                opt_str(&args, "profileId"),
                req_str(&args, "id")?,
                opt_str(&args, "kind"),
            )
            .await?;
            Ok(Value::Null)
        }
        "session_suspend" => {
            crate::client_api::session_suspend(
                app.clone(),
                opt_str(&args, "profileId"),
                req_str(&args, "id")?,
            )
            .await?;
            Ok(Value::Null)
        }
        "session_close" => {
            crate::client_api::session_close(
                app.clone(),
                opt_str(&args, "profileId"),
                req_str(&args, "id")?,
            )
            .await?;
            Ok(Value::Null)
        }
        "session_update" => to_value(
            crate::client_store::session_update(
                app.clone(),
                opt_str(&args, "profileId"),
                req_str(&args, "id")?,
                req_map(&args, "patch")?,
            )
            .await?,
        ),
        "session_move" => to_value(
            crate::client_store::session_move(
                app.clone(),
                opt_str(&args, "profileId"),
                req_str(&args, "id")?,
                opt_str(&args, "groupId"),
                opt_str(&args, "beforeId"),
            )
            .await?,
        ),
        "group_create" => to_value(
            crate::client_store::group_create(
                app.clone(),
                opt_str(&args, "profileId"),
                opt_str(&args, "name"),
                opt_str(&args, "dir"),
            )
            .await?,
        ),
        "group_update" => to_value(
            crate::client_store::group_update(
                app.clone(),
                opt_str(&args, "profileId"),
                req_str(&args, "id")?,
                req_map(&args, "patch")?,
            )
            .await?,
        ),
        "group_move" => to_value(
            crate::client_store::group_move(
                app.clone(),
                opt_str(&args, "profileId"),
                req_str(&args, "id")?,
                opt_str(&args, "beforeId"),
            )
            .await?,
        ),
        "group_delete" => to_value(
            crate::client_store::group_delete(
                app.clone(),
                opt_str(&args, "profileId"),
                req_str(&args, "id")?,
            )
            .await?,
        ),
        "settings_update" => to_value(
            crate::client_store::settings_update(
                app.clone(),
                opt_str(&args, "profileId"),
                req_map(&args, "patch")?,
            )
            .await?,
        ),
        "recent_dir_forget" => to_value(
            crate::client_store::recent_dir_forget(
                app.clone(),
                opt_str(&args, "profileId"),
                req_str(&args, "path")?,
            )
            .await?,
        ),
        "ack_attention" => {
            crate::runtime::ack_attention(app.clone(), req_str(&args, "id")?);
            Ok(Value::Null)
        }
        "set_viewing" => {
            crate::client_api::set_viewing(
                app.state(),
                req_str(&args, "clientId")?,
                serde_json::from_value(args.get("ids").cloned().unwrap_or(Value::Null))
                    .map_err(|e| format!("missing/invalid field: ids ({e})"))?,
                Some(flag(&args, "focused")),
            );
            Ok(Value::Null)
        }
        "open_chat" => {
            chat::open_chat(
                app.clone(),
                req_str(&args, "id")?,
                req_str(&args, "cwd")?,
                opt_str(&args, "resume"),
                opt_str(&args, "sessionId"),
                opt_str(&args, "name"),
                flag(&args, "worktree"),
                opt_str(&args, "model"),
                opt_str(&args, "profileId"),
                flag(&args, "yolo"),
                opt_str(&args, "prompt"),
            )
            .await?;
            Ok(Value::Null)
        }
        "chat_send" => {
            chat::chat_send(
                app.clone(),
                req_str(&args, "id")?,
                req_str(&args, "text")?,
                args.get("images")
                    .filter(|v| !v.is_null())
                    .map(|v| serde_json::from_value(v.clone()))
                    .transpose()
                    .map_err(|e| format!("images: {e}"))?,
            )
            .await?;
            Ok(Value::Null)
        }
        "chat_bash" => {
            chat::chat_bash(
                chat_state,
                app.clone(),
                req_str(&args, "id")?,
                req_str(&args, "command")?,
            )
            .await?;
            Ok(Value::Null)
        }
        "chat_queued_images" => to_value(chat::chat_queued_images(
            chat_state,
            req_str(&args, "id")?,
            req_str(&args, "uuid")?,
        )?),
        "chat_control" => to_value(
            chat::chat_control(
                app.clone(),
                req_str(&args, "id")?,
                args.get("request")
                    .cloned()
                    .ok_or("missing field: request")?,
            )
            .await?,
        ),
        "chat_permission" => {
            chat::chat_permission(
                app.clone(),
                req_str(&args, "id")?,
                req_str(&args, "requestId")?,
                args.get("response")
                    .cloned()
                    .ok_or("missing field: response")?,
            )
            .await?;
            Ok(Value::Null)
        }
        "close_chat" => {
            chat::close_chat(chat_state, req_str(&args, "id")?)?;
            Ok(Value::Null)
        }
        "running_chats" => to_value(chat::running_chats(chat_state)),
        "chat_location" => to_value(
            chat::chat_location(chat_state, req_str(&args, "id")?, req_str(&args, "cwd")?).await?,
        ),
        "chat_history" => to_value(
            chat::chat_history(
                chat_state,
                req_str(&args, "id")?,
                opt_str(&args, "profileId"),
            )
            .await?,
        ),
        "chat_image" => to_value(
            chat::chat_image(
                req_str(&args, "id")?,
                opt_str(&args, "toolUseId"),
                opt_str(&args, "path"),
                opt_str(&args, "profileId"),
            )
            .await?,
        ),
        "chat_status" => to_value(
            chat::chat_status(
                chat_state,
                req_str(&args, "id")?,
                opt_str(&args, "profileId"),
            )
            .await?,
        ),
        "create_profile" => {
            pty::create_profile(req_str(&args, "id")?, flag(&args, "copyLogin")).await?;
            Ok(Value::Null)
        }
        "delete_profile" => {
            pty::delete_profile(req_str(&args, "id")?)?;
            Ok(Value::Null)
        }
        "list_sessions" => {
            to_value(crate::sessions::list_sessions(opt_str(&args, "profileId")).await?)
        }
        "session_mtimes" => to_value(
            crate::sessions::session_mtimes(
                serde_json::from_value(args.get("ids").cloned().unwrap_or_default())
                    .map_err(|e| format!("ids: {e}"))?,
                opt_str(&args, "profileId"),
            )
            .await?,
        ),
        "session_pr" => to_value(
            crate::sessions::session_pr(
                req_str(&args, "id")?,
                req_str(&args, "cwd")?,
                opt_str(&args, "profileId"),
            )
            .await?,
        ),
        "session_worktree" => to_value(
            crate::worktree::session_worktree(req_str(&args, "id")?, opt_str(&args, "profileId"))
                .await?,
        ),
        "remove_worktree" => {
            crate::worktree::remove_worktree(req_str(&args, "path")?).await?;
            Ok(Value::Null)
        }
        "browse_dir" => Ok(browse_dir(
            opt_str(&args, "path"),
            args.get("files")
                .and_then(|f| serde_json::from_value(f.clone()).ok()),
        )),
        "create_dir" => Ok(json!(create_dir(
            &req_str(&args, "path")?,
            &req_str(&args, "name")?
        )?)),
        "get_store" => Ok(store::get_store(store_state, opt_str(&args, "profileId"))),
        "save_store" => store::save_store(
            app.clone(),
            opt_str(&args, "profileId"),
            args.get("value").cloned().unwrap_or(Value::Null),
            args.get("baseRev").and_then(Value::as_u64),
        )
        .await
        .map(Value::from),
        "get_profiles" => Ok(store::get_profiles()),
        "save_profiles" => {
            store::save_profiles(args.get("profiles").cloned().unwrap_or(Value::Null))?;
            Ok(Value::Null)
        }
        "remote_config" => Ok(store::remote_config_view(&store::get_remote_config())),
        "remote_config_update" => {
            store::patch_remote_config(args.get("patch").cloned().unwrap_or(Value::Null))
        }
        "app_info" => Ok(super::app_info(app.clone())),
        "is_dev" => Ok(json!(super::is_dev())),
        "detect_editors" => to_value(super::detect_editors().await),
        "detect_terminals" => to_value(super::detect_terminals().await),
        "list_fonts" => to_value(super::list_fonts().await?),
        "push_public_key" => Ok(json!(crate::push::push_public_key()?)),
        "push_subscribe" => {
            let sub = serde_json::from_value(args.get("subscription").cloned().unwrap_or_default())
                .map_err(|e| e.to_string())?;
            crate::push::push_subscribe(sub)?;
            Ok(Value::Null)
        }
        "push_unsubscribe" => {
            crate::push::push_unsubscribe(req_str(&args, "endpoint")?)?;
            Ok(Value::Null)
        }
        "open_session_folder" => {
            super::open_session_folder(
                app.clone(),
                opt_str(&args, "profileId"),
                req_str(&args, "id")?,
                req_str(&args, "with")?,
            )
            .await?;
            Ok(Value::Null)
        }
        "open_url" => {
            super::open_url(req_str(&args, "url")?)?;
            Ok(Value::Null)
        }
        "read_audio_data" => Ok(json!(
            super::read_audio_data(req_str(&args, "path")?).await?
        )),
        "update_available" => Ok(json!(super::update_available(app.state())
            .await
            .unwrap_or(false))),
        "restart_app" => {
            super::restart_app(app.clone(), app.state());
            Ok(Value::Null)
        }
        "quit_app" => {
            super::quit_app(app.clone());
            Ok(Value::Null)
        }
        other => Err(format!("unknown or unavailable remotely: {other}")),
    }
}

// --- folder browsing (remote stand-in for the native file/folder dialog) ---
//
// A real Tauri command (registered in main.rs's generate_handler!) rather than
// a one-off HTTP route: the desktop app never calls this (it has the native
// dialog), but defining it as a command lets the remote dispatch table below
// call it exactly like every other command, through the one generic path,
// instead of carrying a second, differently-shaped route just for this.

#[tauri::command]
/// `files`: also list the files with one of these endings.
pub fn browse_dir(path: Option<String>, files: Option<Vec<String>>) -> Value {
    let home = || dirs_home().unwrap_or_else(|| PathBuf::from("/"));
    let requested = path
        .filter(|p| !p.is_empty())
        .map_or_else(home, |p| from_home(&p, home()));
    let missing = !requested.is_dir();
    let dir = if missing { home() } else { requested };
    let wanted = |name: &std::ffi::OsStr| {
        let ending = std::path::Path::new(name).extension();
        let ending = ending.map(|e| e.to_string_lossy().to_lowercase());
        ending.is_some_and(|e| files.iter().flatten().any(|f| *f == e))
    };
    let (mut entries, mut found) = (Vec::new(), Vec::new());
    if let Ok(read) = std::fs::read_dir(&dir) {
        for entry in read.flatten() {
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if !is_dir && !wanted(&entry.file_name()) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue; // hide dotfiles/dirs — matches the native picker's default view
            }
            let into = if is_dir { &mut entries } else { &mut found };
            into.push(json!({
                "name": name,
                "path": entry.path().to_string_lossy(),
            }));
        }
    }
    for list in [&mut entries, &mut found] {
        list.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    }
    json!({
        "path": dir.to_string_lossy(),
        "parent": dir.parent().map(|p| p.to_string_lossy().into_owned()),
        "entries": entries,
        "files": found,
        "missing": missing,
    })
}

/// `~` in front stands for the home folder, as in a shell.
fn from_home(path: &str, home: PathBuf) -> PathBuf {
    match path.strip_prefix('~') {
        Some("") => home,
        Some(rest) if rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
        _ => PathBuf::from(path),
    }
}

/// Makes the folder `name` in `path` and returns where it is.
fn create_dir(path: &str, name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
        return Err(format!("not a name for a folder: {name}"));
    }
    let dir = std::path::Path::new(path).join(name);
    std::fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir.to_string_lossy().into_owned())
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

// --- WebSocket bridge: forwards pty-output / pty-exit / store-update ---

async fn ws_handler(State(app): State<AppHandle>, uri: Uri, ws: WebSocketUpgrade) -> Response {
    // Tags this connection with the same clientId resize_pty/claim_control use,
    // so its claimed session sizes can be released (see pty::client_disconnected)
    // the moment this socket closes — a real disconnect signal a stateless
    // /api/invoke POST can't give us.
    let query = uri.query().unwrap_or("");
    let client_id = query_param(query, "clientId").map(str::to_string);
    let streams = (query_param(query, "streams") == Some("shown")).then(Shown::default);
    ws.on_upgrade(move |socket| bridge(socket, app, client_id, streams))
}

const BRIDGED_EVENTS: [&str; 10] = [
    "session-started",
    "session-status",
    "pty-output",
    "pty-exit",
    "store-update",
    "chat-event",
    "chat-exit",
    "approval-request",
    "approval-closed",
    "machines-changed",
];

/// How far behind a client may fall before it is dropped. It reconnects and
/// reloads (events are not replayed), rather than its backlog growing without
/// bound behind a stalled phone or tunnel.
const WS_BACKLOG_MAX: usize = 8 << 20;

/// Bytes queued for one client and not yet sent.
#[derive(Default)]
struct Backlog {
    bytes: AtomicUsize,
    overflow: tokio::sync::Notify,
}

impl Backlog {
    /// Counts a message in; false once the client is too far behind.
    fn admit(&self, len: usize) -> bool {
        let over = self.bytes.fetch_add(len, Ordering::Relaxed) + len > WS_BACKLOG_MAX;
        if over {
            self.overflow.notify_one();
        }
        !over
    }

    fn sent(&self, len: usize) {
        self.bytes.fetch_sub(len, Ordering::Relaxed);
    }

    async fn overflowed(&self) {
        self.overflow.notified().await
    }
}

/// The heavy per-session streams, which a `streams=shown` client gets only for
/// the sessions it names with `{"show": [ids]}`.
const STREAMS: [&str; 2] = ["chat-event", "pty-output"];

/// The sessions a `streams=shown` socket shows, set by its own messages, so it
/// lives and dies with that socket.
#[derive(Default)]
struct Shown(std::sync::Mutex<std::collections::HashSet<String>>);

impl Shown {
    fn wants(&self, payload: &str) -> bool {
        #[derive(serde::Deserialize)]
        struct Of<'a> {
            #[serde(borrow)]
            id: std::borrow::Cow<'a, str>,
        }
        let Ok(of) = serde_json::from_str::<Of>(payload) else {
            return false;
        };
        self.0.lock().is_ok_and(|ids| ids.contains(of.id.as_ref()))
    }

    /// Replaces the set; returns the reply confirming it.
    fn set(&self, ids: Vec<String>) -> String {
        let reply = bridged("shown", &json!({ "ids": ids }).to_string());
        if let Ok(mut set) = self.0.lock() {
            *set = ids.into_iter().collect();
        }
        reply
    }
}

/// The `{"event", "payload"}` message for an event whose payload is already JSON.
fn bridged(name: &str, payload: &str) -> String {
    let payload = if payload.is_empty() { "null" } else { payload };
    format!(r#"{{"event":"{name}","payload":{payload}}}"#)
}

async fn bridge(
    socket: WebSocket,
    app: AppHandle,
    client_id: Option<String>,
    streams: Option<Shown>,
) {
    let (mut sender, mut receiver) = socket.split();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let backlog = Arc::new(Backlog::default());
    let shown = streams.map(Arc::new);

    let mut listener_ids = Vec::new();
    for name in BRIDGED_EVENTS {
        let (tx, backlog) = (tx.clone(), backlog.clone());
        let filter = shown.clone().filter(|_| STREAMS.contains(&name));
        let id = app.listen(name, move |event| {
            if filter.as_ref().is_some_and(|f| !f.wants(event.payload())) {
                return;
            }
            let msg = bridged(name, event.payload());
            if backlog.admit(msg.len()) {
                let _ = tx.send(msg);
            }
        });
        listener_ids.push(id);
    }

    let links = app.state::<Links>();
    let viewer = {
        let (tx, backlog) = (tx.clone(), backlog.clone());
        links.join(Box::new(move |name, payload| {
            let msg = bridged(name, &payload.to_string());
            if backlog.admit(msg.len()) {
                let _ = tx.send(msg);
            }
        }))
    };

    loop {
        tokio::select! {
            outgoing = rx.recv() => {
                let Some(msg) = outgoing else { break };
                let len = msg.len();
                // Raced, since a stalled peer never finishes the send.
                tokio::select! {
                    sent = sender.send(Message::Text(msg.into())) => {
                        if sent.is_err() {
                            break;
                        }
                        backlog.sent(len);
                    }
                    _ = backlog.overflowed() => {
                        eprintln!("[mandor] remote client fell {WS_BACKLOG_MAX} bytes behind; dropping it");
                        break;
                    }
                }
            }
            incoming = receiver.next() => {
                // Commands go over /api/invoke, except terminal input: one
                // ordered socket instead of an HTTP request per keystroke.
                // Anything else (a plain ping) just proves the connection is
                // alive; a close or error ends the bridge.
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if let Some(reply) = client_message(&app, shown.as_deref(), viewer, &text) {
                            if backlog.admit(reply.len()) {
                                let _ = tx.send(reply);
                            }
                        }
                    }
                    Some(Ok(_)) => {}
                    _ => break,
                }
            }
        }
    }

    for id in listener_ids {
        app.unlisten(id);
    }
    links.leave(&app, viewer);
    if let Some(client_id) = client_id {
        pty::client_disconnected(app.state::<PtyState>(), &client_id);
        app.state::<crate::client_api::Viewing>().forget(&client_id);
    }
}

/// What a client wants to hear from other machines.
#[derive(Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct MachineWatch {
    #[serde(default)]
    watch: std::collections::HashSet<String>,
    #[serde(default)]
    show: Vec<SessionOnMachine>,
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct SessionOnMachine {
    machine: String,
    session: String,
}

/// A client's message: `{"input": {"id", "data", "machine"?}}` for a terminal,
/// `{"show": [ids]}` on a `streams=shown` socket, or `{"machines": {"watch",
/// "show"}}` for other machines. The last two get a reply.
fn client_message(
    app: &AppHandle,
    shown: Option<&Shown>,
    viewer: u64,
    text: &str,
) -> Option<String> {
    let msg = serde_json::from_str::<Value>(text).ok()?;
    if let Some(input) = msg.get("input") {
        if let (Some(id), Some(data)) = (opt_str(input, "id"), opt_str(input, "data")) {
            let _ = match opt_str(input, "machine") {
                Some(m) => crate::machine_link::machine_input(app.state::<Links>(), m, id, data),
                None => pty::write_pty(app.state::<PtyState>(), id, data),
            };
        }
        return None;
    }
    if let Some(wanted) = msg.get("machines") {
        let wanted: MachineWatch = serde_json::from_value(wanted.clone()).ok()?;
        let reply = bridged("machines", &json!(wanted).to_string());
        let show = wanted.show.into_iter().map(|s| (s.machine, s.session));
        app.state::<Links>()
            .watch(app, viewer, wanted.watch, show.collect());
        return Some(reply);
    }
    let ids = msg.get("show")?.as_array()?;
    let ids = ids
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    Some(shown?.set(ids))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn scratch(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("mandor-upload-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_folder_is_made_and_looked_into() {
        let dir = scratch("folders");
        std::fs::create_dir_all(&dir).unwrap();
        let at = dir.to_string_lossy().into_owned();
        let made = create_dir(&at, " notes ").unwrap();
        assert!(made.ends_with("/notes"));
        assert!(create_dir(&at, "notes").is_err(), "it is there already");
        for bad in ["", " ", "..", "a/b"] {
            assert!(create_dir(&at, bad).is_err(), "{bad:?}");
        }
        std::fs::write(dir.join("Ding.MP3"), "").unwrap();
        std::fs::write(dir.join("other.txt"), "").unwrap();
        let sounds = browse_dir(Some(at.clone()), Some(vec!["mp3".into()]));
        assert_eq!(sounds["files"].as_array().unwrap().len(), 1);
        assert_eq!(sounds["files"][0]["name"], "Ding.MP3");
        let seen = browse_dir(Some(at.clone()), None);
        assert_eq!(seen["files"], json!([]));
        assert_eq!(seen["entries"][0]["name"], "notes");
        assert_eq!(seen["missing"], false);
        assert_eq!(browse_dir(Some(at + "/zz"), None)["missing"], true);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_tilde_is_the_home_folder() {
        let from = |p: &str| from_home(p, PathBuf::from("/h"));
        assert_eq!(from("~"), PathBuf::from("/h"));
        assert_eq!(from("~/code"), PathBuf::from("/h/code"));
        assert_eq!(from("/a/~"), PathBuf::from("/a/~"));
        assert_eq!(from("~other/x"), PathBuf::from("~other/x"));
    }

    #[test]
    fn bridged_events_match_a_reserialized_envelope() {
        let payloads = [
            r#"{"id":"s1","events":[{"type":"stream_event","text":"a \"q\" é \n"}]}"#,
            r#"{"profileId":"","value":{"rev":3,"sessions":[]}}"#,
            r#""plain""#,
            "null",
            "",
        ];
        for payload in payloads {
            let reparsed: Value = serde_json::from_str(payload).unwrap_or(Value::Null);
            let msg: Value = serde_json::from_str(&bridged("chat-event", payload)).unwrap();
            assert_eq!(msg, json!({ "event": "chat-event", "payload": reparsed }));
        }
    }

    #[test]
    fn a_shown_socket_gets_streams_only_for_the_sessions_it_named() {
        let shown = Shown::default();
        let chat = r#"{"id":"s1","events":[{"type":"assistant"}]}"#;
        let pty = r#"{"b64":"aGk=","id":"s2"}"#;
        assert!(!shown.wants(chat), "nothing is shown until the client says");

        let reply: Value = serde_json::from_str(&shown.set(vec!["s1".into()])).unwrap();
        assert_eq!(
            reply,
            json!({ "event": "shown", "payload": { "ids": ["s1"] } })
        );
        assert!(shown.wants(chat));
        assert!(!shown.wants(pty));

        shown.set(vec!["s2".into(), "s3".into()]);
        assert!(!shown.wants(chat), "a new list replaces the last one");
        assert!(shown.wants(pty), "the id is found wherever it sits");

        shown.set(vec![]);
        assert!(!shown.wants(pty));
        assert!(!shown.wants("not json"));
        assert!(!shown.wants(r#"{"events":[]}"#), "no id, not sent");
    }

    #[test]
    fn an_escaped_id_still_matches() {
        let shown = Shown::default();
        shown.set(vec!["s2".into()]);
        assert!(shown.wants(r#"{"id":"s\u0032"}"#));
    }

    #[test]
    fn a_client_too_far_behind_is_flagged_once_over_the_cap() {
        let backlog = Backlog::default();
        assert!(backlog.admit(WS_BACKLOG_MAX - 10));
        backlog.sent(WS_BACKLOG_MAX - 10);
        assert!(backlog.admit(WS_BACKLOG_MAX), "sent bytes no longer count");
        assert!(!backlog.admit(1));

        let flagged = tauri::async_runtime::block_on(async {
            tokio::time::timeout(Duration::from_secs(1), backlog.overflowed()).await
        });
        assert!(
            flagged.is_ok(),
            "the overflow is not lost before anyone waits"
        );
    }

    #[test]
    fn the_token_comes_from_a_header_the_cookie_or_the_url() {
        use axum::http::{header, HeaderMap, HeaderValue};
        let name = token_cookie_name(7420);
        let auth = |pairs: &[(header::HeaderName, &str)], query: &str| {
            let mut h = HeaderMap::new();
            for (k, v) in pairs {
                h.append(k.clone(), HeaderValue::from_str(v).unwrap());
            }
            token_auth("s3cret", &name, &h, query)
        };
        assert_eq!(auth(&[], ""), TokenAuth::Refused);
        assert_eq!(auth(&[], "token=s3cret"), TokenAuth::Query);
        assert_eq!(auth(&[], "token=wrong"), TokenAuth::Refused);
        assert_eq!(
            auth(&[(header::AUTHORIZATION, "Bearer s3cret")], ""),
            TokenAuth::Carried
        );
        assert_eq!(
            auth(&[(header::AUTHORIZATION, "Bearer nope")], ""),
            TokenAuth::Refused
        );
        let good = format!("a=1; {name}={}", token_cookie_value("s3cret"));
        assert_eq!(auth(&[(header::COOKIE, &good)], ""), TokenAuth::Carried);
        // Another port's Mandor on the same host has its own cookie.
        let other = format!(
            "{}={}",
            token_cookie_name(7421),
            token_cookie_value("s3cret")
        );
        assert_eq!(auth(&[(header::COOKIE, &other)], ""), TokenAuth::Refused);
        let raw = format!("{name}=s3cret");
        assert_eq!(auth(&[(header::COOKIE, &raw)], ""), TokenAuth::Refused);
    }

    #[test]
    fn only_install_assets_skip_the_token() {
        assert!(is_install_asset("/manifest.webmanifest"));
        assert!(is_install_asset("/sw.js"));
        assert!(is_install_asset("/icons/icon-192.png"));
        assert!(is_install_asset("/old/sw.js"));
        assert!(!is_install_asset("/old/"));
        assert!(!is_install_asset("/old/app.js"));
        assert!(!is_install_asset("/"));
        assert!(!is_install_asset("/index.html"));
        assert!(!is_install_asset("/api/invoke/write_pty"));
        assert!(!is_install_asset("/ws"));
        assert!(!is_install_asset("/icons/../api/invoke/write_pty"));
    }

    #[test]
    fn sanitize_strips_directories_and_unsafe_chars() {
        assert_eq!(sanitize_upload_name("report.xlsx"), "report.xlsx");
        assert_eq!(sanitize_upload_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_upload_name("C:\\Users\\me\\a b.png"), "a_b.png");
        assert_eq!(sanitize_upload_name("my file (1).png"), "my_file__1_.png");
        assert_eq!(sanitize_upload_name(".bashrc"), "bashrc");
        assert_eq!(sanitize_upload_name("..."), "file");
        assert_eq!(sanitize_upload_name(""), "file");
        assert_eq!(sanitize_upload_name("dir/"), "file");
        assert_eq!(sanitize_upload_name("é.txt"), "_.txt");
        assert_eq!(sanitize_upload_name(&"a".repeat(300)).len(), 100);
    }

    #[test]
    fn save_never_overwrites_and_is_owner_only() {
        let dir = scratch("save");
        let a = save_upload(&dir, "x.txt", b"one").unwrap();
        let b = save_upload(&dir, "x.txt", b"two").unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        assert_eq!(std::fs::read(&b).unwrap(), b"two");
        assert!(a.starts_with(&dir) && a.is_absolute());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&a), 0o600);
            assert_eq!(mode(&dir), 0o700);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn purge_removes_only_expired_files() {
        let dir = scratch("purge");
        let old = save_upload(&dir, "old.txt", b"x").unwrap();
        let fresh = save_upload(&dir, "fresh.txt", b"x").unwrap();
        let fifteen_days = Duration::from_secs(15 * 24 * 60 * 60);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(SystemTime::now() - fifteen_days)
            .unwrap();
        purge_old_uploads(&dir, UPLOAD_RETENTION);
        assert!(!old.exists());
        assert!(fresh.exists());
        purge_old_uploads(&dir.join("missing"), UPLOAD_RETENTION);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn post_upload(port: u16, query: &str, len: usize, body: &[u8]) -> String {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            s,
            "POST /api/upload{query} HTTP/1.1\r\nHost: x\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let _ = s.write_all(body);
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    #[tokio::test]
    async fn endpoint_saves_and_enforces_size_cap() {
        let cache = scratch("endpoint");
        std::env::set_var("XDG_CACHE_HOME", &cache);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let router = Router::new().route("/api/upload", upload_route());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let (ok, empty, big) = tokio::task::spawn_blocking(move || {
            let ok = post_upload(port, "?name=..%2Fa%20b.txt", 5, b"hello");
            let empty = post_upload(port, "?name=e.txt", 0, b"");
            let big = post_upload(
                port,
                "?name=big.bin",
                MAX_UPLOAD_BYTES + 1,
                &vec![0u8; MAX_UPLOAD_BYTES + 1],
            );
            (ok, empty, big)
        })
        .await
        .unwrap();

        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        let saved = std::fs::read_dir(cache.join("mandor").join("uploads"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        assert!(saved.file_name().to_string_lossy().ends_with("-a_b.txt"));
        assert_eq!(std::fs::read(saved.path()).unwrap(), b"hello");
        assert!(ok.contains(&*saved.path().to_string_lossy()), "{ok}");
        assert!(empty.starts_with("HTTP/1.1 400"), "{empty}");
        assert!(big.starts_with("HTTP/1.1 413"), "{big}");
        let _ = std::fs::remove_dir_all(&cache);
    }

    fn get_asset(port: u16, extra_headers: &str) -> Vec<u8> {
        let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            c,
            "GET /app.js HTTP/1.1\r\nHost: x\r\n{extra_headers}Connection: close\r\n\r\n"
        )
        .unwrap();
        let mut out = Vec::new();
        c.read_to_end(&mut out).unwrap();
        out
    }

    #[test]
    fn etag_matching() {
        let etag = asset_etag(&[0xab; 32]);
        assert_eq!(etag, format!("\"{}\"", "ab".repeat(16)));
        let with = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::IF_NONE_MATCH, v.parse().unwrap());
            h
        };
        assert!(etag_matches(&with(&etag), &etag));
        assert!(etag_matches(&with(&format!("\"x\", {etag}")), &etag));
        assert!(etag_matches(&with("*"), &etag));
        assert!(!etag_matches(&with("\"other\""), &etag));
        assert!(!etag_matches(&HeaderMap::new(), &etag));
    }

    #[test]
    fn a_machine_watch_may_leave_parts_out() {
        let parse = |v: Value| serde_json::from_value::<MachineWatch>(v).ok();
        assert_eq!(parse(json!({})), Some(MachineWatch::default()));
        let full = parse(json!({
            "watch": ["m1", "m1"],
            "show": [{ "machine": "m1", "session": "s1" }],
        }))
        .unwrap();
        assert_eq!(full.watch.len(), 1);
        assert_eq!(full.show[0].session, "s1");
        assert_eq!(parse(json!({ "watch": "m1" })), None);
    }

    #[tokio::test]
    async fn assets_compress_and_revalidate() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let router = Router::new()
            .fallback(get(asset_handler).layer(tower_http::compression::CompressionLayer::new()));
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let (plain, gzip, cached) = tokio::task::spawn_blocking(move || {
            let plain = String::from_utf8_lossy(&get_asset(port, "")).into_owned();
            let etag = plain
                .lines()
                .find_map(|l| l.strip_prefix("etag: "))
                .unwrap()
                .to_string();
            let gzip = get_asset(port, "Accept-Encoding: gzip\r\n");
            let cached = get_asset(port, &format!("If-None-Match: {etag}\r\n"));
            (plain, gzip, String::from_utf8_lossy(&cached).into_owned())
        })
        .await
        .unwrap();

        assert!(plain.starts_with("HTTP/1.1 200"), "{plain}");
        assert!(plain.contains("cache-control: no-cache"), "{plain}");
        let full = UiAssets::get("app.js").unwrap().data.len();
        let gz_head = String::from_utf8_lossy(&gzip[..gzip.len().min(400)]).into_owned();
        assert!(gz_head.contains("content-encoding: gzip"), "{gz_head}");
        assert!(gzip.len() < full / 2, "gzip {} vs {full}", gzip.len());
        assert!(cached.starts_with("HTTP/1.1 304"), "{cached}");
    }
}
