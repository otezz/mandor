//! Sessions that a usage limit of claude's stopped: noticed when the turn ends, kept with their
//! record, and told to go on once the limit has reset. Also how much of the limits is used.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::app::App;
use crate::chat::ChatState;
use crate::client_api::now_ms;
use crate::runtime::Status;
use crate::session_tools::{blocking, Settings};
use crate::store::{SessionRecord, StoreView};

/// Where a record keeps its `Stop`.
const KEY: &str = "limitStop";
/// The computer's clock and the one that resets the limit may differ a little.
const AFTER_RESET_MS: u64 = 60_000;
/// How often in a row a session goes on by itself.
const MAX_TRIES: u32 = 3;
const GO_ON: &str = "Continue where you left off. (Sent by Mandor: the usage limit has reset.)";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Stop {
    /// Epoch ms.
    resets_at: u64,
    /// How often it went on by itself since the user last wrote.
    tries: u32,
    /// What was chosen for this session, over the setting.
    choice: Option<bool>,
    /// It was told to go on, and how that turn ends is not known yet.
    sent: bool,
}

impl Stop {
    fn of(record: &SessionRecord) -> Option<Self> {
        serde_json::from_value(record.extra.get(KEY)?.clone()).ok()
    }

    fn put(&self, record: &mut SessionRecord) {
        record.extra.insert(KEY.into(), json!(self));
    }

    fn goes_on(&self, setting: bool) -> bool {
        !self.sent && self.choice.unwrap_or(setting)
    }
}

/// When the limits that a `rate_limit_event` reports as reached have all reset, in epoch ms.
/// None while none is, and for what only money lifts, such as a monthly spend limit.
pub fn resets_at(event: &Value) -> Option<u64> {
    let info = &event["rate_limit_info"];
    let reset = |limit: &Value| {
        let reached = limit["status"] == "rejected";
        limit["resetsAt"].as_u64().filter(|_| reached)
    };
    let windows = info["unifiedWindows"].as_object();
    let windows = windows.into_iter().flat_map(Map::values).filter_map(reset);
    let kind = info["rateLimitType"].as_str().unwrap_or("");
    let timed = kind.starts_with("five_hour") || kind.starts_with("seven_day");
    let named = reset(info).filter(|_| timed);
    windows.chain(named).max().map(|secs| secs * 1000)
}

/// How much of one limit is used.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    percent: f64,
    /// Epoch ms.
    resets_at: Option<u64>,
}

/// The limits of the account that a profile uses, as claude last told them in any session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Used {
    #[serde(skip_serializing_if = "Option::is_none")]
    five_hour: Option<Window>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seven_day: Option<Window>,
}

impl Used {
    fn take(&mut self, event: &Value) {
        let window = |name: &str| {
            let told = &event["rate_limit_info"]["unifiedWindows"][name];
            Some(Window {
                percent: (told["utilization"].as_f64()? * 100.0).round(),
                resets_at: told["resetsAt"].as_u64().map(|secs| secs * 1000),
            })
        };
        self.five_hour = window("five_hour").or(self.five_hour);
        self.seven_day = window("seven_day").or(self.seven_day);
    }
}

type ByProfile = HashMap<String, Used>;

/// What is known for each profile, read from the disk when first asked for.
#[derive(Default)]
pub struct Known(Mutex<Option<ByProfile>>);

impl Known {
    fn with<T>(&self, work: impl FnOnce(&mut ByProfile) -> T) -> Option<T> {
        let mut known = self.0.lock().ok()?;
        Some(work(known.get_or_insert_with(crate::store::saved_limits)))
    }

    pub fn of(&self, profile: Option<&str>) -> Option<Used> {
        self.with(|all| all.get(profile.unwrap_or("")).copied())?
    }
}

/// Takes in a `rate_limit_event`, and tells every client and the disk when it says something new.
pub fn heard(app: &App, profile: Option<&str>, event: &Value) {
    let profile = profile.unwrap_or("");
    let news = app.state::<Known>().with(|all| {
        let used = all.entry(profile.to_owned()).or_default();
        let before = *used;
        used.take(event);
        let now = *used;
        (now != before).then(|| {
            crate::store::save_limits(all);
            now
        })
    });
    if let Some(Some(now)) = news {
        app.emit("limits", json!({ "profileId": profile, "limits": now }));
    }
}

/// Whether a turn's `result` says that a limit ended it, not that a server was busy.
pub fn ended_by_limit(result: &Value) -> bool {
    result["is_error"] == true && result["api_error"] == "usage_limit_reached"
}

/// Takes in how a turn ended: `stopped` is when the limit that ended it resets. Returns true when
/// the session has gone on by itself often enough and now waits for the user.
fn turn_ended(record: &mut SessionRecord, stopped: Option<u64>) -> Result<bool, String> {
    let before = Stop::of(record);
    let Some(resets_at) = stopped else {
        let had = record.extra.remove(KEY);
        return had.map(|_| false).ok_or_else(unchanged);
    };
    let before = before.unwrap_or_default();
    let gives_up = before.sent && before.tries >= MAX_TRIES;
    let stop = Stop {
        resets_at,
        sent: false,
        choice: if gives_up { Some(false) } else { before.choice },
        tries: before.tries,
    };
    stop.put(record);
    Ok(gives_up)
}

fn unchanged() -> String {
    "unchanged".into()
}

fn change<T>(
    app: &App,
    profile: Option<&str>,
    id: &str,
    change: impl FnOnce(&mut SessionRecord) -> Result<T, String>,
) -> Result<T, String> {
    crate::store::update(app, profile.unwrap_or(""), |view: &mut StoreView| {
        let record = view.sessions.iter_mut().find(|r| r.id == id);
        change(record.ok_or("that session isn't saved")?)
    })
}

/// A turn of a chat session ended. Blocks on the disk.
pub fn after_turn(app: &App, profile: Option<&str>, id: &str, stopped: Option<u64>) {
    if change(app, profile, id, |r| turn_ended(r, stopped)) == Ok(true) {
        let words = format!("Reached the limit again after going on {MAX_TRIES} times by itself");
        crate::notifier::session_asked(app, id, profile.map(str::to_owned), words);
    }
}

/// The user took over by writing something.
pub fn forget(app: &App, profile: Option<&str>, id: &str) {
    let _ = change(app, profile, id, |r| {
        r.extra.remove(KEY).map(drop).ok_or_else(unchanged)
    });
}

/// What clients are told about a stopped session.
pub fn shown(record: &SessionRecord, settings: &Settings) -> Option<Value> {
    let chat = record.kind.as_deref() == Some("chat");
    let stop = Stop::of(record).filter(|s| chat && !s.sent)?;
    let on = stop.goes_on(settings.continue_after_limit);
    Some(json!({ "resetsAt": stop.resets_at, "continues": on }))
}

/// The user's choice for one stopped session: go on `now`, by itself after the `reset`, or `never`.
pub async fn session_continue(
    app: App,
    profile: Option<String>,
    id: String,
    when: String,
) -> Result<(), String> {
    let choice = match when.as_str() {
        "now" => return go_on(&app, profile, id, true).await,
        "reset" => true,
        "never" => false,
        other => return Err(format!("unknown when {other}; use now, reset or never")),
    };
    blocking(move || {
        change(&app, profile.as_deref(), &id, |r| {
            let mut stop = Stop::of(r).ok_or("no limit has stopped that session")?;
            stop.choice = Some(choice);
            stop.tries = 0;
            stop.put(r);
            Ok(())
        })
    })
    .await
}

async fn go_on(app: &App, profile: Option<String>, id: String, asked: bool) -> Result<(), String> {
    crate::client_api::session_resume(app.clone(), profile.clone(), id.clone()).await?;
    let app = app.clone();
    blocking(move || {
        let state = app.state::<ChatState>();
        if !state.is_running(&id) {
            return Err("only a session in the chat view can be told to go on".into());
        }
        // Before it is sent: the turn may end right away.
        let before = change(&app, profile.as_deref(), &id, |r| {
            let before = Stop::of(r).ok_or("no limit has stopped that session")?;
            let tries = if asked { 0 } else { before.tries + 1 };
            let told = Stop {
                tries,
                sent: true,
                ..before.clone()
            };
            told.put(r);
            Ok(before)
        })?;
        let sent = crate::chat::chat_send_now(state, &app, id.clone(), GO_ON.into(), Vec::new());
        if sent.is_err() {
            let _ = change(&app, profile.as_deref(), &id, |r| {
                before.put(r);
                Ok(())
            });
        }
        sent
    })
    .await
}

/// The first session of a profile whose limit has reset. `free` tells whether it can be told.
fn next_due(
    records: &[SessionRecord],
    setting: bool,
    now_ms: u64,
    free: impl Fn(&str) -> bool,
) -> Option<&str> {
    let due = |r: &&SessionRecord| {
        Stop::of(r).is_some_and(|s| s.goes_on(setting) && now_ms >= s.resets_at + AFTER_RESET_MS)
    };
    let chats = records.iter().filter(|r| r.kind.as_deref() == Some("chat"));
    let mut ids = chats.filter(due).map(|r| r.id.as_str());
    ids.find(|id| free(id))
}

/// Has one stopped session of each profile go on, if its limit has reset. Called every minute,
/// so that they don't all start at once.
pub async fn go_on_when_reset(app: &App) {
    let own = app.clone();
    let due = move || {
        let profiles = crate::pull_requests::profiles().into_iter();
        let due = profiles.filter_map(|profile| {
            let store = crate::store::read(own.state(), &profile);
            let setting = Settings::from_store(&store).continue_after_limit;
            let records = StoreView::from_value(store).sessions;
            let free = |id: &str| {
                let runtime = own.state::<ChatState>().runtime(id);
                let Some(runtime) = runtime else { return true };
                let runtime = runtime.lock();
                runtime.is_ok_and(|mut rt| {
                    !rt.waiting() && rt.status(std::time::Instant::now()) != Status::Working
                })
            };
            let id = next_due(&records, setting, now_ms(), free)?.to_owned();
            Some((Some(profile).filter(|p| !p.is_empty()), id))
        });
        Ok(due.collect::<Vec<_>>())
    };
    for (profile, id) in blocking(due).await.unwrap_or_default() {
        let Err(e) = go_on(app, profile.clone(), id.clone(), false).await else {
            continue;
        };
        eprintln!("[mandor] couldn't continue {id} after the limit: {e}");
        // Not again every minute, and not in the way of the others.
        let (own, at) = (app.clone(), (profile.clone(), id.clone()));
        let _ = blocking(move || {
            change(&own, at.0.as_deref(), &at.1, |r| {
                let mut stop = Stop::of(r).ok_or_else(unchanged)?;
                stop.choice = Some(false);
                stop.put(r);
                Ok(())
            })
        })
        .await;
        let words = format!("Couldn't continue after the limit reset: {e}");
        crate::notifier::session_asked(app, &id, profile, words);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: u64 = 60_000;

    fn event(kind: &str, status: &str, five: &str, week: &str) -> Value {
        json!({"type": "rate_limit_event", "rate_limit_info": {
            "status": status, "resetsAt": 100, "rateLimitType": kind,
            "unifiedWindows": {
                "five_hour": {"status": five, "resetsAt": 100},
                "seven_day": {"status": week, "resetsAt": 900}}}})
    }

    #[test]
    fn a_reached_limit_tells_when_all_of_it_has_reset() {
        let at = |kind, five, week| resets_at(&event(kind, "rejected", five, week));
        assert_eq!(at("five_hour", "rejected", "allowed"), Some(100_000));
        assert_eq!(at("seven_day", "rejected", "rejected"), Some(900_000));
        assert_eq!(at("overage", "rejected", "allowed"), Some(100_000));
        let near = event("five_hour", "allowed_warning", "allowed_warning", "allowed");
        assert_eq!(resets_at(&near), None);
        let model = json!({"rate_limit_info": {
            "status": "rejected", "resetsAt": 7, "rateLimitType": "seven_day_opus"}});
        assert_eq!(resets_at(&model), Some(7000), "without windows");
    }

    #[test]
    fn what_is_used_is_kept_until_claude_tells_again() {
        let mut used = Used::default();
        used.take(&json!({"rate_limit_info": {"unifiedWindows": {
            "five_hour": {"utilization": 0.512, "resetsAt": 7},
            "seven_day": {"utilization": 0.73, "resetsAt": 9}}}}));
        used.take(&json!({"rate_limit_info": {"status": "allowed"}}));
        used.take(&json!({"rate_limit_info": {"unifiedWindows": {
            "five_hour": {"utilization": 0, "resetsAt": 8}}}}));
        assert_eq!(
            json!(used),
            json!({"fiveHour": {"percent": 0.0, "resetsAt": 8000},
                "sevenDay": {"percent": 73.0, "resetsAt": 9000}})
        );
        let read: Used = serde_json::from_value(json!(used)).unwrap();
        assert_eq!(read, used);
    }

    #[test]
    fn a_spend_limit_or_an_unknown_reset_is_not_waited_for() {
        assert_eq!(
            resets_at(&event("overage", "rejected", "allowed", "allowed")),
            None
        );
        let bare = json!({"rate_limit_info": {"status": "rejected", "isUsingOverage": false}});
        assert_eq!(resets_at(&bare), None);
    }

    #[test]
    fn only_a_usage_limit_counts_as_one() {
        let ended = |v: Value| ended_by_limit(&v);
        assert!(ended(
            json!({"is_error": true, "api_error_status": 429, "api_error": "usage_limit_reached"})
        ));
        assert!(!ended(json!({"is_error": true, "api_error_status": 429})));
        assert!(!ended(json!({"is_error": false})));
    }

    fn record(id: &str, stop: Option<Stop>) -> SessionRecord {
        let mut r: SessionRecord =
            serde_json::from_value(json!({"id": id, "kind": "chat"})).unwrap();
        if let Some(stop) = stop {
            stop.put(&mut r);
        }
        r
    }

    fn stop(resets_at: u64) -> Stop {
        Stop {
            resets_at,
            ..Stop::default()
        }
    }

    #[test]
    fn it_goes_on_three_times_and_then_waits_for_the_user() {
        let mut r = record("a", None);
        assert_eq!(turn_ended(&mut r, Some(5)), Ok(false));
        for tries in 1..=MAX_TRIES {
            let told = Stop {
                tries,
                sent: true,
                ..Stop::of(&r).unwrap()
            };
            told.put(&mut r);
            assert_eq!(turn_ended(&mut r, Some(5)), Ok(tries == MAX_TRIES));
            assert_eq!(Stop::of(&r).unwrap().goes_on(true), tries < MAX_TRIES);
        }
    }

    #[test]
    fn a_turn_that_ends_well_ends_the_waiting() {
        let mut r = record("a", Some(stop(5)));
        assert_eq!(turn_ended(&mut r, None), Ok(false));
        assert!(!r.extra.contains_key(KEY));
        assert!(turn_ended(&mut r, None).is_err(), "nothing to save");
    }

    #[test]
    fn a_choice_outlasts_another_stop_and_beats_the_setting() {
        let never = Stop {
            choice: Some(false),
            ..stop(5)
        };
        let mut r = record("a", Some(never));
        turn_ended(&mut r, Some(9)).unwrap();
        let now = Stop::of(&r).unwrap();
        assert!(now.resets_at == 9 && !now.goes_on(true));
        let always = Stop {
            choice: Some(true),
            ..stop(5)
        };
        assert!(always.goes_on(false));
    }

    #[test]
    fn clients_see_a_stop_until_it_is_told_to_go_on() {
        let settings =
            |on: bool| Settings::from_store(&json!({ "settings": { "continueAfterLimit": on } }));
        let see = |s: Option<Stop>, on| shown(&record("a", s), &settings(on));
        assert_eq!(
            see(Some(stop(5)), true),
            Some(json!({"resetsAt": 5, "continues": true}))
        );
        assert_eq!(see(Some(stop(5)), false).unwrap()["continues"], false);
        let sent = Stop {
            sent: true,
            ..stop(5)
        };
        assert_eq!(see(Some(sent), true), None);
        assert_eq!(see(None, true), None);
    }

    #[test]
    fn the_first_free_one_is_due_a_minute_after_its_reset() {
        let mut terminal = record("t", Some(stop(0)));
        terminal.kind = Some("terminal".into());
        let all = [
            terminal,
            record("busy", Some(stop(0))),
            record("none", None),
            record("a", Some(stop(1000))),
            record("b", Some(stop(0))),
        ];
        let free = |id: &str| id != "busy";
        let due = |now| next_due(&all, true, now, free);
        assert_eq!(due(MINUTE - 1), None);
        assert_eq!(due(MINUTE), Some("b"));
        assert_eq!(due(MINUTE + 1000), Some("a"), "in the list's order");
        assert_eq!(next_due(&all, false, MINUTE * 9, free), None);
    }
}
