//! Desktop notifications and phone pushes, sent by the backend so they arrive
//! whether or not a client is open. A client only reports whether the user is at
//! it (`set_viewing`); while they are, nothing is sent, unless the user asked for
//! phone pushes regardless.
//!
//! Pushes that a session finished wait a minute in the `outbox`, and so do those
//! that a push service refused, until it takes them again.

use std::time::Duration;

use crate::app::App;
use crate::outbox::{ahead, together, About, Message, Outbox};
use crate::push::{Pushes, LONGEST_PAUSE};
use crate::runtime::Status;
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

/// Between two that were refused before, so that they don't get refused again.
const APART: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 1000 });
/// A computer that slept is late for what was due, but not more than this.
const LONGEST_SLEEP: Duration = Duration::from_secs(300);

/// Notify on the desktop (when `desktop`) and push to subscribed devices,
/// unless the user is looking at the profile's window. With `pushWhileFocused`
/// on, devices get the push even then.
pub fn send(
    app: &App,
    profile: Option<&str>,
    desktop: bool,
    title: String,
    body: String,
    about: About,
    kind: Kind,
) {
    let looking = looking(app);
    if looking && !settings(app, profile).push_while_focused {
        return;
    }
    if desktop && !looking {
        show(
            title.clone(),
            body.clone(),
            about.session().map(str::to_owned),
        );
    }
    let message = Message {
        kind,
        about,
        profile: profile.map(str::to_owned),
        title,
        body,
        at: app.state::<Pushes>().now(),
    };
    let outbox = app.state::<Outbox>();
    if kind == Kind::Done {
        outbox.hold(message);
        return look_later(app);
    }
    outbox.replaced(&message.about);
    let app = app.clone();
    crate::task::spawn_blocking(move || push(&app, &message, None));
}

fn show(title: String, body: String, session_id: Option<String>) {
    crate::task::spawn_blocking(move || {
        if let Err(e) = show_notification(&title, &body, session_id) {
            eprintln!("[mandor] notification: {e}");
        }
    });
}

/// Sends it to the devices now, and keeps it for those whose service refuses. Blocks on the
/// network.
fn push(app: &App, message: &Message, only: Option<&[String]>) {
    let sent = app.state::<Pushes>().send(&message.payload(), only);
    let report = match sent {
        Ok(report) => report,
        Err(e) => return eprintln!("[mandor] push: {e}"),
    };
    if report.refused.is_empty() {
        return;
    }
    if message.kind != Kind::Done {
        app.state::<Outbox>().keep(message, report.refused);
        look_later(app);
    }
    app.emit("push-changed", ());
    if !settings(app, None).notifications {
        return;
    }
    for (service, pause) in report.tell {
        let words = format!(
            "{service} takes no more notifications for about {}. \
             Questions that are still open then are sent after that.",
            about_long(pause)
        );
        show("Phone notifications are paused".into(), words, None);
    }
}

fn about_long(time: Duration) -> String {
    let minutes = time.as_secs().div_ceil(60);
    match minutes {
        0..=89 => format!("{minutes} minutes"),
        _ => format!("{} hours", (minutes + 30) / 60),
    }
}

/// Has `look` called when the next one in the outbox is due.
fn look_later(app: &App) {
    let Some(at) = app.state::<Outbox>().wake_at() else {
        return;
    };
    let app = app.clone();
    crate::task::spawn(async move {
        loop {
            let now = app.state::<Pushes>().now();
            if !ahead(at, now, LONGEST_PAUSE) {
                break;
            }
            let left = Duration::from_millis(at - now);
            tokio::time::sleep(left.min(LONGEST_SLEEP)).await;
        }
        if app.state::<Outbox>().woke(at) {
            crate::task::spawn_blocking(move || look(&app));
        }
    });
}

/// Sends what is due from the outbox. Blocks on the network.
fn look(app: &App) {
    let (pushes, outbox) = (app.state::<Pushes>(), app.state::<Outbox>());
    let finished = outbox.take_finished(pushes.now());
    let finished = finished.into_iter().filter_map(|m| still_due(app, m));
    if let Some(message) = together(finished.collect()) {
        push(app, &message, None);
    }
    let Some(kept) = outbox.resend() else {
        return look_later(app);
    };
    // Those that finish meanwhile don't wait for the kept ones.
    look_later(app);
    while let Some((message, to)) = kept.take_kept(pushes.now()) {
        if let Some(message) = still_due(app, message) {
            push(app, &message, Some(&to));
            std::thread::sleep(APART);
        }
    }
    drop(kept);
    look_later(app);
}

/// The message as it is to be sent now, if it still matters.
fn still_due(app: &App, mut message: Message) -> Option<Message> {
    let profile = message.profile.as_deref();
    let settings = settings(app, profile);
    if looking(app) && !settings.push_while_focused {
        return None;
    }
    let id = match &message.about {
        About::Approval(id) => {
            return crate::session_tools::is_pending(app.state(), *id).then_some(message)
        }
        About::Session(id) | About::News(id) => id,
    };
    let (_, entries) = crate::mcp::gather(app, profile);
    let entry = entries.iter().find(|e| e.id == *id)?;
    let live = || entry.live.as_ref()?.lock().ok();
    let due = match (&message.about, message.kind) {
        (_, Kind::Done) => settings.notify_turn_done && entry.status != Status::Working.as_str(),
        (About::News(_), _) => true,
        _ => live().is_some_and(|mut rt| rt.unanswered()),
    };
    if !due || record_flag(entry, "muted") {
        return None;
    }
    message.title.clone_from(&entry.name);
    Some(message)
}

/// The user may be at a client again, which shows what finished.
pub fn came_back(app: &App) {
    if !app.state::<Outbox>().holds_any() || !looking(app) {
        return;
    }
    let seen = |m: &Message| !settings(app, m.profile.as_deref()).push_while_focused;
    app.state::<Outbox>().drop_held(seen);
}

/// A device isn't to be notified any more.
pub fn forget_device(app: &App, endpoint: &str) -> Result<(), String> {
    app.state::<Pushes>().unsubscribe(endpoint)?;
    app.state::<Outbox>().forget_device(endpoint);
    app.emit("push-changed", ());
    Ok(())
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
    let about = About::Session(id.to_owned());
    session_notify(app, about, profile, body, Kind::Question);
}

/// Something happened to a session that the user should look at, though it asks nothing.
pub fn session_news(app: &App, id: &str, profile: Option<String>, body: String) {
    let about = About::News(id.to_owned());
    session_notify(app, about, profile, body, Kind::Question);
}

/// A chat session finished its turn; sent only with `notifyTurnDone` on.
pub fn session_done(app: &App, id: &str, profile: Option<String>, body: String) {
    let about = About::Session(id.to_owned());
    session_notify(app, about, profile, body, Kind::Done);
}

fn session_notify(app: &App, about: About, profile: Option<String>, body: String, kind: Kind) {
    let app = app.clone();
    crate::task::spawn_blocking(move || {
        let profile = profile.as_deref();
        let settings = settings(&app, profile);
        if kind == Kind::Done && !settings.notify_turn_done {
            return;
        }
        let (_, entries) = crate::mcp::gather(&app, profile);
        let entry = entries
            .iter()
            .find(|e| Some(e.id.as_str()) == about.session());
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
            about,
            kind,
        );
    });
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    use serde_json::{json, Value};

    use super::*;
    use crate::push::tests::{device, fake, pushes, read, Fake, T, TAKEN};

    const REFUSED: &str = "429 Too Many Requests\r\nRetry-After: 60";

    /// A Mandor whose one device is at a fake service that gives `answers`.
    fn mandor(name: &str, settings: Value, answers: &[&str]) -> (App, Arc<AtomicU64>, Fake) {
        let (pushes, time) = pushes(name);
        let service = fake(answers);
        let to = device(format!("{}/a", service.base));
        pushes.subscribe(to, None).unwrap();
        let session = |id: &str| json!({ "id": id, "name": id.to_uppercase(), "cwd": "/tmp" });
        let mut settings = settings;
        // No test shows anything on the user's desktop.
        settings["notifications"] = json!(false);
        let store = json!({ "settings": settings, "sessions": [session("a"), session("b"),
            session("c"), session("d"), session("e"), session("f"),
            { "id": "quiet", "cwd": "/tmp", "muted": true }] });
        (App::with(pushes, store), time, service)
    }

    fn message(app: &App, kind: Kind, about: About) -> Message {
        Message {
            kind,
            about,
            profile: None,
            title: "before".into(),
            body: "text".into(),
            at: app.state::<Pushes>().now(),
        }
    }

    fn finished(app: &App, id: &str) {
        let about = About::Session(id.into());
        let message = message(app, Kind::Done, about);
        app.state::<Outbox>().hold(message);
    }

    fn got(service: &Fake) -> Vec<Value> {
        let all = service.got.try_iter();
        all.map(|(_, body)| read(body)).collect()
    }

    fn focus(app: &App, focused: bool) {
        let client = "window".to_owned();
        crate::client_api::set_viewing(app.state(), client, vec![], Some(focused));
        came_back(app);
    }

    #[test]
    fn finished_sessions_go_out_as_one_after_a_minute() {
        let on = json!({ "notifyTurnDone": true });
        let (app, time, service) = mandor("together", on, &[TAKEN]);
        for id in ["a", "b", "quiet", "closed"] {
            finished(&app, id);
        }
        look(&app);
        assert!(got(&service).is_empty());
        time.store(T + 60_000, Ordering::SeqCst);
        look(&app);
        let sent = json!({ "title": "2 sessions finished", "body": "A and B",
            "sessionId": "b", "kind": "done" });
        assert_eq!(got(&service), [sent]);
    }

    #[test]
    fn a_finished_one_isnt_sent_once_the_user_is_back_or_turned_it_off() {
        let on = |always: bool| json!({ "notifyTurnDone": true, "pushWhileFocused": always });
        for (name, settings, back, sent) in [
            ("back", on(false), true, 0),
            ("always", on(true), true, 1),
            ("away", on(false), false, 1),
            ("off", json!({}), false, 0),
        ] {
            let (app, time, service) = mandor(name, settings, &[TAKEN]);
            finished(&app, "a");
            focus(&app, back);
            // A look at it is enough.
            focus(&app, false);
            time.store(T + 60_000, Ordering::SeqCst);
            look(&app);
            assert_eq!(got(&service).len(), sent, "{name}");
        }
    }

    #[test]
    fn a_refused_one_is_sent_after_the_pause_while_it_still_matters() {
        let (app, time, service) = mandor("kept", json!({}), &[REFUSED, TAKEN, TAKEN]);
        let news = |id: &str| message(&app, Kind::Question, About::News(id.into()));
        push(&app, &news("a"), None);
        push(&app, &news("b"), None);
        push(&app, &news("quiet"), None);
        // Nobody asked for this approval, so it counts as answered.
        push(
            &app,
            &message(&app, Kind::Approval, About::Approval(1)),
            None,
        );
        // Nor does this session wait for an answer any more.
        let answered = About::Session("gone".into());
        push(&app, &message(&app, Kind::Question, answered), None);
        finished(&app, "a");
        app.state::<Outbox>().works_again("a");
        assert_eq!(got(&service).len(), 1, "only the first was tried");
        look(&app);
        assert!(got(&service).is_empty());
        time.store(T + 60_000, Ordering::SeqCst);
        look(&app);
        let titles: Vec<_> = got(&service).iter().map(|m| m["title"].clone()).collect();
        assert_eq!(titles, ["B"]);
    }

    #[test]
    fn a_new_refusal_keeps_the_rest() {
        let answers = [REFUSED, REFUSED, TAKEN, TAKEN];
        let (app, time, service) = mandor("again", json!({}), &answers);
        for id in ["a", "b"] {
            push(
                &app,
                &message(&app, Kind::Question, About::News(id.into())),
                None,
            );
        }
        for (after, sent) in [(60_000, 1), (120_000, 2)] {
            got(&service);
            time.store(T + after, Ordering::SeqCst);
            look(&app);
            assert_eq!(got(&service).len(), sent);
        }
    }

    #[test]
    fn kept_ones_go_out_apart_and_hold_up_no_finished_one() {
        let mut answers = vec!["429 Too Many Requests\r\nRetry-After: 1"];
        answers.resize(7, TAKEN);
        let on = json!({ "notifyTurnDone": true });
        let (app, time, service) = mandor("apart", on, &answers);
        let done = About::Session("f".into());
        // Due 300 ms after the pause is over.
        let done = Message {
            at: T - 60_000 + 1300,
            ..message(&app, Kind::Done, done)
        };
        app.state::<Outbox>().hold(done);
        for (i, id) in (0..).zip(["a", "b", "c", "d", "e"]) {
            time.store(T + i, Ordering::SeqCst);
            push(
                &app,
                &message(&app, Kind::Question, About::News(id.into())),
                None,
            );
        }
        assert_eq!(got(&service).len(), 1, "the one that was refused");

        time.store(T + 1000, Ordering::SeqCst);
        let mut all = Vec::new();
        while all.len() < 6 {
            let (_, body) = service.got.recv_timeout(Duration::from_secs(10)).unwrap();
            all.push((read(body)["title"].clone(), std::time::Instant::now()));
            time.store(T + 1300, Ordering::SeqCst);
        }
        let finished = all.iter().position(|(title, _)| title == "F").unwrap();
        assert!(finished < 5, "it waited for all that were kept");
        all.remove(finished);
        let titles: Vec<_> = all.iter().map(|(title, _)| title.clone()).collect();
        assert_eq!(titles, ["E", "D", "C", "B", "A"]);
        for two in all.windows(2) {
            let gap = two[1].1 - two[0].1;
            assert!(gap > APART / 2, "only {gap:?} apart");
        }
    }

    #[test]
    fn a_removed_device_gets_nothing_more() {
        let (app, time, service) = mandor("removed", json!({}), &[REFUSED, TAKEN]);
        push(
            &app,
            &message(&app, Kind::Question, About::News("a".into())),
            None,
        );
        forget_device(&app, &format!("{}/a", service.base)).unwrap();
        time.store(T + 60_000, Ordering::SeqCst);
        assert_eq!(
            app.state::<Outbox>()
                .resend()
                .unwrap()
                .take_kept(T + 60_000),
            None
        );
    }

    #[test]
    fn a_pause_is_told_in_round_numbers() {
        let told = |minutes: u64| about_long(Duration::from_secs(minutes * 60));
        assert_eq!(told(5), "5 minutes");
        assert_eq!(told(90), "2 hours");
        assert_eq!(told(5 * 60 + 10), "5 hours");
    }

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
