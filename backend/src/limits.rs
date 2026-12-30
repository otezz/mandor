//! Sessions that a usage limit of claude's stopped: noticed when the turn ends, kept with their
//! record, and told to go on once the limit has reset. Also how much of the limits is used.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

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
    /// When claude was told this, in epoch ms. An older Mandor didn't save it.
    #[serde(skip_serializing_if = "Option::is_none")]
    read_at: Option<u64>,
}

impl Window {
    /// Whether a `later` reading that is one lower says the same: claude's file has 85.1 as 86,
    /// and an event has it as 85.
    fn rounded_up(&self, later: &Self) -> bool {
        self.resets_at == later.resets_at && self.percent - later.percent == 1.0
    }
}

/// The limits of the account that a profile uses, as claude last told them anywhere.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Used {
    #[serde(skip_serializing_if = "Option::is_none")]
    five_hour: Option<Window>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seven_day: Option<Window>,
}

impl Used {
    fn of_event(event: &Value, now_ms: u64) -> Self {
        let window = |name: &str| {
            let told = &event["rate_limit_info"]["unifiedWindows"][name];
            Some(Window {
                percent: (told["utilization"].as_f64()? * 100.0).round(),
                resets_at: told["resetsAt"].as_u64().map(|secs| secs * 1000),
                read_at: Some(now_ms),
            })
        };
        Self {
            five_hour: window("five_hour"),
            seven_day: window("seven_day"),
        }
    }

    /// Of `cachedUsageUtilization` in claude's own file. That is undocumented, so what doesn't
    /// look as expected is left out.
    fn of_cache(cache: &Value, now_ms: u64) -> Option<Self> {
        let read_at = Some(cache["fetchedAtMs"].as_u64()?.min(now_ms));
        let told = &cache["utilization"];
        let window = |percent: &Value, resets_at: &Value| {
            Some(Window {
                percent: percent.as_f64()?.round(),
                resets_at: match resets_at {
                    Value::Null => None,
                    at => Some(epoch_ms(at.as_str()?)?),
                },
                read_at,
            })
        };
        let either = |kind: &str, name: &str| {
            let mut listed = told["limits"].as_array().into_iter().flatten();
            let listed = listed.find(|l| l["kind"] == kind);
            let listed = listed.and_then(|l| window(&l["percent"], &l["resets_at"]));
            let named = &told[name];
            listed.or_else(|| window(&named["utilization"], &named["resets_at"]))
        };
        Some(Self {
            five_hour: either("session", "five_hour"),
            seven_day: either("weekly_all", "seven_day"),
        })
    }

    /// The newest reading counts, not the highest one.
    fn take(&mut self, other: Self) {
        let newest = |own: Option<Window>, other: Option<Window>| match (own, other) {
            (Some(own), Some(other)) if own.read_at > other.read_at => Some(own),
            (Some(own), Some(other)) => Some(Window {
                percent: other.percent + f64::from(own.rounded_up(&other)),
                ..other
            }),
            _ => other.or(own),
        };
        self.five_hour = newest(self.five_hour, other.five_hour);
        self.seven_day = newest(self.seven_day, other.seven_day);
    }
}

/// To the second: claude writes a moment such as 04:59:59.94 for what an event calls 05:00.
fn epoch_ms(at: &str) -> Option<u64> {
    let at = OffsetDateTime::parse(at, &Rfc3339).ok()?;
    let ms = u64::try_from(at.unix_timestamp_nanos() / 1_000_000).ok()?;
    Some((ms + 500) / 1000 * 1000)
}

/// What Mandor looks at in claude's `.claude.json`.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ClaudeFile {
    oauth_account: Value,
    cached_usage_utilization: Value,
}

impl ClaudeFile {
    /// Which account is logged in. It stays in here: no client and no log gets it.
    fn account(&self) -> Option<&str> {
        self.oauth_account["accountUuid"].as_str()
    }

    /// Nothing if the numbers are of an account used before.
    fn used(&self, now_ms: u64) -> Option<Used> {
        let cache = &self.cached_usage_utilization;
        let own = self.account()? == cache["accountUuid"].as_str()?;
        Used::of_cache(cache, now_ms).filter(|_| own)
    }
}

type ByProfile = HashMap<String, Used>;

/// What is known for each profile.
#[derive(Default)]
struct All {
    used: ByProfile,
    accounts: HashMap<String, String>,
    /// When claude's file of a profile had last changed as it was read.
    files: HashMap<String, SystemTime>,
}

impl All {
    /// Takes in a reading, for every profile of the same account. Returns those with news.
    fn take(&mut self, profile: &str, reading: Used) -> Vec<String> {
        let account = self.accounts.get(profile);
        let same = self.accounts.iter().filter(|(_, a)| Some(*a) == account);
        let mut same: Vec<String> = same.map(|(p, _)| p.clone()).collect();
        if same.is_empty() {
            same.push(profile.to_owned());
        }
        same.retain(|p| {
            let used = self.used.entry(p.clone()).or_default();
            let before = *used;
            used.take(reading);
            *used != before
        });
        same
    }

    /// Takes in claude's files. What was known of a profile goes with its account.
    fn take_files(&mut self, files: Vec<(String, ClaudeFile)>, now_ms: u64) -> BTreeSet<String> {
        let mut news = BTreeSet::new();
        for (profile, file) in &files {
            let before = self.accounts.remove(profile);
            let now = file.account().map(str::to_owned);
            if before.is_some() && before != now && self.used.remove(profile).is_some() {
                news.insert(profile.clone());
            }
            self.accounts.extend(now.map(|a| (profile.clone(), a)));
        }
        for (profile, file) in &files {
            if let Some(used) = file.used(now_ms) {
                news.extend(self.take(profile, used));
            }
        }
        news
    }
}

/// Read from the disk when first asked for.
#[derive(Default)]
pub struct Known(Mutex<Option<All>>);

impl Known {
    fn with<T>(&self, work: impl FnOnce(&mut All) -> T) -> Option<T> {
        let mut known = self.0.lock().ok()?;
        Some(work(known.get_or_insert_with(|| All {
            used: crate::store::saved_limits(),
            ..All::default()
        })))
    }

    pub fn of(&self, profile: Option<&str>) -> Option<Used> {
        self.with(|all| all.used.get(profile.unwrap_or("")).copied())?
    }
}

/// Tells every client and the disk what `work` found news of.
fn tell<T: IntoIterator<Item = String>>(app: &App, work: impl FnOnce(&mut All) -> T) {
    let news = app.state::<Known>().with(|all| {
        let news = work(all).into_iter();
        let news: Vec<_> = news.map(|p| (all.used.get(&p).copied(), p)).collect();
        if !news.is_empty() {
            crate::store::save_limits(&all.used);
        }
        news
    });
    for (limits, profile) in news.into_iter().flatten() {
        app.emit("limits", json!({ "profileId": profile, "limits": limits }));
    }
}

/// Takes in a `rate_limit_event` of a session.
pub fn heard(app: &App, profile: Option<&str>, event: &Value) {
    let reading = Used::of_event(event, now_ms());
    tell(app, |all| all.take(profile.unwrap_or(""), reading));
}

/// Takes in what claude itself last read, for `/usage` or its status line, from its files that
/// have changed.
pub async fn look_in_files(app: &App) {
    let app = app.clone();
    let _ = blocking(move || {
        let read = app.state::<Known>().with(|all| all.files.clone());
        let mut read = read.unwrap_or_default();
        let mut files = Vec::new();
        for profile in crate::pull_requests::profiles() {
            let path = crate::pty::claude_json(&profile);
            let file = path.and_then(|path| changed_file(&path, read.get(&profile).copied()));
            if let Some((changed, file)) = file {
                read.insert(profile.clone(), changed);
                files.extend(file.map(|file| (profile, file)));
            }
        }
        tell(&app, |all| {
            all.files = read;
            all.take_files(files, now_ms())
        });
        Ok(())
    })
    .await;
}

/// The file if it changed since it was `read`, and when. Without its contents if they are
/// damaged: they count again once it changes.
fn changed_file(path: &Path, read: Option<SystemTime>) -> Option<(SystemTime, Option<ClaudeFile>)> {
    let changed = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    if read == Some(changed) {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    Some((changed, serde_json::from_slice(&bytes).ok()))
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

    fn heard_at(now_ms: u64, five: f64, week: f64) -> Used {
        let event = json!({"rate_limit_info": {"unifiedWindows": {
            "five_hour": {"utilization": five, "resetsAt": 1_798_658_400},
            "seven_day": {"utilization": week, "resetsAt": 1_798_668_000}}}});
        Used::of_event(&event, now_ms)
    }

    /// claude's file, with the numbers of `of` while `account` is logged in.
    fn file(account: &str, of: &str, fetched: u64, five: f64) -> ClaudeFile {
        let limit = |kind: &str, percent: f64, at: &str| json!({"kind": kind, "percent": percent, "resets_at": at});
        serde_json::from_value(json!({
        "oauthAccount": {"accountUuid": account},
        "projects": {"/tmp": {}},
        "cachedUsageUtilization": {"accountUuid": of, "fetchedAtMs": fetched, "utilization": {
            "five_hour": {"utilization": 1, "resets_at": null},
            "limits": [
                limit("weekly_scoped", 99.0, "2026-12-30T22:00:00+00:00"),
                limit("session", five, "2026-12-30T19:19:59.943648+00:00"),
                limit("weekly_all", 85.0, "2026-12-30T22:00:00+00:00"),
            ]}}}))
        .unwrap()
    }

    fn five(all: &All, profile: &str) -> Option<f64> {
        Some(all.used.get(profile)?.five_hour?.percent)
    }

    #[test]
    fn what_is_used_is_kept_until_claude_tells_again() {
        let mut used = heard_at(5, 0.512, 0.73);
        used.take(Used::of_event(
            &json!({"rate_limit_info": {"status": "allowed"}}),
            6,
        ));
        let event = json!({"rate_limit_info": {"unifiedWindows": {
            "five_hour": {"utilization": 0, "resetsAt": 8}}}});
        used.take(Used::of_event(&event, 7));
        assert_eq!(
            json!(used),
            json!({"fiveHour": {"percent": 0.0, "resetsAt": 8000, "readAt": 7},
                "sevenDay": {"percent": 73.0, "resetsAt": 1_798_668_000_000_u64, "readAt": 5}})
        );
        let read: Used = serde_json::from_value(json!(used)).unwrap();
        assert_eq!(read, used);
    }

    #[test]
    fn claudes_own_file_says_the_same_as_an_event() {
        assert_eq!(
            file("a", "a", 5, 8.0).used(9),
            Some(heard_at(5, 0.08, 0.85))
        );
        let ahead = file("a", "a", 50, 8.0).used(9).unwrap();
        assert_eq!(ahead, heard_at(9, 0.08, 0.85), "never from the future");
        let older = json!({"fetchedAtMs": 5, "utilization": {
            "five_hour": {"utilization": 7.8, "resets_at": "2026-12-30T19:20:00Z"},
            "seven_day": {"utilization": 85, "resets_at": "2026-12-30T22:00:00Z"}}});
        assert_eq!(
            Used::of_cache(&older, 9),
            Some(heard_at(5, 0.08, 0.85)),
            "without a list"
        );
        let unused = json!({"fetchedAtMs": 5, "utilization": {
            "five_hour": {"utilization": 0, "resets_at": null}}});
        let unused = Used::of_cache(&unused, 9).unwrap();
        assert_eq!(unused.five_hour.unwrap().resets_at, None);
        assert_eq!(unused.seven_day, None);
    }

    #[test]
    fn what_is_strange_in_claudes_file_is_left_out() {
        assert_eq!(file("a", "b", 5, 8.0).used(9), None, "another account's");
        let used = |v: Value| serde_json::from_value::<ClaudeFile>(v).unwrap().used(9);
        assert_eq!(used(json!({})), None);
        assert_eq!(used(json!({"cachedUsageUtilization": 3})), None);
        let nobody = json!({"cachedUsageUtilization": {"fetchedAtMs": 5, "utilization": {}}});
        assert_eq!(used(nobody), None, "nobody is logged in");
        let odd = json!({"fetchedAtMs": 5, "utilization": {
            "limits": [{"kind": "session", "percent": "8"}],
            "five_hour": {"utilization": 8, "resets_at": "soon"},
            "seven_day": 85}});
        assert_eq!(Used::of_cache(&odd, 9), Some(Used::default()));
    }

    #[test]
    fn the_newest_reading_counts_whichever_comes_first() {
        let from_file = |at, five| file("a", "a", at, five).used(100).unwrap();
        let after = |readings: &[Used]| {
            let mut used = Used::default();
            readings.iter().for_each(|r| used.take(*r));
            used.five_hour.unwrap().percent
        };
        assert_eq!(after(&[heard_at(5, 0.09, 0.85), from_file(4, 8.0)]), 9.0);
        assert_eq!(after(&[from_file(4, 8.0), heard_at(5, 0.09, 0.85)]), 9.0);
        assert_eq!(after(&[heard_at(5, 0.09, 0.85), from_file(6, 10.0)]), 10.0);
        assert_eq!(after(&[heard_at(5, 0.09, 0.85), from_file(6, 2.0)]), 2.0);
        let rounded = [from_file(4, 9.0), heard_at(5, 0.08, 0.85)];
        assert_eq!(after(&rounded), 9.0, "8.1 in claude's file and in an event");
        let mut reset = heard_at(6, 0.08, 0.85);
        reset.five_hour.as_mut().unwrap().resets_at = Some(9_000_000_000_000);
        assert_eq!(after(&[rounded[0], reset]), 8.0, "another window");
    }

    #[test]
    fn limits_saved_without_a_time_give_way_to_any_reading() {
        let saved = json!({"": {"fiveHour": {"percent": 40.0, "resetsAt": 1_798_658_400_000_u64}}});
        let mut saved: ByProfile = serde_json::from_value(saved).unwrap();
        let used = saved.get_mut("").unwrap();
        assert_eq!(used.five_hour.unwrap().read_at, None);
        used.take(heard_at(1, 0.08, 0.85));
        assert_eq!(*used, heard_at(1, 0.08, 0.85));
    }

    #[test]
    fn profiles_of_one_account_know_the_same() {
        let mut all = All::default();
        let files = vec![
            ("".into(), file("a", "a", 5, 8.0)),
            ("work".into(), file("b", "b", 5, 30.0)),
            ("same".into(), file("a", "other", 6, 99.0)),
        ];
        let news = all.take_files(files, 9);
        assert_eq!(news.into_iter().collect::<Vec<_>>(), ["", "same", "work"]);
        let mut news = all.take("same", heard_at(7, 0.09, 0.85));
        news.sort();
        assert_eq!(news, ["", "same"]);
        assert_eq!(all.take("", heard_at(7, 0.09, 0.85)), [""; 0], "no news");
        let of = |p| five(&all, p);
        assert_eq!(
            (of(""), of("same"), of("work")),
            (Some(9.0), Some(9.0), Some(30.0))
        );
        assert_eq!(all.take("unread", heard_at(8, 0.5, 0.5)), ["unread"]);
        assert_eq!(five(&all, ""), Some(9.0), "its account isn't known");
    }

    #[test]
    fn another_login_takes_the_numbers_away() {
        let mut all = All::default();
        all.take("", heard_at(7, 0.09, 0.85));
        all.take_files(vec![("".into(), file("a", "a", 5, 8.0))], 9);
        assert_eq!(five(&all, ""), Some(9.0), "first seen, so nothing changed");
        let news = all.take_files(vec![("".into(), file("b", "a", 5, 8.0))], 9);
        assert_eq!((news.len(), five(&all, "")), (1, None));
    }

    #[test]
    fn claudes_file_is_read_only_when_it_has_changed() {
        let path = std::env::temp_dir().join(format!("mandor-limits-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        assert!(changed_file(&path, None).is_none(), "missing");
        std::fs::write(&path, r#"{"oauthAccount": {"accou"#).unwrap();
        let (damaged, contents) = changed_file(&path, None).unwrap();
        assert!(contents.is_none());
        assert!(changed_file(&path, Some(damaged)).is_none(), "not again");
        std::fs::write(&path, "{}").unwrap();
        let before = Some(damaged - std::time::Duration::from_secs(1));
        assert!(changed_file(&path, before).unwrap().1.is_some());
        std::fs::remove_file(&path).unwrap();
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
