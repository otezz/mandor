//! Chat sessions whose work Mandor's own end cut off, by a restart, a crash or a power cut: which
//! ones work is kept on the disk, and what is still there at the next start didn't get to its end.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::App;
use crate::chat::ChatState;
use crate::session_tools::{blocking, Settings};
use crate::store::{tell_again, SessionRecord, StoreView};

/// In a record: the choice for this session, over the setting.
pub const CHOICE: &str = "continueAfterRestart";
/// How often in a row a session goes on by itself.
const MAX_TRIES: u32 = 3;
const GAP: Duration = Duration::from_secs(3);
/// When the computer shuts down, claude may end before Mandor does.
const MAY_BE_OUR_END: Duration = Duration::from_secs(10);
const GO_ON: &str = "Continue where you left off. (Sent by Mandor: a restart cut you off. \
    The last step may be half done, so check before you repeat it. Whatever ran in the background \
    has ended, and what you last asked the user was not answered.)";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Work {
    profile: String,
    /// How often it went on by itself since it last got to an end.
    tries: u32,
    /// It works in this run of Mandor. Without it, another run left it behind.
    #[serde(skip)]
    here: bool,
    /// It goes on by itself soon.
    #[serde(skip)]
    due: bool,
    /// Tells this work from later work of the same session.
    #[serde(skip)]
    number: u64,
}

#[derive(Debug, Default)]
struct Works {
    all: HashMap<String, Work>,
    count: u64,
}

impl Works {
    /// Returns true when that is news.
    fn begin(&mut self, id: &str, profile: &str) -> bool {
        if self.all.get(id).is_some_and(|w| w.here) {
            return false;
        }
        self.count += 1;
        let work = self.all.entry(id.to_owned()).or_default();
        work.profile = profile.to_owned();
        work.number = self.count;
        (work.here, work.due) = (true, false);
        true
    }

    /// Work of this run ended, or only the one with that `number`. What another run left stays:
    /// its session is started before it is told to go on.
    fn end(&mut self, id: &str, number: Option<u64>) -> bool {
        let same = |w: &Work| w.here && number.is_none_or(|n| w.number == n);
        self.all.get(id).is_some_and(same) && self.all.remove(id).is_some()
    }

    /// The user wrote something. Returns true when that changes anything.
    fn written(&mut self, id: &str) -> bool {
        match self.all.get_mut(id) {
            Some(w) if w.here => std::mem::take(&mut w.tries) > 0,
            _ => self.all.remove(id).is_some(),
        }
    }

    /// It won't go on by itself after all.
    fn call_off(&mut self, id: &str) {
        if let Some(work) = self.all.get_mut(id) {
            work.due = false;
        }
    }

    fn left(&self, id: &str) -> Option<&Work> {
        self.all.get(id).filter(|w| !w.here)
    }

    /// Takes a session that is to go on; None when something else came first.
    fn take(&mut self, id: &str, asked: bool) -> Option<Work> {
        let before = self.left(id).filter(|w| asked || w.due)?.clone();
        self.begin(id, &before.profile);
        let work = self.all.get_mut(id)?;
        work.tries = if asked { 0 } else { before.tries + 1 };
        Some(before)
    }

    /// Marks what goes on by itself, and returns the profile and id of the other ones that would,
    /// had they not gone on too often. `wants` is None for a session that is gone.
    fn plan(&mut self, wants: impl Fn(&str, &Work) -> Option<bool>) -> Vec<(String, String)> {
        let mut given_up = Vec::new();
        self.all.retain(|id, work| {
            if work.here {
                return true;
            }
            let wanted = wants(id, work);
            work.due = wanted == Some(true) && work.tries < MAX_TRIES;
            if wanted == Some(true) && work.tries == MAX_TRIES {
                // So that the next start doesn't tell it again.
                work.tries += 1;
                given_up.push((work.profile.clone(), id.clone()));
            }
            wanted.is_some()
        });
        given_up
    }
}

/// Read from the disk when first asked for, which is before any session starts.
#[derive(Default)]
pub struct AtWork(Mutex<Option<Works>>);

impl AtWork {
    fn with<T>(&self, work: impl FnOnce(&mut Works) -> T) -> Option<T> {
        let mut works = self.0.lock().ok()?;
        let read = || Works {
            all: crate::store::saved_work(),
            count: 0,
        };
        Some(work(works.get_or_insert_with(read)))
    }

    /// `change` returns whether there is something to save.
    fn change(&self, change: impl FnOnce(&mut Works) -> bool) {
        self.with(|works| {
            if change(works) {
                crate::store::save_work(&works.all);
            }
        });
    }
}

/// The session works, or still does. Blocks on the disk when that is news.
pub fn works(app: &App, profile: Option<&str>, id: &str) {
    let mut was_left = false;
    app.state::<AtWork>().change(|works| {
        was_left = works.left(id).is_some();
        works.begin(id, profile.unwrap_or(""))
    });
    if was_left {
        tell_again(app, profile.unwrap_or(""));
    }
}

/// Its work came to an end.
pub fn ended(app: &App, id: &str) {
    app.state::<AtWork>().change(|works| works.end(id, None));
}

/// Somebody stops the session, whatever it does.
pub fn stopped(app: &App, id: &str) {
    let gone = |works: &mut Works| works.all.remove(id).is_some();
    app.state::<AtWork>().change(gone);
}

/// It stopped working without getting to an end. Only counts when Mandor lives on.
pub fn broke_off(app: &App, id: &str) {
    let number = |works: &mut Works| works.all.get(id).filter(|w| w.here).map(|w| w.number);
    let Some(Some(number)) = app.state::<AtWork>().with(number) else {
        return;
    };
    let (app, id) = (app.clone(), id.to_owned());
    std::thread::spawn(move || {
        std::thread::sleep(MAY_BE_OUR_END);
        let works = app.state::<AtWork>();
        works.change(|works| works.end(&id, Some(number)));
    });
}

/// The user took over by writing something.
pub fn forget(app: &App, profile: Option<&str>, id: &str) {
    let mut was_left = false;
    app.state::<AtWork>().change(|works| {
        was_left = works.left(id).is_some();
        works.written(id)
    });
    if was_left {
        tell_again(app, profile.unwrap_or(""));
    }
}

/// Whether a session is to go on by itself after a restart.
pub fn goes_on(record: &SessionRecord, settings: &Settings) -> Option<bool> {
    let chat = record.kind.as_deref() == Some("chat");
    let choice = record.extra.get(CHOICE).and_then(Value::as_bool);
    chat.then(|| choice.unwrap_or(settings.continue_after_restart))
}

/// What clients are told about a session that was cut off.
pub fn shown(app: &App, record: &SessionRecord) -> Option<Value> {
    let chat = record.kind.as_deref() == Some("chat");
    let due = |works: &mut Works| works.left(&record.id).map(|w| w.due);
    let due = app.state::<AtWork>().with(due)?.filter(|_| chat)?;
    Some(json!({ "continues": due }))
}

/// The user's choice for a session that was cut off, or that a usage limit stopped.
pub async fn session_continue(
    app: App,
    profile: Option<String>,
    id: String,
    when: String,
) -> Result<(), String> {
    let left = |works: &mut Works| works.left(&id).is_some();
    if app.state::<AtWork>().with(left) != Some(true) {
        return crate::limits::session_continue(app, profile, id, when).await;
    }
    match when.as_str() {
        "now" => go_on(&app, profile, id, true).await,
        "never" => {
            blocking(move || {
                forget(&app, profile.as_deref(), &id);
                Ok(())
            })
            .await
        }
        other => Err(format!("unknown when {other}; use now or never")),
    }
}

async fn go_on(app: &App, profile: Option<String>, id: String, asked: bool) -> Result<(), String> {
    crate::client_api::session_resume(app.clone(), profile.clone(), id.clone()).await?;
    let app = app.clone();
    blocking(move || {
        let state = app.state::<ChatState>();
        if !state.is_running(&id) {
            return Err("only a session in the chat view can be told to go on".into());
        }
        let works = app.state::<AtWork>();
        let mut before = None;
        works.change(|works| {
            before = works.take(&id, asked);
            before.is_some()
        });
        // Something else came first, such as a message of the user's.
        let Some(before) = before else {
            return Ok(());
        };
        let sent = crate::chat::chat_send_now(state, &app, id.clone(), GO_ON.into(), Vec::new());
        match &sent {
            // The one place where messages that weren't sent go out without the user asking.
            Ok(()) => {
                if let Err(e) = crate::unsent::send_all(&app, profile.as_deref(), &id) {
                    eprintln!("[mandor] {id} goes on without all its waiting messages: {e}");
                }
            }
            Err(_) => works.change(|works| works.all.insert(id, before).is_some()),
        }
        tell_again(&app, profile.as_deref().unwrap_or(""));
        sent
    })
    .await
}

/// Has the sessions go on that the end of the last Mandor cut off, where they are to, one after
/// another. Called once, at the start.
pub async fn go_on_after_start(app: &App) {
    let own = app.clone();
    let plan = move || {
        let mut given_up = Vec::new();
        let mut due = Vec::new();
        let read = |profile: &str| {
            let store = crate::store::read(own.state(), profile);
            let settings = Settings::from_store(&store);
            (settings, StoreView::from_value(store).sessions)
        };
        own.state::<AtWork>().change(|works| {
            let left = works.all.values().filter(|w| !w.here);
            let profiles = left.map(|w| w.profile.clone());
            let stores: HashMap<_, _> = profiles.map(|p| (p.clone(), read(&p))).collect();
            given_up = works.plan(|id, work| {
                let (settings, records) = stores.get(&work.profile)?;
                goes_on(records.iter().find(|r| r.id == id)?, settings)
            });
            let left = works.all.iter().filter(|(_, w)| w.due);
            due.extend(left.map(|(id, w)| (w.profile.clone(), id.clone())));
            !stores.is_empty()
        });
        Ok((due, given_up))
    };
    let Ok((mut due, given_up)) = blocking(plan).await else {
        return;
    };
    due.sort();
    for (profile, id) in given_up {
        let words = format!("Cut off again after going on {MAX_TRIES} times by itself");
        say(app, &profile, &id, words);
    }
    for (profile, id) in due {
        let of = Some(profile.clone()).filter(|p| !p.is_empty());
        if let Err(e) = go_on(app, of, id.clone(), false).await {
            eprintln!("[mandor] couldn't continue {id} after the restart: {e}");
            app.state::<AtWork>().with(|works| works.call_off(&id));
            tell_again(app, &profile);
            let words = format!("Couldn't continue after the restart: {e}");
            say(app, &profile, &id, words);
        }
        tokio::time::sleep(GAP).await;
    }
}

fn say(app: &App, profile: &str, id: &str, words: String) {
    let profile = Some(profile.to_owned()).filter(|p| !p.is_empty());
    crate::notifier::session_asked(app, id, profile, words);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the next start finds them.
    fn restarted(works: &Works) -> Works {
        let saved = serde_json::to_vec(&works.all).unwrap();
        let all = serde_json::from_slice(&saved).unwrap();
        Works { all, count: 0 }
    }

    #[test]
    fn only_work_without_an_end_is_left() {
        let mut works = Works::default();
        assert!(works.begin("a", "") && works.begin("b", "p"));
        assert!(!works.begin("a", ""), "it still works");
        assert!(works.left("a").is_none());
        assert!(works.end("a", None) && !works.end("a", None));
        let mut works = restarted(&works);
        assert_eq!(works.left("b").unwrap().profile, "p");
        assert!(!works.end("b", None), "it only starts again");
        assert_eq!(works.all.len(), 1);
    }

    #[test]
    fn a_late_end_leaves_newer_work_alone() {
        let mut works = Works::default();
        works.begin("a", "");
        let first = works.all["a"].number;
        works.end("a", None);
        works.begin("a", "");
        assert!(!works.end("a", Some(first)));
        assert!(works.end("a", Some(first + 1)));
    }

    #[test]
    fn it_goes_on_three_times_and_then_waits_for_the_user() {
        let mut works = Works::default();
        works.begin("a", "p");
        for _ in 0..MAX_TRIES {
            works = restarted(&works);
            assert!(works.plan(|_, _| Some(true)).is_empty());
            assert!(works.take("a", false).is_some());
            assert!(works.take("a", false).is_none(), "once");
        }
        works = restarted(&works);
        let given_up = works.plan(|_, _| Some(true));
        assert_eq!(given_up, [("p".to_owned(), "a".to_owned())]);
        assert!(works.take("a", false).is_none());
        works = restarted(&works);
        assert!(works.plan(|_, _| Some(true)).is_empty(), "told once");
        assert!(works.take("a", true).is_some(), "the user can ask for it");
        assert_eq!(works.all["a"].tries, 0);
    }

    #[test]
    fn what_the_user_writes_comes_first() {
        let mut works = Works::default();
        works.begin("a", "");
        works = restarted(&works);
        works.plan(|_, _| Some(true));
        assert!(works.written("a"));
        assert!(works.take("a", false).is_none());

        works.begin("a", "");
        works.all.get_mut("a").unwrap().tries = 2;
        assert!(works.written("a") && !works.written("a"));
        assert!(works.all["a"].here && works.all["a"].tries == 0);
    }

    #[test]
    fn a_session_that_is_not_to_go_on_stays_and_a_closed_one_goes() {
        let mut works = Works::default();
        works.begin("off", "");
        works.begin("closed", "");
        works = restarted(&works);
        works.plan(|id, _| (id == "off").then_some(false));
        assert!(works.left("off").is_some_and(|w| !w.due));
        assert!(works.left("closed").is_none());
        works.begin("off", "");
        assert!(works.left("off").is_none(), "another session wrote to it");
    }

    #[test]
    fn a_choice_for_one_session_beats_the_setting() {
        let on =
            |on: bool| Settings::from_store(&json!({ "settings": { "continueAfterRestart": on } }));
        let record = |v: Value| serde_json::from_value::<SessionRecord>(v).unwrap();
        let plain = record(json!({ "id": "a", "cwd": "/", "kind": "chat" }));
        assert_eq!(goes_on(&plain, &on(true)), Some(true));
        assert_eq!(goes_on(&plain, &on(false)), Some(false));
        let choice = record(json!({ "id": "a", "cwd": "/", "kind": "chat", CHOICE: false }));
        assert_eq!(goes_on(&choice, &on(true)), Some(false));
        let terminal = record(json!({ "id": "a", "cwd": "/", "kind": "terminal" }));
        assert_eq!(goes_on(&terminal, &on(true)), None);
    }
}
