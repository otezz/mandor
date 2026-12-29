//! Drives the menus of sessions and groups without a window.

use mandor_ui::app::{App, Confirm, Dialog, From, NAME, NAME_HERE, Target, Worktree};
use mandor_ui::sessions::{Place, PullRequest, SessionRef};
use mandor_ui::settings::Line;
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
    assert!(has(&rt, "do-Resume session"), "it sleeps");
    assert!(!has(&rt, "do-Suspend"));
    rt.key(Key::Escape.into());
    rt.frame(0.02);
    assert!(rt.state.context.is_none());
    right_click(&mut rt, "session---titles");
    assert!(has(&rt, "do-Suspend"));
    assert!(has(&rt, "do-Restart session"));
}

#[test]
fn the_row_whose_menu_is_open_stands_out() {
    let mut rt = window(demo::app());
    let titles = Target::Session(session("titles"));
    assert!(!rt.state.menu_is_at(&titles));
    right_click(&mut rt, "session---titles");
    assert!(rt.state.menu_is_at(&titles));
    assert!(!rt.state.menu_is_at(&Target::Session(session("stream"))));
    rt.key(Key::Escape.into());
    rt.frame(0.02);
    assert!(!rt.state.menu_is_at(&titles));
    click(&mut rt, "session-menu");
    let current = Target::Session(rt.state.current.clone().unwrap());
    assert!(!rt.state.menu_is_at(&current), "it is the header's");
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
    assert!(!has(&rt, "do-Open folder in"));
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

fn naming(rt: &Runtime<App>) -> Option<&str> {
    let renaming = rt.state.renaming.as_ref();
    renaming.map(|(_, name)| name.text.as_str())
}

fn press(rt: &mut Runtime<App>, key: Key) {
    rt.key(key.into());
    rt.frame(0.02);
    rt.frame(0.02);
}

#[test]
fn renaming_happens_in_the_row() {
    let mut rt = window(demo::app());
    right_click(&mut rt, "session---menu");
    click(&mut rt, "do-Rename");
    assert!(rt.state.context.is_none() && rt.state.dialog.is_none());
    assert_eq!(naming(&rt), Some("Rename the export menu items"));
    assert!(has(&rt, NAME_HERE) && !has(&rt, "session---menu"));
    press(&mut rt, Key::Text("Short".into()));
    assert_eq!(naming(&rt), Some("Short"), "all of it was selected");
    press(&mut rt, Key::Enter);
    assert_eq!(naming(&rt), None);
    assert!(has(&rt, "session---menu"));
}

#[test]
fn a_double_press_names_and_escape_leaves_it() {
    let mut rt = window(demo::app());
    let (x, y) = rt.find("session---menu").unwrap();
    for _ in 0..2 {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
    }
    rt.frame(0.02);
    assert_eq!(naming(&rt), Some("Rename the export menu items"));
    press(&mut rt, Key::Escape);
    assert_eq!(naming(&rt), None);
}

#[test]
fn f2_names_what_the_pointer_is_on() {
    let mut rt = window(demo::app());
    rt.hooks.on_key_capture = Some(App::shortcut);
    press(&mut rt, Key::Function(2));
    assert_eq!(naming(&rt), Some("Fix flaky reconnect in the event stream"));
    press(&mut rt, Key::Escape);
    let (x, y) = rt.find("group-//harbor").unwrap();
    rt.pointer_move(x, y);
    rt.frame(0.02);
    press(&mut rt, Key::Function(2));
    assert_eq!(naming(&rt), Some("harbor"));
}

#[test]
fn without_the_sidebar_a_dialog_asks_for_the_name() {
    let mut app = demo::app();
    app.sidebar_open = false;
    let mut rt = window(app);
    rt.hooks.on_key_capture = Some(App::shortcut);
    press(&mut rt, Key::Function(2));
    assert_eq!(name(&rt), "Fix flaky reconnect in the event stream");
    press(&mut rt, Key::Enter);
    assert!(rt.state.dialog.is_none() && !has(&rt, NAME));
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
fn a_group_offers_a_new_one_beside_it() {
    let mut rt = window(demo::app());
    right_click(&mut rt, "group-//harbor");
    click(&mut rt, "do-New group");
    match &rt.state.dialog {
        Some(Dialog::NewGroup(place, _, name)) => {
            assert_eq!(*place, Place::default());
            assert_eq!(name.text, "");
        }
        _ => panic!("no name is asked for"),
    }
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
fn an_incognito_session_has_only_what_needs_nothing_saved() {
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
    for there in [
        "do-Open folder in",
        "do-Copy session ID",
        "do-Enable remote control",
        "do-Close session",
    ] {
        assert!(has(&rt, there), "{there}");
    }
    for gone in ["do-Suspend", "do-Restart session", "do-Pin session"] {
        assert!(!has(&rt, gone), "{gone}");
    }
    click(&mut rt, "do-Rename");
    press(&mut rt, Key::Text("Secret".into()));
    press(&mut rt, Key::Enter);
    let (_, s) = rt.state.session(&demo::here("stream")).unwrap();
    assert_eq!(s.name, "Secret", "kept by this window");
}

#[test]
fn the_header_opens_the_folder_in_the_program_chosen_last() {
    let mut rt = window(demo::app());
    assert!(has(&rt, "open-editor") && has(&rt, "open-terminal"));
    let editor = |rt: &Runtime<App>| rt.state.program(Line::Editor).map(|p| p.name.clone());
    assert_eq!(editor(&rt).as_deref(), Some("VS Code"));
    for opens in ["open-programs", "session-path"] {
        click(&mut rt, opens);
        assert!(
            has(&rt, "open-in-code") && has(&rt, "do-Copy path"),
            "{opens}"
        );
        press(&mut rt, Key::Escape);
        assert!(rt.state.context.is_none(), "{opens}");
    }
    rt.state.set_pref("editorCommand", "own --wait".into());
    assert_eq!(editor(&rt), None);
    click(&mut rt, "open-programs");
    assert!(has(&rt, "open-in-own --wait"), "a command of one's own");
    press(&mut rt, Key::Escape);
    let own = "/usr/bin/code --new-window";
    rt.state.set_pref("editorCommand", own.into());
    assert_eq!(editor(&rt).as_deref(), Some("VS Code"));
    click(&mut rt, "open-programs");
    assert!(!has(&rt, "open-in-code"), "it would lose the user's flags");
    click(&mut rt, &format!("open-in-{own}"));
    assert_eq!(rt.state.prefs.string("editorCommand"), own);
    let mut far = demo::app();
    let studio = far
        .sections
        .iter()
        .find(|s| s.place.machine.is_some())
        .unwrap();
    let at = SessionRef {
        place: studio.place.clone(),
        id: studio.list.sessions[0].id.clone(),
    };
    far.open(at);
    let mut rt = window(far);
    assert!(!has(&rt, "open-editor"), "its folder is elsewhere");
    click(&mut rt, "session-path");
    assert!(has(&rt, "do-Copy path") && !has(&rt, "open-in-code"));
}

#[test]
fn a_sessions_menu_leads_to_the_programs_for_its_folder() {
    let mut rt = window(demo::app());
    right_click(&mut rt, "session---config");
    click(&mut rt, "do-Open folder in");
    let open = rt.state.context.as_ref().unwrap();
    assert_eq!(open.target, Target::Session(session("config")));
    assert!(has(&rt, "open-in-zed"));
    click(&mut rt, "do-Copy branch name");
    assert!(rt.state.context.is_none());
    assert_eq!(rt.state.said().unwrap().words, "Copied");
}

#[test]
fn the_restart_for_an_update_is_beside_the_settings() {
    let mut app = demo::app();
    let is_there = |rt: &Runtime<App>| has(rt, "update");
    assert!(!is_there(&window(demo::app())));
    app.update = true;
    let mut rt = window(app);
    click(&mut rt, "update");
    let asked = &rt.state.dialog;
    assert!(matches!(asked, Some(Dialog::Confirm(Confirm::Restart))));
}

#[test]
fn a_mandor_that_is_gone_can_be_started_from_here() {
    let lost = |own: bool, starting: bool| {
        let mut app = demo::app();
        app.trouble = Some("Can't reach Mandor".into());
        (app.own_mandor, app.starting) = (own, starting);
        window(app)
    };
    assert!(has(&lost(true, false), "start-mandor"));
    assert!(!has(&lost(true, true), "start-mandor"), "it is on its way");
    assert!(!has(&lost(false, false), "start-mandor"), "it is elsewhere");
}

#[test]
fn the_folder_is_easy_to_press_with_a_finger() {
    for (width, least, most) in [(402.0, 44.0, 56.0), (1240.0, 10.0, 30.0)] {
        let mut app = demo::app();
        app.open(demo::here("stream"));
        let env = Env::new(true, 1.0);
        let mut rt = Runtime::new(app, views::root, (width, 874.0), env);
        rt.frame(0.0);
        rt.frame(0.02);
        let elements = rt.elements();
        let path = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("session-path"));
        let [_, _, _, h] = path.unwrap().rect;
        assert!((least..=most).contains(&h), "{h} at {width}");
        rt.click("session-path");
        rt.frame(0.02);
        assert!(rt.state.context.is_some());
    }
}

#[test]
fn a_restart_can_wait_until_no_session_is_busy() {
    let asked = |when_idle: Option<bool>, busy: bool| {
        let mut app = demo::app();
        (app.update, app.when_idle) = (true, when_idle);
        for s in app.sections.iter_mut().flat_map(|s| &mut s.list.sessions) {
            if !busy {
                (s.status, s.waiting, s.background_tasks) = ("idle".into(), false, 0);
                s.incognito = false;
            }
        }
        let mut rt = window(app);
        click(&mut rt, "update");
        rt
    };
    assert!(!has(&asked(None, true), "dialog-wait"), "an older Mandor");
    assert!(!has(&asked(Some(false), false), "dialog-wait"));
    let mut rt = asked(Some(false), true);
    assert!(has(&rt, "dialog-ok") && has(&rt, "dialog-cancel"));
    click(&mut rt, "dialog-wait");
    assert!(rt.state.dialog.is_none());
    let mut rt = asked(Some(true), true);
    assert!(!has(&rt, "dialog-wait") && has(&rt, "dialog-cancel"));
    click(&mut rt, "dialog-no-wait");
    assert!(rt.state.dialog.is_none());
}

#[test]
fn a_restart_that_waits_shows_beside_the_settings() {
    let mut app = demo::app();
    app.when_idle = Some(true);
    assert!(has(&window(app), "update"));
}
