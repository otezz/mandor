//! Drives the sidebar without a window.

use mandor_ui::app::{App, Menu, Shared, Shown, Target};
use mandor_ui::sessions::Edge;
use mandor_ui::style::TITLEBAR_H;
use mandor_ui::{components, demo, views};
use rune::{ChromeInsets, Env, Key, Runtime, TouchPhase};

fn window(width: f32) -> Runtime<App> {
    showing(demo::app(), width)
}

fn showing(app: App, width: f32) -> Runtime<App> {
    let mut rt = Runtime::new(app, views::root, (width, 800.0), Env::new(true, 1.0));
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
fn pinned_sessions_show_it_whether_they_run_or_not() {
    let rt = window(1240.0);
    let pinned = |i| match i {
        mandor_ui::sessions::Item::Session(s) if s.pinned => Some(s.at.id),
        _ => None,
    };
    let pinned: Vec<_> = rt.state.items().into_iter().filter_map(pinned).collect();
    assert_eq!(pinned, ["stream", "foot"]);
    assert!(has(&rt, "pin"));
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
fn a_search_follows_a_word_that_is_still_composed() {
    let mut rt = window(1240.0);
    click(&mut rt, "search");
    rt.ime(rune::Ime::Preedit(
        "export".into(),
        Some((6, 6)),
        Vec::new(),
    ));
    rt.frame(0.02);
    assert!(has(&rt, "session---menu") && has(&rt, "clear-search"));
    assert!(!has(&rt, "session---stream"));
}

#[test]
fn the_search_is_cleared_with_its_button_too() {
    let mut rt = window(1240.0);
    click(&mut rt, "search");
    assert!(!has(&rt, "clear-search"), "nothing to clear");
    let write = |rt: &mut Runtime<App>, c: &str| {
        rt.key(Key::Text(c.into()).into());
        rt.frame(0.02);
    };
    write(&mut rt, "x");
    click(&mut rt, "clear-search");
    assert_eq!(rt.state.query.text, "");
    assert!(!has(&rt, "clear-search"));
    write(&mut rt, "y");
    assert_eq!(rt.state.query.text, "y", "one can go on typing");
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

/// Drags a row onto another one, at `down` from the middle of it, without letting go.
fn drag(rt: &mut Runtime<App>, from: &str, to: &str, down: f32) -> (f32, f32) {
    let (x, y) = rt.find(from).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_move(x, y + 8.0);
    rt.frame(0.02);
    let (x, y) = rt.find(to).unwrap();
    rt.pointer_move(x, y + down);
    rt.frame(0.02);
    (x, y + down)
}

#[test]
fn a_dragged_row_shows_where_it_lands() {
    let landing = |from: &str, to: &str, down: f32| {
        let mut rt = window(1240.0);
        let (x, y) = drag(&mut rt, from, to, down);
        let landing = rt.state.landing.as_ref().map(|(_, edge)| *edge);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.state.landing.is_none(), "the mark goes");
        assert!(rt.state.current != Some(demo::here("titles")), "no press");
        landing
    };
    let (one, other) = ("session---titles", "session---config");
    assert_eq!(landing(one, other, -6.0), Some(Edge::Above));
    assert_eq!(landing(one, other, 6.0), Some(Edge::Below));
    assert_eq!(landing(one, "group-//quill", 0.0), Some(Edge::Inside));
    assert_eq!(landing(one, "session-studio--tiles", 6.0), None);
    let (group, other) = ("group-//lumen", "group-//quill");
    assert_eq!(landing(group, other, 6.0), Some(Edge::Below));
    assert_eq!(landing(group, one, 6.0), None);
}

#[test]
fn the_sessions_that_need_you_are_listed_and_open() {
    let mut rt = window(1240.0);
    rt.click("attention");
    rt.frame(0.02);
    rt.frame(0.02);
    assert_eq!(rt.state.menu, Some(Menu::Attention));
    rt.click("attention-session---titles");
    rt.frame(0.02);
    assert_eq!(rt.state.menu, None);
    assert_eq!(rt.state.current, Some(demo::here("titles")));
}

#[test]
fn a_bell_stands_in_for_the_footer_when_the_sidebar_is_hidden() {
    let mut app = demo::app();
    app.sidebar_open = false;
    let mut rt = showing(app, 1240.0);
    rt.click("attention");
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(rt.find("attention-session---titles").is_some());
}

#[test]
fn a_lost_connection_is_said_across_the_window() {
    let mut app = demo::app();
    assert!(window(1240.0).find("banner").is_none());
    app.trouble = Some("Can't reach Mandor".into());
    let rt = showing(app, 1240.0);
    assert!(rt.find("banner").is_some());
    assert!(rt.find("attention").is_none());
}

#[test]
fn the_buttons_on_a_row_leave_its_pull_request_in_sight() {
    let rt = window(1240.0);
    let rect = |key: &str| {
        rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap()
            .rect
    };
    let (pr, suspend) = (rect("pr-stream"), rect("suspend-stream"));
    assert!(pr[0] + pr[2] <= suspend[0], "{pr:?} {suspend:?}");
}

#[test]
fn buttons_on_a_row_suspend_and_close_it() {
    let mut rt = window(1240.0);
    assert!(has(&rt, "suspend-titles"));
    assert!(!has(&rt, "suspend-foot"), "it doesn't run");
    assert!(has(&rt, "close-foot"));
    let on_screen = rt.state.current.clone();
    click(&mut rt, "suspend-titles");
    assert_eq!(rt.state.current, on_screen, "a press there opens nothing");
    click(&mut rt, "suspend-stream");
    assert_eq!(rt.state.current, Some(demo::here("config")), "the next");
    assert!(!has(&window(400.0), "close-foot"), "no room for them");
}

#[test]
fn a_machine_folds_and_starts_sessions() {
    let mut rt = window(1240.0);
    assert!(has(&rt, "session-studio--tiles"));
    click(&mut rt, "place-studio/");
    assert!(!has(&rt, "session-studio--tiles"));
    click(&mut rt, "place-studio/");
    assert!(has(&rt, "session-studio--tiles"));
}

#[test]
fn this_computer_folds_when_there_are_others() {
    let mut rt = window(1240.0);
    click(&mut rt, "place-/");
    assert!(!has(&rt, "session---stream") && !has(&rt, "session---foot"));
    assert!(has(&rt, "session-studio--tiles"));
    click(&mut rt, "place-/");
    assert!(has(&rt, "session---stream"));
    let mut alone = demo::app();
    alone.sections.truncate(1);
    let rt = showing(alone, 1240.0);
    assert!(!has(&rt, "place-/") && has(&rt, "session---stream"));
}

fn phone(app: App) -> Runtime<App> {
    let mut app = app;
    app.on_phone();
    let mut rt = showing(app, 393.0);
    rt.frame(0.02);
    rt
}

#[test]
fn a_phone_keeps_the_top_of_its_screen_for_the_sessions() {
    let mut rt = phone(demo::app());
    assert!(!has(&rt, "title-bar"));
    let y = |rt: &Runtime<App>, key: &str| rt.find(key).unwrap().1;
    assert_eq!(y(&rt, "new-session"), y(&rt, "resume-session"));
    assert!(y(&rt, "place-/") < 209.0);
    click(&mut rt, "session---titles");
    assert!(!has(&rt, "title-bar") && has(&rt, "attention"));
    assert!(y(&rt, "back") < 40.0);
}

#[test]
fn going_back_leads_to_the_list_from_a_session_and_from_the_settings() {
    let mut rt = phone(demo::app());
    click(&mut rt, "session---titles");
    rt.state.go_back();
    rt.invalidate();
    rt.frame(0.02);
    assert!(has(&rt, "sidebar"));
    click(&mut rt, "settings");
    assert!(has(&rt, "close-settings"));
    click(&mut rt, "close-settings");
    assert!(has(&rt, "sidebar") && rt.state.current.is_some());
}

/// Everything `view` shows is on the screen of a phone.
fn fits(view: fn(&App, &mut rune::Cx<App>) -> rune::El) {
    let mut rt = Runtime::new(demo::app(), view, (393.0, 800.0), Env::new(true, 1.0));
    rt.frame(0.0);
    for e in rt.elements() {
        assert!(
            e.rect[0] >= 0.0 && e.rect[0] + e.rect[2] <= 393.5,
            "{:?} {:?}",
            e.key,
            e.rect
        );
    }
}

const WORDS: &str = "<output-file>/tmp/some/long/path/without/a/place/to/break/0f0e/tasks.output</output-file> and more words than fit on one line of it";

#[test]
fn a_long_message_stays_on_a_phones_screen() {
    fits(|app, cx| {
        let ui = app.ui(cx.window_size().0);
        components::transcript_row(&ui, components::bubble(&ui, WORDS, Vec::new(), false))
    });
}

#[test]
fn passing_words_stay_on_a_phones_screen() {
    fits(|app, cx| {
        let ui = app.ui(cx.window_size().0);
        let screen = components::screen(&ui);
        screen
            .child(components::banner(&ui, WORDS, None))
            .child(components::toast(&ui, WORDS, true))
    });
}

#[test]
fn a_dialog_stays_above_a_phones_keyboard() {
    let mut app = demo::new_session();
    app.picking = Some(demo::picking());
    let mut rt = phone(app);
    rt.set_keyboard_inset(336.0);
    for _ in 0..60 {
        rt.frame(0.02);
    }
    let elements = rt.elements();
    let ok = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("dialog-ok"));
    let [_, y, _, h] = ok.unwrap().rect;
    assert!(y + h < 800.0 - 336.0, "{y}");
    let new = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("new-folder"));
    let inside = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("folder-path-field"));
    assert!(new.unwrap().rect[0] >= inside.unwrap().rect[0] - 0.5);
}

/// A phone, or a tablet when it is wide, that is given a text.
fn given(app: App, width: f32) -> Runtime<App> {
    let mut app = app;
    app.on_phone();
    let mut rt = showing(app, width);
    rt.state
        .share(Shared::new(None, Some("https://a.b"), vec![]));
    rt.invalidate();
    rt.frame(0.02);
    rt
}

#[test]
fn what_is_shared_goes_to_the_session_that_is_chosen() {
    for width in [390.0, 1240.0] {
        let mut app = demo::app();
        app.draft_text().insert("Look:");
        let mut rt = given(app, width);
        assert!(has(&rt, "shared"), "over the list, also from a session");
        click(&mut rt, "session---titles");
        assert_eq!(rt.state.current, Some(demo::here("titles")));
        assert_eq!(rt.state.shown, Shown::Session);
        assert_eq!(rt.state.draft_text().text, "https://a.b");
        assert!(rt.state.sharing().is_none(), "only once");
        rt.state.open_chosen(demo::here("stream"));
        assert_eq!(rt.state.draft_text().text, "Look:");
    }
}

#[test]
fn a_shared_text_comes_after_what_is_written() {
    let mut app = demo::app();
    app.draft_text().insert("Look:");
    let mut rt = given(app, 390.0);
    click(&mut rt, "session---stream");
    assert_eq!(rt.state.draft_text().text, "Look:\nhttps://a.b");
}

#[test]
fn sharing_waits_while_a_new_session_is_made_and_back_ends_it() {
    let mut rt = given(demo::app(), 390.0);
    click(&mut rt, "new-session");
    rt.state.go_back();
    rt.invalidate();
    rt.frame(0.02);
    assert!(has(&rt, "shared"), "back on the list");
    assert!(rt.state.can_step_back());
    rt.state.go_back();
    rt.invalidate();
    rt.frame(0.02);
    assert!(!has(&rt, "shared"));
    let mut rt = given(demo::app(), 390.0);
    click(&mut rt, "stop-sharing");
    assert!(!has(&rt, "shared") && has(&rt, "new-session"));
}

#[test]
fn something_shared_leaves_the_settings() {
    let mut app = demo::app();
    app.on_phone();
    app.open_settings();
    let rt = given(app, 390.0);
    assert!(has(&rt, "shared"));
}

#[test]
fn a_phone_held_sideways_hides_the_sidebar_and_brings_it_back() {
    let mut split = demo::split(2);
    split.on_phone();
    let mut alone = demo::app();
    alone.on_phone();
    for app in [alone, split] {
        let mut rt = showing(app, 900.0);
        assert!(has(&rt, "sessions"));
        click(&mut rt, "toggle-sidebar");
        assert!(!has(&rt, "sessions"));
        click(&mut rt, "toggle-sidebar");
        assert!(has(&rt, "sessions"));
    }
    let mut app = demo::app();
    app.on_phone();
    assert!(!has(&showing(app, 390.0), "toggle-sidebar"), "upright");
}

#[test]
fn something_shared_shows_a_hidden_sidebar() {
    let mut app = demo::app();
    app.sidebar_open = false;
    assert!(has(&given(app, 900.0), "shared"));
}

/// Holds a finger on a row until that has an effect, and returns where it is.
fn hold(rt: &mut Runtime<App>, key: &str) -> (f32, f32) {
    let (x, y) = rt.find(key).unwrap();
    rt.touch(1, TouchPhase::Started, x, y, 1.0);
    for _ in 0..40 {
        rt.frame(0.02);
    }
    (x, y)
}

#[test]
fn a_held_row_opens_its_menu_when_let_go() {
    let mut rt = phone(demo::app());
    let (x, y) = hold(&mut rt, "session---keys");
    rt.touch(1, TouchPhase::Ended, x, y, 2.0);
    rt.frame(0.02);
    let open = rt.state.context.as_ref().expect("its menu");
    assert_eq!(open.target, Target::Session(demo::here("keys")));
    assert_eq!(rt.state.shown, Shown::List, "it isn't opened as well");
}

#[test]
fn a_held_row_goes_where_the_finger_takes_it() {
    let mut rt = phone(demo::app());
    let (x, y) = hold(&mut rt, "session---keys");
    let to = rt.find("session---config").unwrap();
    for step in 1..=10 {
        let y = y + (to.1 - 8.0 - y) * step as f32 / 10.0;
        rt.touch(1, TouchPhase::Moved, x, y, 1.9 + step as f64 * 0.02);
        rt.frame(0.02);
    }
    let on = Target::Session(demo::here("config"));
    assert_eq!(rt.state.landing(&on), Some(Edge::Above));
    rt.touch(1, TouchPhase::Ended, x, to.1 - 8.0, 2.2);
    rt.frame(0.02);
    assert!(rt.state.landing.is_none() && rt.state.context.is_none());
    assert_eq!(rt.state.shown, Shown::List);
}

#[test]
fn a_quick_swipe_moves_no_row() {
    let mut rt = phone(demo::app());
    let (x, y) = rt.find("session---keys").unwrap();
    rt.touch(1, TouchPhase::Started, x, y, 1.0);
    for step in 1..=5 {
        let y = y - step as f32 * 30.0;
        rt.touch(1, TouchPhase::Moved, x, y, 1.0 + step as f64 * 0.016);
        rt.frame(0.016);
        assert!(rt.state.landing.is_none());
    }
    rt.touch(1, TouchPhase::Ended, x, y - 150.0, 1.1);
    rt.frame(0.02);
    assert!(rt.state.context.is_none() && rt.state.shown == Shown::List);
}

#[test]
fn a_phone_shows_the_limits_on_every_page() {
    let mut rt = phone(demo::with_limits(demo::app(), 73.0));
    assert!(has(&rt, "limits"), "over the sessions");
    click(&mut rt, "session---titles");
    assert!(has(&rt, "limits"), "over a conversation");
    let y = |rt: &Runtime<App>, key: &str| rt.find(key).unwrap().1;
    assert!(y(&rt, "limits") < y(&rt, "back"));
    click(&mut rt, "limits");
    assert_eq!(rt.state.menu, Some(Menu::Limits));
    rt.state.menu = None;
    rt.state.open_settings();
    rt.invalidate();
    rt.frame(0.02);
    assert!(has(&rt, "limits"), "over the settings");

    assert!(!has(&phone(demo::app()), "limits"), "unknown");
    let window = showing(demo::with_limits(demo::app(), 73.0), 1240.0);
    assert!(!has(&window, "limits"), "a window has them under its box");
}
