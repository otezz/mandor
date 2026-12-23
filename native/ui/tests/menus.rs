//! Drives the menus of sessions and groups without a window.

use mandor_ui::app::{App, Dialog, From, NAME, Target, Worktree};
use mandor_ui::sessions::{Place, PullRequest, SessionRef};
use mandor_ui::{demo, views};
use rune::{Env, Key, Runtime};

fn window(app: App) -> Runtime<App> {
    let mut rt = Runtime::new(app, views::root, (1240.0, 900.0), Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(0.02);
    rt
}

fn click(rt: &mut Runtime<App>, key: &str) {
    assert!(rt.find(key).is_some(), "no {key} on screen");
    rt.click(key);
    rt.frame(0.02);
    rt.frame(0.02);
}

fn right_click(rt: &mut Runtime<App>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key} on screen"));
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(0.02);
}

fn has(rt: &Runtime<App>, key: &str) -> bool {
    rt.find(key).is_some()
}

fn session(id: &str) -> SessionRef {
    SessionRef {
        place: Place::default(),
        id: id.into(),
    }
}

fn name(rt: &Runtime<App>) -> &str {
    match &rt.state.dialog {
        Some(Dialog::Rename(_, name) | Dialog::NewGroup(_, _, name)) => &name.text,
        _ => panic!("no name is asked for"),
    }
}

#[test]
fn a_right_click_opens_the_menu_of_that_row() {
    let mut rt = window(demo::app());
    right_click(&mut rt, "session---foot");
    let open = rt.state.context.as_ref().unwrap();
    assert_eq!(open.target, Target::Session(session("foot")));
    assert!(has(&rt, "do-Start session"), "it sleeps");
    assert!(!has(&rt, "do-Suspend"));
    rt.key(Key::Escape.into());
    rt.frame(0.02);
    assert!(rt.state.context.is_none());
    right_click(&mut rt, "session---titles");
    assert!(has(&rt, "do-Suspend"));
    assert!(has(&rt, "do-Restart session"));
}

#[test]
fn the_header_has_the_same_menu() {
    let mut rt = window(demo::app());
    click(&mut rt, "session---stream");
    click(&mut rt, "session-menu");
    let open = rt.state.context.as_ref().unwrap();
    assert_eq!(open.target, Target::Session(session("stream")));
    assert_eq!(open.from, From::Key("session-menu"));
    assert!(has(&rt, "do-Switch to terminal view"));
}

#[test]
fn a_session_elsewhere_has_no_editor_here() {
    let mut rt = window(demo::app());
    right_click(&mut rt, "session-studio--tiles");
    assert!(has(&rt, "do-Rename"));
    assert!(!has(&rt, "do-Open in editor"));
}

#[test]
fn its_pull_request_is_in_the_menu() {
    let mut app = demo::app();
    app.sections[0].list.sessions[0].pr = Some(PullRequest {
        pr_number: 12,
        pr_url: "https://example.com/12".into(),
    });
    let mut rt = window(app);
    right_click(&mut rt, "session---stream");
    assert!(has(&rt, "do-Open PR #12"));
}

#[test]
fn renaming_starts_from_the_old_name() {
    let mut rt = window(demo::app());
    right_click(&mut rt, "session---menu");
    click(&mut rt, "do-Rename");
    assert!(rt.state.context.is_none());
    assert_eq!(name(&rt), "Rename the export menu items");
    rt.key(Key::Text("Short".into()).into());
    rt.frame(0.02);
    assert_eq!(name(&rt), "Short", "all of it was selected");
    rt.key(Key::Enter.into());
    rt.frame(0.02);
    assert!(rt.state.dialog.is_none());
    assert!(!has(&rt, NAME));
}

#[test]
fn the_groups_come_after_the_session_menu() {
    let mut rt = window(demo::app());
    right_click(&mut rt, "session---stream");
    click(&mut rt, "do-Move to group");
    assert!(has(&rt, "move-harbor"));
    assert!(has(&rt, "move-"));
    assert!(!has(&rt, "do-Rename"));
    click(&mut rt, "do-New group");
    assert_eq!(name(&rt), "");
    click(&mut rt, "dialog-cancel");
    assert!(rt.state.dialog.is_none());
}

#[test]
fn groups_and_the_empty_list_have_menus() {
    let mut rt = window(demo::app());
    right_click(&mut rt, "group-//harbor");
    assert!(has(&rt, "do-Delete group"));
    click(&mut rt, "do-New session here");
    assert_eq!(rt.state.start.group.as_deref(), Some("harbor"));
    rt.key(Key::Escape.into());
    rt.frame(0.02);
    rt.secondary_down(120.0, 830.0);
    rt.secondary_up(120.0, 830.0);
    rt.frame(0.02);
    let open = rt.state.context.as_ref().unwrap();
    assert_eq!(open.target, Target::Group(Place::default(), None));
    assert!(has(&rt, "do-New group"));
    assert!(!has(&rt, "do-Delete group"));
}

fn closing(dirty: bool) -> Runtime<App> {
    let mut app = demo::app();
    app.dialog = Some(Dialog::Close {
        at: session("stream"),
        worktree: Some(Worktree {
            path: "/home/me/code/lumen-fix".into(),
            branch: Some("fix".into()),
            dirty,
        }),
        remove: false,
    });
    window(app)
}

#[test]
fn a_worktree_goes_only_when_asked_for() {
    let mut rt = closing(false);
    let removes = |rt: &Runtime<App>| matches!(&rt.state.dialog, Some(Dialog::Close { remove, .. }) if *remove);
    assert!(!removes(&rt));
    click(&mut rt, "close-worktree");
    assert!(removes(&rt));
}

#[test]
fn a_worktree_with_changes_stays() {
    let mut rt = closing(true);
    assert!(!has(&rt, "close-worktree"));
    click(&mut rt, "dialog-ok");
    assert!(rt.state.dialog.is_none());
}

#[test]
fn an_incognito_session_can_only_be_closed() {
    let mut app = demo::app();
    let own = app.sections[0].list.sessions.iter_mut();
    own.filter(|s| s.id == "stream").for_each(|s| {
        s.incognito = true;
        s.name_incognito();
    });
    app.open_context(
        Target::Session(demo::here("stream")),
        From::Point(20.0, 20.0),
    );
    let mut rt = window(app);
    assert!(rt.find("do-Close session").is_some());
    for gone in ["do-Rename", "do-Suspend", "do-Restart session"] {
        assert!(rt.find(gone).is_none(), "{gone}");
    }
    rt.click("do-Close session");
    rt.frame(0.02);
}
