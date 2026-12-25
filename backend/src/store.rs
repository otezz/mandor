//! Shared app state (sessions, groups, settings, ...) owned by the backend so
//! every connected client — the local desktop webview *and* any remote browser
//! attached via the web server (see `webserver.rs`) — sees the same data.
//!
//! Before this module the sidebar's sessions/groups/settings lived only in the
//! webview's own `localStorage`, which is why a remote browser could never share
//! them: it's a different browser origin with its own storage bucket entirely.
//! Moving the source of truth here means "the same session, viewed
//! independently" is real, not cosmetic.
//!
//! Each profile (see `pty::profile_dir`) gets its own store file, mirroring the
//! pre-existing per-profile `mandor-term.sidebar.<id>` localStorage
//! partitioning. The store's *contents* are opaque JSON to Rust — whatever blob
//! the frontend wants persisted — so the frontend's evolving session/settings
//! schema doesn't have to be duplicated as Rust structs; this module's job is
//! durability and fan-out, not understanding the shape.
//!
//! Per-client UI state (which session is focused, split-view layout, whether
//! the sidebar is collapsed) deliberately stays OUT of this store and in each
//! client's own localStorage — that's what makes two simultaneous clients have
//! independent views of the same shared sessions.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::app::App;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Default)]
pub struct StoreState {
    cache: Mutex<HashMap<String, Value>>,
}

/// Broadcast to every window/client when any one of them saves, so a remote
/// browser (and any other open window) picks up changes made elsewhere without
/// polling. Desktop windows already have a `listen("store-update", ...)`-style
/// hookup for other events; this follows the same shape.
#[derive(Clone, Serialize)]
struct StoreUpdate {
    #[serde(rename = "profileId")]
    profile_id: String,
    value: Value,
}

pub(crate) fn store_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let data = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Library").join("Application Support"));
    #[cfg(not(target_os = "macos"))]
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
        });
    data.map(|d| d.join("mandor").join("store"))
}

/// "" (the default/main profile) can't be a filename, so it's normalized here.
fn store_key(profile_id: &str) -> String {
    if profile_id.is_empty() {
        "default".to_string()
    } else {
        profile_id.to_string()
    }
}

fn store_file(profile_id: &str) -> Option<PathBuf> {
    store_dir().map(|d| d.join(format!("{}.json", store_key(profile_id))))
}

fn load_from_disk(profile_id: &str) -> Value {
    store_file(profile_id)
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| Value::Object(Default::default()))
}

/// Write via a temp file + rename so a crash mid-write can't leave a corrupt,
/// half-written store — this file is now the single source of truth for the
/// session list, so torn writes are a real risk worth guarding against (unlike
/// localStorage's own backing store, an app crash here has no journal to recover
/// from).
fn save_to_disk(profile_id: &str, value: &Value) {
    if let Some(path) = store_file(profile_id) {
        let _ = save_to_disk_at(&path, value);
    }
}

fn save_to_disk_at(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

pub fn get_store(state: &StoreState, profile_id: Option<String>) -> Value {
    read(&state, &profile_id.unwrap_or_default())
}

/// A profile's store blob ("" = the default profile), cached after first load.
pub fn read(state: &StoreState, profile_id: &str) -> Value {
    let mut cache = state.cache.lock().unwrap();
    if let Some(v) = cache.get(profile_id) {
        return v.clone();
    }
    let v = load_from_disk(profile_id);
    cache.insert(profile_id.to_string(), v.clone());
    v
}

/// A typed, read-only view of the fields the backend needs from a store blob.
/// The frontend owns the shape: unknown fields are kept in `extra`, and an
/// entry that doesn't parse is skipped rather than failing the whole view.
#[derive(Default, Deserialize, Serialize)]
pub struct StoreView {
    #[serde(default, deserialize_with = "lenient_list")]
    pub groups: Vec<GroupRecord>,
    #[serde(default, deserialize_with = "lenient_list")]
    pub sessions: Vec<SessionRecord>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct GroupRecord {
    pub id: String,
    #[serde(default, deserialize_with = "lenient")]
    pub name: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub dir: Option<String>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRecord {
    pub id: String,
    #[serde(default, deserialize_with = "lenient")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub cwd: Option<String>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub kind: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub group_id: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub suspended: Option<bool>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub created_by: Option<String>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

impl StoreView {
    pub fn from_value(v: Value) -> Self {
        serde_json::from_value(v).unwrap_or_default()
    }
}

fn lenient<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Ok(serde_json::from_value(Value::deserialize(d)?).ok())
}

fn lenient_list<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Ok(match Value::deserialize(d)? {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect(),
        _ => Vec::new(),
    })
}

pub(crate) const STALE: &str = "stale store";

fn rev(value: &Value) -> u64 {
    value.get("rev").and_then(Value::as_u64).unwrap_or(0)
}

/// Saves `value` as the next revision, unless the store moved past `base_rev`:
/// a client that missed someone else's save (a phone asleep through it) would
/// otherwise write its old session list back over theirs.
fn next_revision(
    current: &Value,
    mut value: Value,
    base_rev: Option<u64>,
) -> Result<Value, String> {
    if base_rev != Some(rev(current)) {
        return Err(STALE.into());
    }
    let obj = value
        .as_object_mut()
        .ok_or("store value must be an object")?;
    obj.insert("rev".into(), (rev(current) + 1).into());
    Ok(value)
}

pub async fn save_store(
    app: App,
    profile_id: Option<String>,
    value: Value,
    base_rev: Option<u64>,
) -> Result<u64, String> {
    crate::session_tools::blocking(move || {
        save_store_now(&app, app.state(), profile_id, value, base_rev)
    })
    .await
}

/// Blocking body of `save_store`: writes the store file.
fn save_store_now(
    app: &App,
    state: &StoreState,
    profile_id: Option<String>,
    value: Value,
    base_rev: Option<u64>,
) -> Result<u64, String> {
    let key = profile_id.unwrap_or_default();
    let value = {
        let mut cache = state.cache.lock().unwrap();
        let current = cache
            .entry(key.clone())
            .or_insert_with(|| load_from_disk(&key));
        let value = next_revision(current, value, base_rev)?;
        *current = value.clone();
        save_to_disk(&key, &value);
        value
    };
    let saved = rev(&value);
    // Fire-and-forget: the saving client already has this value locally, so a
    // failed/absent listener elsewhere is fine — this is only for OTHER clients.
    app.emit(
        "store-update",
        StoreUpdate {
            profile_id: key,
            value,
        },
    );
    Ok(saved)
}

/// Changes a profile's store on the backend's own behalf (the session tools),
/// saving it as the next revision and telling every client, like a save from
/// one more client. Nothing is saved when `change` fails.
pub fn update<T>(
    app: &App,
    profile_id: &str,
    change: impl FnOnce(&mut StoreView) -> Result<T, String>,
) -> Result<T, String> {
    let state = app.state::<StoreState>();
    let (value, out) = {
        let mut cache = state.cache.lock().map_err(|e| e.to_string())?;
        let current = cache
            .entry(profile_id.to_string())
            .or_insert_with(|| load_from_disk(profile_id));
        let mut view = StoreView::from_value(current.clone());
        let out = change(&mut view)?;
        let value = serde_json::to_value(view).map_err(|e| e.to_string())?;
        let value = next_revision(current, value, Some(rev(current)))?;
        *current = value.clone();
        save_to_disk(profile_id, &value);
        (value, out)
    };
    app.emit(
        "store-update",
        StoreUpdate {
            profile_id: profile_id.to_string(),
            value,
        },
    );
    Ok(out)
}

/// Whether the remote web server (`webserver.rs`) runs at all, and how. This is
/// a property of the running app process, not of any one profile — so unlike
/// the per-profile store above, it lives in its own file and is only ever shown
/// in the main window's Settings. Read once at startup: toggling it requires a
/// restart (a bound listener can't be hot-swapped as cheaply as most settings,
/// and this is rare enough to change that the tradeoff is an easy one).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteConfig {
    pub enabled: bool,
    pub port: u16,
    /// "" = no token required — the loopback bind + your own tunnel (SSH
    /// port-forward, `tailscale serve`) is the trust boundary. Set one for
    /// defense-in-depth if more than one person/device can reach the tunnel.
    pub token: String,
    /// Off (default): bind 127.0.0.1 only — nothing but a tunnel you run
    /// yourself (SSH -L, `tailscale serve`) can ever reach this. On: bind every
    /// interface, so any device on the same LAN/Wi-Fi can connect directly at
    /// this machine's LAN IP, with no tunnel at all. This is a real widening of
    /// who can reach a full read/write control surface for your sessions — to
    /// anything on that network, not just your own devices — so it's a
    /// separate, explicit opt-in rather than folded into "enabled".
    pub bind_lan: bool,
}

impl RemoteConfig {
    pub fn lets_network_in(&self) -> bool {
        self.enabled && self.bind_lan
    }
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 7420,
            token: String::new(),
            bind_lan: false,
        }
    }
}

fn remote_config_file() -> Option<PathBuf> {
    store_dir().map(|d| d.join("remote.json"))
}

pub fn get_remote_config() -> Result<RemoteConfig, String> {
    read_remote_config(&remote_config_file().ok_or("no data directory available")?)
}

/// Never the defaults in place of a file that can't be read: their port may be another Mandor's.
fn read_remote_config(path: &Path) -> Result<RemoteConfig, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(RemoteConfig::default()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    // Without serde's words, which can quote the token.
    serde_json::from_slice(&bytes)
        .map_err(|e| format!("{} is damaged at line {}", path.display(), e.line()))
}

/// The backend that runs on this data folder, as opposed to what else may answer at its port.
#[derive(Serialize, Deserialize)]
pub struct Running {
    pub instance: String,
    pub port: u16,
    /// The one in use. A new one in the settings counts from the next start.
    pub token: String,
}

fn running_file() -> Option<PathBuf> {
    store_dir().map(|d| d.join("running.json"))
}

pub fn set_running(running: &Running) -> Result<(), String> {
    let path = running_file().ok_or("no data directory available")?;
    let bytes = serde_json::to_vec(running).map_err(|e| e.to_string())?;
    write_private(&path, &bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// The last one that ran; it may be gone.
pub fn last_running() -> Option<Running> {
    serde_json::from_slice(&std::fs::read(running_file()?).ok()?).ok()
}

pub fn save_remote_config(config: RemoteConfig) -> Result<(), String> {
    let path = remote_config_file().ok_or("no data directory available")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(&config).map_err(|e| e.to_string())?;
    write_private(&path, &bytes).map_err(|e| e.to_string())
}

/// For the user's eyes alone, as the token is in it.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("json.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&tmp)?.write_all(bytes)?;
    std::fs::rename(&tmp, path)
}

fn is_private(path: &Path) -> bool {
    #[cfg(unix)]
    return std::fs::metadata(path)
        .is_ok_and(|m| std::os::unix::fs::MetadataExt::mode(&m) & 0o077 == 0);
    #[cfg(not(unix))]
    path.is_file()
}

/// How it is reached, with a token made up when there was none.
pub fn ready_remote_config() -> Result<RemoteConfig, String> {
    let mut config = get_remote_config()?;
    let without = config.token.trim().is_empty();
    if without {
        config.token = crate::mcp::new_key();
    }
    if without || !remote_config_file().is_some_and(|p| is_private(&p)) {
        save_remote_config(config.clone())?;
    }
    Ok(config)
}

/// The remote config as clients see it: whether there is a token, never which.
pub fn remote_config_view(config: &RemoteConfig) -> Value {
    serde_json::json!({
        "enabled": config.enabled,
        "port": config.port,
        "bindLan": config.bind_lan,
        "token": !config.token.is_empty(),
    })
}

/// `config` with what `patch` names changed. Refuses what would lock every client out or let a
/// whole network in.
fn patched_remote_config(config: &RemoteConfig, patch: Value) -> Result<RemoteConfig, String> {
    let mut all = serde_json::to_value(config).map_err(|e| e.to_string())?;
    let (Some(all_fields), Value::Object(patch)) = (all.as_object_mut(), patch) else {
        return Err("config must be an object".into());
    };
    let names_token = patch.contains_key("token");
    all_fields.extend(patch);
    let mut new: RemoteConfig =
        serde_json::from_value(all).map_err(|_| "the port must be from 1024 to 65535")?;
    new.token = new.token.trim().to_string();
    if new.port < 1024 {
        return Err("the port must be from 1024 to 65535".into());
    }
    // One set by hand in the file may have others, and stays as it is.
    if names_token && !new.token.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("the token can only have letters and digits".into());
    }
    if new.token.is_empty() {
        return Err("Mandor needs a token".into());
    }
    Ok(new)
}

pub fn patch_remote_config(patch: Value) -> Result<Value, String> {
    let new = patched_remote_config(&get_remote_config()?, patch)?;
    save_remote_config(new.clone())?;
    Ok(remote_config_view(&new))
}

/// The profile registry (`[{ id, name }]`), shared by every window and remote
/// browser so any of them can list and switch profiles. App-wide like the
/// remote config, so it sits in its own file next to the per-profile stores.
/// Dev builds keep their own, matching their separate profile dirs.
fn profiles_file() -> Option<PathBuf> {
    let name = if cfg!(debug_assertions) {
        "profiles-dev.json"
    } else {
        "profiles.json"
    };
    store_dir().map(|d| d.join(name))
}

pub fn get_profiles() -> Value {
    profiles_file()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(Value::is_array)
        .unwrap_or_else(|| Value::Array(Vec::new()))
}

pub fn save_profiles(profiles: Value) -> Result<(), String> {
    if !profiles.is_array() {
        return Err("profiles must be a list".into());
    }
    let path = profiles_file().ok_or("no data directory available")?;
    save_to_disk_at(&path, &profiles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_damaged_remote_config_is_never_the_defaults() {
        let path = std::env::temp_dir().join(format!("mandor-remote-{}", std::process::id()));
        let of = |words: &str| {
            std::fs::write(&path, words).unwrap();
            read_remote_config(&path)
        };
        let only_port = RemoteConfig {
            port: 7431,
            ..RemoteConfig::default()
        };
        assert_eq!(of(r#"{"port":7431}"#), Ok(only_port));
        for bad in ["", "{", r#"{"port":"x"}"#] {
            assert!(of(bad).is_err(), "{bad}");
        }
        let told = of(r#"{"port":"secret"}"#).unwrap_err();
        assert!(!told.contains("secret"), "{told}");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read_remote_config(&path), Ok(RemoteConfig::default()));
    }

    #[test]
    #[cfg(unix)]
    fn the_token_is_written_for_the_user_alone() {
        let path = std::env::temp_dir().join(format!("mandor-remote-{}.json", std::process::id()));
        std::fs::write(&path, "{}").unwrap();
        assert!(!is_private(&path));
        write_private(&path, b"new").unwrap();
        assert!(is_private(&path));
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_client_changes_the_remote_config_without_seeing_the_token() {
        let old = RemoteConfig {
            enabled: true,
            token: "abc123".into(),
            ..RemoteConfig::default()
        };
        let view = remote_config_view(&old);
        assert_eq!(
            view,
            json!({"enabled": true, "port": 7420, "bindLan": false, "token": true})
        );
        let new = patched_remote_config(&old, json!({"port": 8000, "bindLan": true})).unwrap();
        assert_eq!((new.port, new.bind_lan), (8000, true));
        assert_eq!(new.token, "abc123", "kept when it isn't named");
        let own = RemoteConfig {
            token: "by-hand_1".into(),
            ..old.clone()
        };
        let kept = patched_remote_config(&own, json!({"port": 8000})).unwrap();
        assert_eq!(kept.token, "by-hand_1");
        for bad in [
            json!({"port": 80}),
            json!({"port": 70000}),
            json!({"token": "a b&c"}),
            json!({"token": " "}),
            json!([]),
        ] {
            assert!(patched_remote_config(&old, bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn view_reads_known_fields_and_keeps_unknown_ones() {
        let blob = json!({
            "groups": [{"id": "g1", "name": "Backend", "dir": "/tmp/repo", "prefix": "BE"}],
            "sessions": [{
                "id": "s1", "name": "one", "cwd": "/tmp/repo", "kind": "chat",
                "groupId": "g1", "suspended": true, "createdBy": "s0",
                "wantYolo": false, "pr": {"number": 7}
            }],
            "settings": {"theme": "dark"},
            "recentDirs": ["/tmp"]
        });
        let view = StoreView::from_value(blob.clone());
        assert_eq!(view.groups[0].dir.as_deref(), Some("/tmp/repo"));
        let s = &view.sessions[0];
        assert_eq!(s.group_id.as_deref(), Some("g1"));
        assert_eq!(s.suspended, Some(true));
        assert_eq!(s.created_by.as_deref(), Some("s0"));
        assert_eq!(serde_json::to_value(&view).unwrap(), blob);
    }

    #[test]
    fn view_skips_bad_entries_and_tolerates_odd_fields() {
        let view = StoreView::from_value(json!({
            "groups": "not a list",
            "sessions": [
                {"name": "no id"},
                {"id": 5},
                {"id": "ok", "name": null, "suspended": "yes", "groupId": 3}
            ]
        }));
        assert!(view.groups.is_empty());
        assert_eq!(view.sessions.len(), 1);
        let s = &view.sessions[0];
        assert_eq!(s.id, "ok");
        assert_eq!(s.name, None);
        assert_eq!(s.suspended, None);
        assert_eq!(s.group_id, None);
        assert!(StoreView::from_value(json!("garbage")).sessions.is_empty());
        assert!(StoreView::from_value(json!({})).sessions.is_empty());
    }

    #[test]
    fn saves_on_top_of_the_current_revision_only() {
        let first = next_revision(&json!({}), json!({"sessions": []}), Some(0)).unwrap();
        assert_eq!(first["rev"], 1);
        let second = next_revision(&first, json!({"sessions": [1]}), Some(1)).unwrap();
        assert_eq!(second, json!({"sessions": [1], "rev": 2}));
        assert_eq!(
            next_revision(&second, json!({"sessions": []}), Some(1)).unwrap_err(),
            STALE
        );
        assert_eq!(next_revision(&second, json!({}), None).unwrap_err(), STALE);
        assert!(next_revision(&second, json!([]), Some(2)).is_err());
    }
}
