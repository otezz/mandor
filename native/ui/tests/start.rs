//! Drives the page that starts a session and the dialog that resumes one, without a window.

use mandor_ui::app::{App, COMPOSER, Dialog, Joins, Menu, START_NAME};
use mandor_ui::{demo, views};
use rune::{Env, Key, Runtime, WheelEvent};

fn window_of(app: App, size: (f32, f32)) -> Runtime<App> {
    let mut rt = Runtime::new(app, views::root, size, Env::new(true, 1.0));
    rt.hooks.on_key_capture = Some(App::shortcut);
    rt.enable_key_warnings();
    rt.frame(0.0);
    rt.frame(0.02);
    rt
}

fn window(app: App) -> Runtime<App> {
    window_of(app, (1240.0, 900.0))
}

fn click(rt: &mut Runtime<App>, key: &str) {
    assert!(rt.find(key).is_some(), "no {key} on screen");
    rt.click(key);
    rt.frame(0.02);
    rt.frame(0.02);
}

fn typed(rt: &mut Runtime<App>, words: &str) {
    rt.key(Key::Text(words.into()).into());
    rt.frame(0.02);
}

#[test]
fn it_takes_the_place_of_the_session_and_leaves_it_alone() {
    let mut rt = window(demo::app());
    let before = rt.state.current.clone();
    assert!(before.is_some());
    click(&mut rt, "new-session");
    typed(&mut rt, "later");
    assert_eq!(
        rt.state.start.name.text, "later",
        "the name has the keyboard"
    );
    assert!(rt.find(COMPOSER).is_none());
    rt.key(Key::Escape.into());
    rt.frame(0.02);
    assert!(!rt.state.start.page && rt.find(COMPOSER).is_some());
    assert_eq!(rt.state.current, before);
    click(&mut rt, "new-session");
    assert_eq!(rt.state.start.name.text, "", "it starts afresh");
}

#[test]
fn its_fields_change_how_it_starts() {
    let mut rt = window(demo::new_session());
    assert!(rt.find("earlier-e1").is_some());
    click(&mut rt, "pick-new-model");
    click(&mut rt, "item-Haiku-");
    assert_eq!(rt.state.start.model, "haiku");
    click(&mut rt, "pick-folder");
    click(&mut rt, "item-harbor-~/code/harbor");
    assert_eq!(rt.state.start.cwd, "/home/me/code/harbor");
    assert!(rt.find("earlier-e1").is_none(), "that was elsewhere");
    assert!(rt.find("earlier-e4").is_some());
    click(&mut rt, "option-worktree");
    click(&mut rt, "option-yolo");
    let options = rt.state.start.options();
    assert_eq!(
        (&options["worktree"], &options["yolo"]),
        (&true.into(), &true.into())
    );
    assert_eq!(rt.key_warnings().unwrap_or(&[]), [""; 0]);
}

#[test]
fn escape_closes_its_menu_first() {
    let mut rt = window(demo::new_session());
    click(&mut rt, "pick-group");
    assert_eq!(rt.state.menu, Some(Menu::Group));
    rt.key(Key::Escape.into());
    rt.frame(0.02);
    assert!(rt.state.menu.is_none() && rt.state.start.page);
    rt.key(Key::Escape.into());
    rt.frame(0.02);
    assert!(!rt.state.start.page);
}

#[test]
fn a_session_or_the_settings_take_its_place() {
    let mut rt = window(demo::new_session());
    click(&mut rt, "session---config");
    assert!(!rt.state.start.page);
    rt.state.open_settings();
    rt.frame(0.02);
    click(&mut rt, "new-session");
    assert!(rt.state.settings.is_none() && rt.find(START_NAME).is_some());
    click(&mut rt, "close-start");
    assert!(rt.find(COMPOSER).is_some());
}

#[test]
fn without_a_folder_it_asks_for_one() {
    let mut app = demo::new_session();
    app.start.cwd.clear();
    let mut rt = window(app);
    assert!(rt.find("earlier-here").is_none());
    click(&mut rt, START_NAME);
    rt.key(Key::Enter.into());
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(rt.find("browse").is_some());
}

#[test]
fn a_folder_is_picked_in_the_browser() {
    let mut app = demo::new_session();
    app.picking = Some(demo::picking());
    let mut rt = window(app);
    assert!(rt.find("folder-/home/me/code/quill").is_some());
    click(&mut rt, "dialog-ok");
    assert_eq!(rt.state.start.cwd, "/home/me/code");
    assert!(rt.find(START_NAME).is_some(), "back on the page");
}

#[test]
fn any_earlier_session_can_be_found_to_resume() {
    let mut rt = window(demo::app());
    click(&mut rt, "resume-session");
    assert!(matches!(rt.state.dialog, Some(Dialog::Earlier)));
    rt.state.start.earlier = demo::resume().start.earlier;
    typed(&mut rt, "upload");
    assert_eq!(rt.state.start.query.text, "upload");
    assert!(rt.find("earlier-e4").is_some());
    assert!(rt.find("earlier-e1").is_none());
}

#[test]
fn it_can_be_used_in_a_low_window() {
    for size in [(1000.0, 480.0), (380.0, 640.0)] {
        let mut rt = window_of(demo::new_session(), size);
        rt.pointer_move(size.0 - 100.0, 300.0);
        rt.wheel_event(WheelEvent::new(0.0, -2000.0).at(size.0 - 100.0, 300.0));
        rt.frame(0.02);
        for _ in 0..30 {
            rt.frame(0.02);
        }
        let last = rt
            .find("earlier-e3")
            .expect("the last one, after scrolling");
        assert!(last.1 <= size.1, "{size:?}: {last:?}");
    }
}

#[test]
fn without_a_mandor_it_says_so_instead_of_offering_sessions() {
    let mut app = App::new(None);
    app.trouble = Some("Turn on Remote access".into());
    let rt = window(app);
    assert!(rt.find("note").is_some());
    assert!(rt.find("empty-new").is_none());
}

#[test]
fn with_nothing_open_both_ways_are_offered() {
    let mut rt = window(demo::nothing_open());
    assert!(rt.find("empty-resume").is_some());
    click(&mut rt, "empty-new");
    assert!(rt.state.start.page);
}

#[test]
fn a_path_can_be_written_and_a_folder_made() {
    let mut app = demo::new_session();
    app.picking = Some(demo::picking());
    let mut rt = window(app);
    click(&mut rt, "folder-path");
    typed(&mut rt, "/notes");
    assert_eq!(rt.state.typed_folder().text, "/home/me/code/notes");
    click(&mut rt, "new-folder");
    typed(&mut rt, "ideas");
    assert_eq!(rt.state.new_folder_name().text, "ideas");
    rt.key(Key::Escape.into());
    rt.frame(0.02);
    assert!(rt.state.picking.is_none() && rt.state.start.page);
}

#[test]
fn a_group_is_made_from_the_choice() {
    let mut rt = window(demo::new_session());
    click(&mut rt, "pick-group");
    click(&mut rt, "start-new-group");
    assert!(matches!(
        rt.state.dialog,
        Some(Dialog::NewGroup(_, Joins::Start, _))
    ));
}

#[test]
fn an_earlier_session_that_is_listed_is_gone_to() {
    let mut app = demo::resume();
    app.start.earlier.as_mut().unwrap()[0].id = "config".into();
    let mut rt = window(app);
    click(&mut rt, "earlier-config");
    assert_eq!(rt.state.current, Some(demo::here("config")));
    assert!(rt.state.dialog.is_none());
}
