//! Drives the sidebar without a window.

use mandor_ui::app::{App, Shown};
use mandor_ui::style::TITLEBAR_H;
use mandor_ui::{demo, views};
use rune::{ChromeInsets, Env, Key, Runtime};

fn window(width: f32) -> Runtime<App> {
    let mut rt = Runtime::new(
        demo::app(),
        views::root,
        (width, 800.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt
}

fn click(rt: &mut Runtime<App>, key: &str) {
    assert!(rt.find(key).is_some(), "no {key} on screen");
    rt.click(key);
    rt.frame(0.02);
}

fn has(rt: &Runtime<App>, key: &str) -> bool {
    rt.find(key).is_some()
}

#[test]
fn filters_change_the_rows() {
    let mut rt = window(1240.0);
    assert!(has(&rt, "session---foot"));
    click(&mut rt, "filter-Active");
    assert!(!has(&rt, "session---foot"));
    assert!(has(&rt, "session---titles"));
    click(&mut rt, "filter-Recent");
    assert!(has(&rt, "session---menu"));
    assert!(!has(&rt, "group-lumen"));
}

#[test]
fn a_group_folds_and_unfolds() {
    let mut rt = window(1240.0);
    let group = rt.state.items().into_iter().find_map(|i| match i {
        mandor_ui::sessions::Item::Group(g) => Some(format!("group-{}", g.key)),
        _ => None,
    });
    let group = group.unwrap();
    click(&mut rt, &group);
    assert!(!has(&rt, "session---stream"));
    click(&mut rt, &group);
    assert!(has(&rt, "session---stream"));
}

#[test]
fn a_row_opens_its_session_on_the_right_machine() {
    let mut rt = window(1240.0);
    click(&mut rt, "session-studio--tiles");
    let at = rt.state.current.clone().unwrap();
    assert_eq!(
        (at.id.as_str(), at.place.machine.as_deref()),
        ("tiles", Some("studio"))
    );
}

#[test]
fn searching_filters_and_escape_clears() {
    let mut rt = window(1240.0);
    click(&mut rt, "search");
    for c in ["e", "x", "p", "o", "r", "t"] {
        rt.key(Key::Text(c.into()).into());
        rt.frame(0.02);
    }
    assert_eq!(rt.state.query.text, "export");
    assert!(has(&rt, "session---menu"));
    assert!(!has(&rt, "session---stream"));
    rt.key(Key::Escape.into());
    rt.frame(0.02);
    assert_eq!(rt.state.query.text, "");
    assert!(has(&rt, "session---stream"));
}

#[test]
fn the_sidebar_hides_and_comes_back() {
    let mut rt = window(1240.0);
    click(&mut rt, "toggle-sidebar");
    assert!(!has(&rt, "sidebar"));
    assert!(has(&rt, "title-new-session"));
    click(&mut rt, "toggle-sidebar");
    assert!(has(&rt, "sidebar"));
}

#[test]
fn a_narrow_window_shows_the_list_or_the_session() {
    let mut rt = window(390.0);
    assert!(has(&rt, "sidebar") && !has(&rt, "main"));
    click(&mut rt, "session---titles");
    assert!(!has(&rt, "sidebar") && has(&rt, "main"));
    click(&mut rt, "back");
    assert_eq!(rt.state.shown, Shown::List);
    assert!(has(&rt, "sidebar"));
}

#[test]
fn the_title_bar_keeps_clear_of_the_window_buttons() {
    let mut rt = window(1240.0);
    let left = |rt: &Runtime<App>| rt.find("toggle-sidebar").unwrap().0;
    let before = left(&rt);
    rt.set_chrome_insets(ChromeInsets::new(74.0, 0.0, TITLEBAR_H));
    // It glides there.
    for _ in 0..60 {
        rt.frame(0.02);
    }
    assert!((left(&rt) - before - 74.0).abs() < 0.5);
}
