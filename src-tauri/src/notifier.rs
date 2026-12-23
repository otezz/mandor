//! Desktop notifications and phone pushes, sent by the backend so they arrive
//! whether or not a Mandor window is open. A window only reports whether the
//! user is looking at it (`set_foreground`); while they are, nothing is sent,
//! unless the user asked for phone pushes regardless.

use std::collections::HashMap;
use std::sync::Mutex;

use tauri::{AppHandle, Manager};

use crate::session_tools::{record_flag, Settings};

/// Whether each desktop window, by label, has the user's attention.
#[derive(Default)]
pub struct Foreground(Mutex<HashMap<String, bool>>);

/// The desktop window that owns a profile's sessions.
pub fn window_label(profile: Option<&str>) -> String {
    match profile {
        Some(p) => format!("profile-{p}"),
        None => "main".into(),
    }
}

#[tauri::command]
pub fn set_foreground(window: tauri::Window, state: tauri::State<Foreground>, foreground: bool) {
    if let Ok(mut map) = state.0.lock() {
        map.insert(window.label().to_string(), foreground);
    }
}

/// The user is looking at the window that shows this profile's sessions, or at
/// a client that says so.
fn looking(app: &AppHandle, profile: Option<&str>) -> bool {
    let clients = app.state::<crate::client_api::Viewing>();
    if clients.focused(std::time::Instant::now()) {
        return true;
    }
    let label = window_label(profile);
    app.get_webview_window(&label).is_some()
        && app
            .state::<Foreground>()
            .0
            .lock()
            .is_ok_and(|m| m.get(&label) == Some(&true))
}

/// What a notification is about, so a device can file each kind apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Question,
    Approval,
    Done,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Question => "question",
            Kind::Approval => "approval",
            Kind::Done => "done",
        }
    }
}

/// Notify on the desktop (when `desktop`) and push to subscribed devices,
/// unless the user is looking at the profile's window. With `pushWhileFocused`
/// on, devices get the push even then.
pub fn send(
    app: &AppHandle,
    profile: Option<&str>,
    desktop: bool,
    title: String,
    body: String,
    session_id: Option<String>,
    kind: Kind,
) {
    let looking = looking(app, profile);
    if looking && !settings(app, profile).push_while_focused {
        return;
    }
    if desktop && !looking {
        let (t, b) = (title.clone(), body.clone());
        tauri::async_runtime::spawn_blocking(move || {
            if let Err(e) = crate::show_notification(&t, &b) {
                eprintln!("[mandor] notification: {e}");
            }
        });
    }
    tauri::async_runtime::spawn(async move {
        let _ = crate::push::push_notify(title, body, session_id, kind).await;
    });
}

fn settings(app: &AppHandle, profile: Option<&str>) -> Settings {
    Settings::from_store(&crate::store::read(&app.state(), profile.unwrap_or("")))
}

/// A session asked the user something: a permission, a question, its bell.
pub fn session_asked(app: &AppHandle, id: &str, profile: Option<String>, body: String) {
    session_notify(app, id, profile, body, Kind::Question);
}

/// A chat session finished its turn; sent only with `notifyTurnDone` on.
pub fn session_done(app: &AppHandle, id: &str, profile: Option<String>, body: String) {
    session_notify(app, id, profile, body, Kind::Done);
}

fn session_notify(app: &AppHandle, id: &str, profile: Option<String>, body: String, kind: Kind) {
    let (app, id) = (app.clone(), id.to_string());
    tauri::async_runtime::spawn_blocking(move || {
        let profile = profile.as_deref();
        let settings = settings(&app, profile);
        if kind == Kind::Done && !settings.notify_turn_done {
            return;
        }
        let (_, entries) = crate::mcp::gather(&app, profile);
        let entry = entries.iter().find(|e| e.id == id);
        if entry.is_some_and(|e| record_flag(e, "muted")) {
            return;
        }
        let name = entry.map_or_else(|| "Claude".to_string(), |e| e.name.clone());
        send(
            &app,
            profile,
            settings.notifications,
            name,
            body,
            Some(id),
            kind,
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_profile_has_its_own_window() {
        assert_eq!(window_label(None), "main");
        assert_eq!(window_label(Some("p1")), "profile-p1");
    }

    #[test]
    fn kinds_name_themselves_for_devices() {
        let kinds = [Kind::Question, Kind::Approval, Kind::Done].map(Kind::as_str);
        assert_eq!(kinds, ["question", "approval", "done"]);
    }
}
