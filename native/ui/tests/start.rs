//! Drives the new session page without a window.

use mandor_ui::app::{App, COMPOSER, Menu};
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
}

#[test]
fn the_page_opens_and_keeps_its_own_draft() {
    let mut rt = window(demo::app());
    click(&mut rt, "new-session");
    rt.frame(0.02);
    rt.key(Key::Text("later".into()).into());
    rt.frame(0.02);
    let typed = |rt: &Runtime<App>| rt.state.chats.draft.text.text.clone();
    assert_eq!(typed(&rt), "later", "the keyboard is in the box");
    click(&mut rt, "session---stream");
    assert_eq!(typed(&rt), "");
    click(&mut rt, "new-session");
    assert_eq!(typed(&rt), "later");
}

#[test]
fn pickers_change_how_it_starts() {
    let mut rt = window(demo::new_session());
    assert!(rt.find("earlier-e1").is_some());
    click(&mut rt, "pick-new-model");
    click(&mut rt, "item-Haiku-");
    assert_eq!(rt.state.start.model, "haiku");
    click(&mut rt, "pick-folder");
    click(&mut rt, "item-harbor-~/code/harbor");
    assert_eq!(rt.state.start.cwd, "/home/me/code/harbor");
    assert!(rt.find("earlier-e1").is_none(), "that was elsewhere");
    click(&mut rt, "pick-options");
    click(&mut rt, "option-worktree");
    click(&mut rt, "option-yolo");
    assert_eq!(rt.state.menu, Some(Menu::Options), "several can be set");
    rt.key(Key::Escape.into());
    rt.frame(0.02);
    let options = rt.state.start.options("");
    assert_eq!(
        (&options["worktree"], &options["yolo"]),
        (&true.into(), &true.into())
    );
}

#[test]
fn without_a_folder_it_asks_for_one() {
    let mut app = demo::new_session();
    app.start.cwd.clear();
    let mut rt = window(app);
    assert!(rt.find(COMPOSER).is_some());
    click(&mut rt, "pick-folder");
    assert!(rt.find("browse").is_some());
}

#[test]
fn a_folder_is_picked_in_the_browser() {
    let mut app = demo::new_session();
    app.start.folder = Some(demo::folder());
    let mut rt = window(app);
    assert!(rt.find("folder-/home/me/code/quill").is_some());
    click(&mut rt, "dialog-ok");
    assert_eq!(rt.state.start.cwd, "/home/me/code");
    assert!(rt.find("dialog").is_none());
}
