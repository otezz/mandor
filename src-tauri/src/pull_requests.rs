//! Keeps the pull request claude opened in each session on its record, for clients to show.

use std::time::Duration;

use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::sessions::{pr_of, PrInfo};
use crate::store::{self, StoreState, StoreView};

/// The transcript is written a moment after the turn's last event.
const SETTLE: Duration = Duration::from_millis(500);

fn profiles() -> Vec<String> {
    let named = store::get_profiles();
    let named = named.as_array().into_iter().flatten();
    let ids = named.filter_map(|p| p["id"].as_str()).map(str::to_owned);
    let mut all: Vec<String> = ids.filter(|id| !id.is_empty()).collect();
    all.insert(0, String::new());
    all
}

/// Looks through the saved sessions once, for what was opened outside Mandor or missed.
pub fn check_all(app: AppHandle) {
    std::thread::spawn(move || {
        for profile in profiles() {
            let view = StoreView::from_value(store::read(&app.state::<StoreState>(), &profile));
            let ids = view.sessions.into_iter().map(|r| r.id).collect();
            check(&app, &profile, ids);
        }
    });
}

/// Looks again at sessions whose turn ended.
pub fn check_soon(app: &AppHandle, ids: Vec<String>) {
    if ids.is_empty() {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(SETTLE);
        for profile in profiles() {
            let view = StoreView::from_value(store::read(&app.state::<StoreState>(), &profile));
            let own = view.sessions.into_iter().map(|r| r.id);
            check(&app, &profile, own.filter(|id| ids.contains(id)).collect());
        }
    });
}

fn check(app: &AppHandle, profile: &str, ids: Vec<String>) {
    let of = Some(profile).filter(|p| !p.is_empty());
    let found = ids.into_iter().filter_map(|id| {
        let pr = pr_of(&id, of)?;
        Some((id, pr))
    });
    let found: Vec<(String, PrInfo)> = found.collect();
    let mut view = StoreView::from_value(store::read(&app.state::<StoreState>(), profile));
    if !note(&mut view, &found) {
        return;
    }
    let saved = store::update(app, profile, |view| {
        note(view, &found);
        Ok(())
    });
    if let Err(e) = saved {
        eprintln!("saving pull requests: {e}");
    }
}

/// Puts each on its session's record; returns whether that changed anything.
fn note(view: &mut StoreView, found: &[(String, PrInfo)]) -> bool {
    let mut changed = false;
    for (id, pr) in found {
        let pr = serde_json::to_value(pr).unwrap_or(Value::Null);
        let Some(r) = view.sessions.iter_mut().find(|r| r.id == *id) else {
            continue;
        };
        if r.extra.get("pr") != Some(&pr) {
            r.extra.insert("pr".into(), pr);
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_pull_request_is_noted_once() {
        let mut view = StoreView::from_value(json!({
            "sessions": [{ "id": "a", "name": "one", "pr": null }, { "id": "b" }]
        }));
        let pr = |n: u64| PrInfo::new(n, format!("https://example.com/{n}"));
        let found = [("a".to_string(), pr(7)), ("gone".to_string(), pr(8))];
        assert!(note(&mut view, &found));
        assert_eq!(view.sessions[0].extra["pr"]["prNumber"], 7);
        assert!(!view.sessions[1].extra.contains_key("pr"));
        assert!(!note(&mut view, &found), "nothing new");
        assert!(note(&mut view, &[("a".into(), pr(9))]));
        assert_eq!(view.sessions[0].extra["pr"]["prNumber"], 9);
    }
}
