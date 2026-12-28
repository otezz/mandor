//! Approvals, shortcuts and zoom, driven without a window.

use mandor_ui::app::{App, COMPOSER, From, Only, Target};
use mandor_ui::sessions::Place;
use mandor_ui::settings::Section;
use mandor_ui::{demo, views};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

const CTRL: Mods = Mods::CTRL.union(Mods::CMD);

fn window(app: App) -> Runtime<App> {
    let mut rt = Runtime::new(app, views::root, (1240.0, 900.0), Env::new(true, 1.0));
    rt.hooks.on_key_capture = Some(App::shortcut);
    rt.frame(0.0);
    rt.frame(0.02);
    rt
}

fn press(rt: &mut Runtime<App>, key: Key, mods: Mods) {
    let mut ev = KeyEvent::from(key);
    ev.mods = mods;
    rt.key(ev);
    rt.frame(0.02);
    rt.frame(0.02);
}

#[test]
fn an_approval_is_over_everything_and_answered_once() {
    let mut app = demo::approval();
    app.dialog = Some(demo::close());
    let mut rt = window(app);
    assert!(rt.find("dialog-cancel").is_none());
    press(&mut rt, Key::Command(','), CTRL);
    assert!(rt.state.settings.is_none(), "it waits");
    rt.click("approval-deny");
    rt.frame(0.02);
    assert_eq!(rt.state.approvals.len(), 1, "too soon to have read it");
    rt.frame(0.6);
    rt.click("approval-deny");
    rt.frame(0.02);
    assert!(rt.state.approvals.is_empty());
    assert!(rt.find("dialog-cancel").is_some(), "the dialog under it");
}

#[test]
fn a_press_right_after_another_request_came_up_answers_nothing() {
    let mut app = demo::approval();
    let mut second = app.approvals[0].clone();
    (second.number, second.id) = (2, 2);
    app.approvals.push(second);
    let mut rt = window(app);
    rt.frame(0.6);
    let (x, y) = rt.find("approval-ok").unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(0.02);
    rt.state.approvals.remove(0);
    rt.invalidate();
    rt.frame(0.02);
    rt.frame(0.6);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.approvals.len(), 1, "it was pressed for the first");

    let mut third = rt.state.approvals[0].clone();
    (third.number, third.id) = (3, 3);
    rt.state.approvals = vec![third];
    rt.invalidate();
    rt.frame(0.02);
    rt.frame(0.02);
    rt.frame(0.3);
    rt.click("approval-ok");
    rt.frame(0.02);
    assert_eq!(rt.state.approvals.len(), 1, "too soon");
    rt.frame(0.3);
    rt.click("approval-ok");
    rt.frame(0.02);
    assert!(rt.state.approvals.is_empty());
}

#[test]
fn a_press_beside_an_approval_answers_nothing() {
    let mut rt = window(demo::approval());
    rt.pointer_move(5.0, 890.0);
    rt.pointer_down(5.0, 890.0);
    rt.pointer_up(5.0, 890.0);
    rt.frame(0.02);
    assert_eq!(rt.state.approvals.len(), 1);
}

#[test]
fn shortcuts_open_and_close() {
    let mut rt = window(demo::app());
    press(&mut rt, Key::Command(','), CTRL);
    assert!(rt.state.settings.is_some());
    press(&mut rt, Key::Escape, Mods::NONE);
    assert!(rt.state.settings.is_none());
    press(&mut rt, Key::Function(2), Mods::NONE);
    assert!(rt.state.renaming.take().is_some());
    press(&mut rt, Key::Command('b'), CTRL);
    assert!(!rt.state.sidebar_open);
}

#[test]
fn escape_closes_a_menu_of_the_settings_first() {
    let mut rt = window(demo::settings(Section::Appearance));
    rt.click("pick-theme");
    rt.frame(0.02);
    press(&mut rt, Key::Escape, Mods::NONE);
    assert_eq!(rt.state.menu, None);
    assert!(rt.state.settings.is_some());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn a_terminal_keeps_its_own_control_keys() {
    let mut rt = window(demo::terminal());
    press(&mut rt, Key::Command('b'), CTRL);
    assert!(rt.state.sidebar_open);
    press(&mut rt, Key::Command('='), CTRL);
    assert_eq!(rt.state.zoom, 1.1, "zoom is ours");
}

#[test]
fn zoom_makes_everything_larger() {
    let mut rt = window(demo::app());
    let before = rt.find("settings").unwrap();
    press(&mut rt, Key::Command('='), CTRL);
    assert_eq!(rt.state.zoom, 1.1);
    assert_ne!(rt.find("settings").unwrap(), before);
    press(&mut rt, Key::Command('0'), CTRL);
    assert_eq!(rt.state.zoom, 1.0);
}

fn focused(rt: &Runtime<App>) -> Option<String> {
    let all = rt.elements().into_iter();
    all.filter(|e| e.focused).find_map(|e| e.key)
}

#[test]
fn enter_on_an_approval_denies_it_and_gives_the_keyboard_back() {
    let mut rt = window(demo::app());
    rt.click(COMPOSER);
    rt.frame(0.02);
    let before = focused(&rt);
    assert!(before.is_some());
    rt.state.approvals = demo::approval().approvals;
    rt.invalidate();
    rt.frame(0.02);
    rt.frame(0.02);
    assert_eq!(focused(&rt).as_deref(), Some("approval-deny"));
    rt.frame(0.6);
    press(&mut rt, Key::Enter, Mods::NONE);
    assert!(rt.state.approvals.is_empty());
    assert_eq!(focused(&rt), before);
}

#[test]
fn the_keyboard_reaches_buttons_and_menus() {
    let mut rt = window(demo::settings(Section::Appearance));
    rt.click("pick-theme");
    rt.frame(0.02);
    rt.frame(0.02);
    press(&mut rt, Key::Down, Mods::NONE);
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(rt.state.menu, None);
    assert_eq!(rt.state.theme_id(), "neutral-light");
    press(&mut rt, Key::Escape, Mods::NONE);
    press(&mut rt, Key::Tab, Mods::NONE);
    assert!(focused(&rt).is_some());
}

#[test]
fn a_window_for_one_session_has_nothing_around_it() {
    let mut app = demo::app();
    app.current = None;
    app.limit_to(Only::Session(demo::here("titles")));
    app.open(demo::here("titles"));
    for width in [1240.0, 420.0] {
        let mut rt = Runtime::new(app, views::root, (width, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);
        for key in ["sidebar", "toggle-sidebar", "title-new-session", "back"] {
            assert!(rt.find(key).is_none(), "{key} at {width}");
        }
        assert!(rt.find("session-menu").is_some());
        app = rt.state;
    }
}

#[test]
fn every_window_can_have_a_colour() {
    let mut one = demo::app();
    one.limit_to(Only::Session(demo::here("titles")));
    for app in [demo::app(), one] {
        let mut rt = window(app);
        assert_eq!(rt.state.color, None);
        rt.click("window-color");
        rt.frame(0.02);
        rt.frame(0.02);
        rt.click("color-Blue");
        assert_eq!((rt.state.color, rt.state.menu), (Some(6), None));
        rt.frame(0.02);
        rt.frame(0.02);
        rt.click("window-color");
        rt.frame(0.02);
        rt.frame(0.02);
        rt.click("color-None");
        assert_eq!(rt.state.color, None);
    }
}

#[test]
fn sessions_and_machines_open_in_a_window_of_their_own() {
    let offers = |target: Target, key: &str| {
        let mut app = demo::app();
        app.open_context(target, From::Point(300.0, 300.0));
        window(app).find(key).is_some()
    };
    let session = Target::Session(demo::here("titles"));
    assert!(offers(session, "do-Open in a new window"));
    let place = |machine: Option<&str>| Place {
        machine: machine.map(str::to_owned),
        profile: None,
    };
    assert!(offers(
        Target::Group(place(Some("studio")), None),
        "do-own-window"
    ));
    assert!(!offers(Target::Group(place(None), None), "do-own-window"));
}

#[test]
fn a_phone_asks_which_mandor_to_talk_to() {
    let mut app = App::new(None);
    app.on_phone();
    app.connecting = Some(Default::default());
    let mut rt = Runtime::new(app, views::root, (393.0, 852.0), Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(0.02);
    assert!(rt.find("sidebar").is_none());
    rt.click("connect-url");
    rt.key(Key::Text("http://example.com".into()).into());
    rt.click("connect");
    rt.frame(0.02);
    let page = rt.state.connecting.as_ref().unwrap();
    assert!(page.trouble.contains("https") && !page.busy);
}

/// Android leaves the app when nothing in it listens for Back.
#[test]
fn android_asks_the_app_for_back_until_it_is_on_the_list() {
    let mut app = demo::app();
    app.on_phone();
    let mut rt = Runtime::new(app, views::root, (393.0, 852.0), Env::new(true, 1.0));
    rt.hooks.on_key_capture = Some(App::shortcut);
    // As Rune does it for Android: what listens may decline, and gets Escape then.
    let steps = |rt: &mut Runtime<App>| {
        let mut steps = 0;
        loop {
            rt.invalidate();
            rt.frame(0.02);
            let listens = rt.tree.walk_present().any(|i| {
                let handlers = rt.tree.node(i).handlers.get();
                handlers.is_some_and(|h| h.on_back_gesture.is_some())
            });
            if !listens {
                return steps;
            }
            rt.key(Key::Escape.into());
            steps += 1;
            assert!(steps < 9, "Back doesn't get out");
        }
    };
    rt.frame(0.0);
    assert_eq!(steps(&mut rt), 0, "the system leaves the app");
    rt.update(|a, _| a.open(demo::here("config")));
    assert_eq!(steps(&mut rt), 1);
    rt.update(|a, tx| a.new_session(Place::default(), None, tx));
    assert_eq!(steps(&mut rt), 1);
    rt.update(|a, _| a.open_settings());
    assert_eq!(steps(&mut rt), 1);
    rt.update(|a, _| {
        a.open_settings();
        a.show_section(Section::Machines);
        a.add_computer();
    });
    assert_eq!(steps(&mut rt), 3);
    assert!(rt.state.connecting.is_none() && rt.state.settings.is_none());
    rt.state.connecting = Some(Default::default());
    assert_eq!(steps(&mut rt), 0, "the first page has nothing behind it");
}

#[test]
fn back_on_a_phone_goes_to_the_list_and_never_stops_claude() {
    let mut app = demo::app();
    app.on_phone();
    app.open(demo::here("config"));
    assert!(app.is_busy());
    let mut rt = Runtime::new(app, views::root, (393.0, 852.0), Env::new(true, 1.0));
    rt.hooks.on_key_capture = Some(App::shortcut);
    let back = |rt: &mut Runtime<App>| {
        rt.key(Key::Escape.into());
        rt.frame(0.02);
    };
    rt.frame(0.0);
    rt.frame(0.02);
    rt.click("composer");
    rt.frame(0.02);
    rt.click("session-menu");
    rt.frame(0.02);
    back(&mut rt);
    assert!(rt.state.menu.is_none() && rt.state.context.is_none());
    assert!(rt.find("composer").is_some(), "only the menu closed");
    back(&mut rt);
    assert!(rt.find("composer").is_none() && rt.find("search").is_some());
    assert!(rt.state.current.is_some());
    let escape = Key::Escape.into();
    rt.update(|app, tx| {
        assert!(!app.shortcut(&escape, tx), "the system leaves the app");
    });
}
