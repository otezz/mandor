//! Small edits to a profile's saved state for any client: rename, regroup,
//! reorder, mute or pin a session; create, edit, reorder or delete a group;
//! change settings. Each is one `store::update`, so a client needs neither the
//! whole store blob nor the stale-save retry the window does around it.

use serde_json::{json, Map, Value};
use tauri::AppHandle;

use crate::session_tools::blocking;
use crate::store::{GroupRecord, StoreView};

fn edit<T: Send + 'static>(
    app: AppHandle,
    profile_id: Option<String>,
    change: impl FnOnce(&mut StoreView) -> Result<T, String> + Send + 'static,
) -> impl std::future::Future<Output = Result<T, String>> {
    blocking(move || crate::store::update(&app, profile_id.as_deref().unwrap_or(""), change))
}

#[tauri::command]
pub async fn session_update(
    app: AppHandle,
    profile_id: Option<String>,
    id: String,
    patch: Map<String, Value>,
) -> Result<(), String> {
    edit(app, profile_id, move |v| update_session(v, &id, patch)).await
}

#[tauri::command]
pub async fn session_move(
    app: AppHandle,
    profile_id: Option<String>,
    id: String,
    group_id: Option<String>,
    before_id: Option<String>,
) -> Result<(), String> {
    edit(app, profile_id, move |v| {
        move_session(v, &id, group_id, before_id.as_deref())
    })
    .await
}

#[tauri::command]
pub async fn group_create(
    app: AppHandle,
    profile_id: Option<String>,
    name: Option<String>,
    dir: Option<String>,
) -> Result<Value, String> {
    let dir = dir.map(|d| checked_dir(&d)).transpose()?;
    let id = crate::chat::new_uuid();
    edit(app, profile_id, move |v| create_group(v, id, name, dir)).await
}

#[tauri::command]
pub async fn group_update(
    app: AppHandle,
    profile_id: Option<String>,
    id: String,
    mut patch: Map<String, Value>,
) -> Result<(), String> {
    if let Some(Value::String(d)) = patch.get("dir") {
        let d = checked_dir(d)?;
        patch.insert("dir".into(), d.into());
    }
    edit(app, profile_id, move |v| update_group(v, &id, patch)).await
}

#[tauri::command]
pub async fn group_move(
    app: AppHandle,
    profile_id: Option<String>,
    id: String,
    before_id: Option<String>,
) -> Result<(), String> {
    edit(app, profile_id, move |v| {
        move_group(v, &id, before_id.as_deref())
    })
    .await
}

#[tauri::command]
pub async fn group_delete(
    app: AppHandle,
    profile_id: Option<String>,
    id: String,
) -> Result<(), String> {
    edit(app, profile_id, move |v| delete_group(v, &id)).await
}

#[tauri::command]
pub async fn settings_update(
    app: AppHandle,
    profile_id: Option<String>,
    patch: Map<String, Value>,
) -> Result<(), String> {
    edit(app, profile_id, move |v| {
        update_settings(v, patch);
        Ok(())
    })
    .await
}

/// Takes a folder off the list of those used before.
#[tauri::command]
pub async fn recent_dir_forget(
    app: AppHandle,
    profile_id: Option<String>,
    path: String,
) -> Result<(), String> {
    edit(app, profile_id, move |v| {
        forget_recent_dir(v, &path);
        Ok(())
    })
    .await
}

fn forget_recent_dir(view: &mut StoreView, path: &str) {
    if let Some(Value::Array(dirs)) = view.extra.get_mut("recentDirs") {
        dirs.retain(|d| d.as_str() != Some(path));
    }
}

fn checked_dir(dir: &str) -> Result<String, String> {
    if std::path::Path::new(dir).is_dir() {
        Ok(dir.to_string())
    } else {
        Err(format!("not a folder: {dir}"))
    }
}

fn name_of(v: &Value) -> Result<String, String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "name must be a non-empty string".into())
}

fn bool_of(key: &str, v: &Value) -> Result<Value, String> {
    v.as_bool()
        .map(Value::from)
        .ok_or_else(|| format!("{key} must be true or false"))
}

fn has_group(view: &StoreView, id: &str) -> Result<(), String> {
    if view.groups.iter().any(|g| g.id == id) {
        Ok(())
    } else {
        Err(format!("no group {id}"))
    }
}

fn update_session(view: &mut StoreView, id: &str, patch: Map<String, Value>) -> Result<(), String> {
    for (key, v) in &patch {
        if key == "groupId" {
            if let Some(g) = v.as_str() {
                has_group(view, g)?;
            } else if !v.is_null() {
                return Err("groupId must be a group id or null".into());
            }
        }
    }
    let s = view
        .sessions
        .iter_mut()
        .find(|s| s.id == id)
        .ok_or_else(|| format!("no session {id}"))?;
    let mut next = s.clone();
    for (key, v) in patch {
        match key.as_str() {
            "name" => next.name = Some(name_of(&v)?),
            "groupId" => next.group_id = v.as_str().map(str::to_string),
            "noSuspend" | "muted" | "wantYolo" => {
                next.extra.insert(key.clone(), bool_of(&key, &v)?);
            }
            _ => return Err(format!("can't change {key}")),
        }
    }
    *s = next;
    Ok(())
}

/// Into `group_id` (None = ungrouped), before `before_id` or else last there.
fn move_session(
    view: &mut StoreView,
    id: &str,
    group_id: Option<String>,
    before_id: Option<&str>,
) -> Result<(), String> {
    if let Some(g) = &group_id {
        has_group(view, g)?;
    }
    let from = view
        .sessions
        .iter()
        .position(|s| s.id == id)
        .ok_or_else(|| format!("no session {id}"))?;
    if before_id == Some(id) {
        return Err("a session can't go before itself".into());
    }
    if let Some(b) = before_id {
        match view.sessions.iter().find(|x| x.id == b) {
            Some(x) if x.group_id == group_id => {}
            Some(_) => return Err(format!("{b} is in another group")),
            None => return Err(format!("no session {b}")),
        }
    }
    let mut s = view.sessions.remove(from);
    s.group_id = group_id;
    let to = match before_id {
        Some(b) => view.sessions.iter().position(|x| x.id == b),
        None => view
            .sessions
            .iter()
            .rposition(|x| x.group_id == s.group_id)
            .map(|i| i + 1),
    };
    view.sessions.insert(to.unwrap_or(view.sessions.len()), s);
    Ok(())
}

/// `base`, or `base 2`, `base 3`... when taken, as the window's uniqueGroupName.
fn unique_group_name(groups: &[GroupRecord], base: &str) -> String {
    let taken = |n: &str| groups.iter().any(|g| g.name.as_deref() == Some(n));
    if !taken(base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|n| !taken(n))
        .unwrap_or_default()
}

fn create_group(
    view: &mut StoreView,
    id: String,
    name: Option<String>,
    dir: Option<String>,
) -> Result<Value, String> {
    let base = name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or("New group");
    // The window's defaults: model null falls back to the default model setting.
    let group = json!({
        "id": id,
        "name": unique_group_name(&view.groups, base),
        "collapsed": false,
        "dir": dir,
        "model": null,
        "namePrefix": "",
        "worktree": false,
    });
    view.groups
        .push(serde_json::from_value(group.clone()).map_err(|e| e.to_string())?);
    Ok(group)
}

fn update_group(view: &mut StoreView, id: &str, patch: Map<String, Value>) -> Result<(), String> {
    let g = view
        .groups
        .iter_mut()
        .find(|g| g.id == id)
        .ok_or_else(|| format!("no group {id}"))?;
    let mut next = g.clone();
    for (key, v) in patch {
        match key.as_str() {
            "name" => next.name = Some(name_of(&v)?),
            "dir" => match v {
                Value::Null => next.dir = None,
                Value::String(d) => next.dir = Some(d),
                _ => return Err("dir must be a folder or null".into()),
            },
            "model" if v.is_null() || v.is_string() => {
                next.extra.insert(key, v);
            }
            "model" => return Err("model must be a string or null".into()),
            "namePrefix" if v.is_string() => {
                next.extra.insert(key, v);
            }
            "namePrefix" => return Err("namePrefix must be a string".into()),
            "worktree" | "collapsed" => {
                next.extra.insert(key.clone(), bool_of(&key, &v)?);
            }
            _ => return Err(format!("can't change {key}")),
        }
    }
    *g = next;
    Ok(())
}

/// Before `before_id`, or else last.
fn move_group(view: &mut StoreView, id: &str, before_id: Option<&str>) -> Result<(), String> {
    let from = view
        .groups
        .iter()
        .position(|g| g.id == id)
        .ok_or_else(|| format!("no group {id}"))?;
    if before_id == Some(id) {
        return Err("a group can't go before itself".into());
    }
    if let Some(b) = before_id {
        has_group(view, b)?;
    }
    let g = view.groups.remove(from);
    let to = before_id
        .and_then(|b| view.groups.iter().position(|x| x.id == b))
        .unwrap_or(view.groups.len());
    view.groups.insert(to, g);
    Ok(())
}

/// Its sessions stay, ungrouped.
fn delete_group(view: &mut StoreView, id: &str) -> Result<(), String> {
    has_group(view, id)?;
    view.groups.retain(|g| g.id != id);
    for s in &mut view.sessions {
        if s.group_id.as_deref() == Some(id) {
            s.group_id = None;
        }
    }
    Ok(())
}

/// A shallow merge: each key replaces that setting. Nothing is removed, as an
/// open window merges settings into its own and would save a removed key back.
fn update_settings(view: &mut StoreView, patch: Map<String, Value>) {
    let settings = view.extra.entry("settings").or_insert_with(|| json!({}));
    if !settings.is_object() {
        *settings = json!({});
    }
    let Some(settings) = settings.as_object_mut() else {
        return;
    };
    settings.extend(patch);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> StoreView {
        StoreView::from_value(json!({
            "groups": [
                {"id": "g1", "name": "Web", "dir": null, "model": null, "worktree": false, "x": 1},
                {"id": "g2", "name": "Api"},
            ],
            "sessions": [
                {"id": "a", "name": "A", "cwd": "/w", "groupId": "g1", "muted": false, "keep": "me"},
                {"id": "b", "name": "B", "cwd": "/w", "groupId": "g1"},
                {"id": "c", "name": "C", "cwd": "/a", "groupId": "g2"},
                {"id": "d", "name": "D", "cwd": "/", "groupId": null},
            ],
            "settings": {"chatByDefault": true},
            "rev": 7,
        }))
    }

    fn ids(v: &StoreView) -> Vec<&str> {
        v.sessions.iter().map(|s| s.id.as_str()).collect()
    }

    fn patch(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn a_session_patch_applies_whole_or_not_at_all() {
        let mut v = view();
        update_session(
            &mut v,
            "a",
            patch(json!({"name": "  New  ", "muted": true, "noSuspend": true, "wantYolo": true, "groupId": null})),
        )
        .unwrap();
        let a = &v.sessions[0];
        assert_eq!(a.name.as_deref(), Some("New"));
        assert_eq!(a.group_id, None);
        assert_eq!(a.extra["muted"], json!(true));
        assert_eq!(a.extra["noSuspend"], json!(true));
        assert_eq!(a.extra["wantYolo"], json!(true));
        assert_eq!(a.extra["keep"], json!("me"));

        for bad in [
            json!({"name": "ok", "cwd": "/x"}),
            json!({"name": "  "}),
            json!({"muted": "yes"}),
            json!({"wantYolo": 1}),
            json!({"groupId": "nope"}),
        ] {
            assert!(update_session(&mut v, "b", patch(bad)).is_err());
            assert_eq!(v.sessions[1].name.as_deref(), Some("B"));
        }
        assert!(update_session(&mut v, "zz", patch(json!({}))).is_err());
    }

    #[test]
    fn a_session_moves_before_another_or_to_the_end_of_its_group() {
        let mut v = view();
        move_session(&mut v, "b", Some("g1".into()), Some("a")).unwrap();
        assert_eq!(ids(&v), ["b", "a", "c", "d"]);
        move_session(&mut v, "b", Some("g2".into()), None).unwrap();
        assert_eq!(ids(&v), ["a", "c", "b", "d"]);
        assert_eq!(v.sessions[2].group_id.as_deref(), Some("g2"));
        move_session(&mut v, "a", None, None).unwrap();
        assert_eq!(ids(&v), ["c", "b", "d", "a"]);
        assert_eq!(v.sessions[3].group_id, None);
        // Into an empty group: last.
        v.groups
            .push(serde_json::from_value(json!({"id": "g3"})).unwrap());
        move_session(&mut v, "c", Some("g3".into()), None).unwrap();
        assert_eq!(ids(&v), ["b", "d", "a", "c"]);

        let before = ids(&v).join(",");
        assert!(move_session(&mut v, "b", Some("g1".into()), Some("d")).is_err());
        assert!(move_session(&mut v, "b", Some("nope".into()), None).is_err());
        assert!(move_session(&mut v, "b", None, Some("b")).is_err());
        assert!(move_session(&mut v, "b", None, Some("zz")).is_err());
        assert_eq!(ids(&v).join(","), before);
    }

    #[test]
    fn a_recent_folder_is_forgotten() {
        let mut v = view();
        forget_recent_dir(&mut v, "/a");
        v.extra.insert("recentDirs".into(), json!(["/a", "/b"]));
        forget_recent_dir(&mut v, "/a");
        forget_recent_dir(&mut v, "/zz");
        assert_eq!(v.extra["recentDirs"], json!(["/b"]));
    }

    #[test]
    fn a_new_group_gets_a_unique_name_and_the_window_defaults() {
        let mut v = view();
        let g = create_group(&mut v, "n1".into(), Some(" Web ".into()), None).unwrap();
        assert_eq!(g["name"], "Web 2");
        assert_eq!(g["namePrefix"], "");
        let g = create_group(&mut v, "n2".into(), Some("Web".into()), Some("/w".into())).unwrap();
        assert_eq!(g["name"], "Web 3");
        assert_eq!(g["dir"], "/w");
        let g = create_group(&mut v, "n3".into(), None, None).unwrap();
        assert_eq!(g["name"], "New group");
        let saved = serde_json::to_value(&v).unwrap();
        assert_eq!(saved["groups"][4]["worktree"], json!(false));
        assert_eq!(saved["groups"][4]["model"], Value::Null);
    }

    #[test]
    fn a_group_patch_checks_each_field() {
        let mut v = view();
        update_group(
            &mut v,
            "g1",
            patch(
                json!({"name": "Front", "dir": "/w", "model": "opus", "namePrefix": "fe: ",
                         "worktree": true, "collapsed": true}),
            ),
        )
        .unwrap();
        let saved = serde_json::to_value(&v).unwrap();
        let g = &saved["groups"][0];
        assert_eq!(g["name"], "Front");
        assert_eq!(g["dir"], "/w");
        assert_eq!(g["model"], "opus");
        assert_eq!(g["namePrefix"], "fe: ");
        assert_eq!(g["worktree"], true);
        assert_eq!(g["x"], 1);
        update_group(&mut v, "g1", patch(json!({"dir": null, "model": null}))).unwrap();
        assert_eq!(v.groups[0].dir, None);
        for bad in [
            json!({"id": "x"}),
            json!({"model": 3}),
            json!({"namePrefix": null}),
            json!({"collapsed": 1}),
            json!({"dir": 5}),
        ] {
            assert!(update_group(&mut v, "g1", patch(bad)).is_err());
        }
        assert_eq!(v.groups[0].name.as_deref(), Some("Front"));
    }

    #[test]
    fn groups_reorder_and_delete_ungroups_their_sessions() {
        let mut v = view();
        move_group(&mut v, "g2", Some("g1")).unwrap();
        assert_eq!(v.groups[0].id, "g2");
        move_group(&mut v, "g2", None).unwrap();
        assert_eq!(v.groups[1].id, "g2");
        assert!(move_group(&mut v, "g2", Some("g2")).is_err());
        assert!(move_group(&mut v, "g2", Some("zz")).is_err());
        assert_eq!(v.groups[1].id, "g2");

        delete_group(&mut v, "g1").unwrap();
        assert_eq!(v.groups.len(), 1);
        assert_eq!(ids(&v), ["a", "b", "c", "d"]);
        assert!(v.sessions[..2].iter().all(|s| s.group_id.is_none()));
        assert_eq!(v.sessions[2].group_id.as_deref(), Some("g2"));
        assert!(delete_group(&mut v, "g1").is_err());
    }

    #[test]
    fn settings_merge_shallowly() {
        let mut v = view();
        update_settings(
            &mut v,
            patch(json!({"theme": "dark", "chatByDefault": false})),
        );
        assert_eq!(
            v.extra["settings"],
            json!({"theme": "dark", "chatByDefault": false})
        );
        let mut empty = StoreView::default();
        update_settings(&mut empty, patch(json!({"a": 1})));
        assert_eq!(empty.extra["settings"], json!({"a": 1}));
    }
}
