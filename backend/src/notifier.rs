//! Desktop notifications and phone pushes, sent by the backend so they arrive
//! whether or not a client is open. A client only reports whether the user is at
//! it (`set_viewing`); while they are, nothing is sent, unless the user asked for
//! phone pushes regardless.

use crate::app::App;

use crate::session_tools::{record_flag, Settings};

#[cfg(all(unix, not(target_os = "macos")))]
mod bus;

/// The user is at one of the clients, which shows what happens.
fn looking(app: &App) -> bool {
    app.state::<crate::client_api::Viewing>()
        .focused(std::time::Instant::now())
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
    app: &App,
    profile: Option<&str>,
    desktop: bool,
    title: String,
    body: String,
    session_id: Option<String>,
    kind: Kind,
) {
    let looking = looking(app);
    if looking && !settings(app, profile).push_while_focused {
        return;
    }
    if desktop && !looking {
        let (t, b, id) = (title.clone(), body.clone(), session_id.clone());
        crate::task::spawn_blocking(move || {
            if let Err(e) = show_notification(&t, &b, id) {
                eprintln!("[mandor] notification: {e}");
            }
        });
    }
    crate::task::spawn(async move {
        let _ = crate::push::push_notify(title, body, session_id, kind).await;
    });
}

// App name is deliberately NOT "Mandor": GNOME resolves that to the running
// Mandor.desktop and then suppresses its banners (shows them only in the
// tray). A name with no matching .desktop is treated as a generic
// notification and always banners; the icon still ties it to Mandor.
const APP_NAME: &str = "Mandor Sessions";

/// Pressing it opens the window, with the session it is about.
#[cfg(all(unix, not(target_os = "macos")))]
fn show_notification(title: &str, body: &str, session_id: Option<String>) -> Result<(), String> {
    let window = crate::cli::window();
    let shown = bus::show(APP_NAME, title, body, window.is_some()).map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        let (Some(pressed), Some(window)) = (shown.wait(), window) else {
            return;
        };
        let link = session_id.as_deref().map(link);
        if let Err(e) = crate::programs::open_window(&window, link, pressed.token) {
            eprintln!("[mandor] notification: {e}");
        }
    });
    Ok(())
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn show_notification(title: &str, body: &str, _: Option<String>) -> Result<(), String> {
    notify_rust::Notification::new()
        .summary(title)
        .body(body)
        .icon("mandor")
        .appname(APP_NAME)
        .show()
        .map(drop)
        .map_err(|e| e.to_string())
}

/// What the window takes for a session.
#[cfg(all(unix, not(target_os = "macos")))]
fn link(session_id: &str) -> String {
    format!("mandor://session/{session_id}")
}

fn settings(app: &App, profile: Option<&str>) -> Settings {
    Settings::from_store(&crate::store::read(app.state(), profile.unwrap_or("")))
}

/// A session asked the user something: a permission, a question, its bell.
pub fn session_asked(app: &App, id: &str, profile: Option<String>, body: String) {
    session_notify(app, id, profile, body, Kind::Question);
}

/// A chat session finished its turn; sent only with `notifyTurnDone` on.
pub fn session_done(app: &App, id: &str, profile: Option<String>, body: String) {
    session_notify(app, id, profile, body, Kind::Done);
}

fn session_notify(app: &App, id: &str, profile: Option<String>, body: String, kind: Kind) {
    let (app, id) = (app.clone(), id.to_string());
    crate::task::spawn_blocking(move || {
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
    fn kinds_name_themselves_for_devices() {
        let kinds = [Kind::Question, Kind::Approval, Kind::Done].map(Kind::as_str);
        assert_eq!(kinds, ["question", "approval", "done"]);
    }

    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn a_link_names_the_session() {
        assert_eq!(link("5e-1f"), "mandor://session/5e-1f");
    }
}
