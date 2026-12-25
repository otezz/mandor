//! Desktop notifications and phone pushes, sent by the backend so they arrive
//! whether or not a client is open. A client only reports whether the user is at
//! it (`set_viewing`); while they are, nothing is sent, unless the user asked for
//! phone pushes regardless.

use crate::app::App;

use crate::session_tools::{record_flag, Settings};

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
        let (t, b) = (title.clone(), body.clone());
        crate::task::spawn_blocking(move || {
            if let Err(e) = show_notification(&t, &b) {
                eprintln!("[mandor] notification: {e}");
            }
        });
    }
    crate::task::spawn(async move {
        let _ = crate::push::push_notify(title, body, session_id, kind).await;
    });
}

/// Send a desktop notification via notify-rust (the same path `notify-send`
/// uses).
fn show_notification(title: &str, body: &str) -> Result<(), String> {
    // App name is deliberately NOT "Mandor": GNOME resolves that to the running
    // Mandor.desktop and then suppresses its banners (shows them only in the
    // tray). A name with no matching .desktop is treated as a generic
    // notification and always banners; the icon still ties it to Mandor.
    let handle = notify_rust::Notification::new()
        .summary(title)
        .body(body)
        .icon("mandor")
        .appname("Mandor Sessions")
        .show()
        .map_err(|e| e.to_string())?;
    // GNOME Shell maps the sender to Mandor.desktop by PID, then destroys the
    // notification the moment the sender's D-Bus connection goes away. The
    // handle owns that connection, so keep it until the notification closes.
    #[cfg(all(unix, not(target_os = "macos")))]
    std::thread::spawn(move || handle.wait_for_action(|_| {}));
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    let _ = handle;
    Ok(())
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
}
