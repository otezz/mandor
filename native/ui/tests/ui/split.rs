//! Sessions side by side, driven without a window.

use mandor_ui::app::{App, COMPOSER, From, TERMINAL, Target, pane_key};
use mandor_ui::sessions::SessionRef;
use mandor_ui::{demo, views};
use rune::{Env, Key, KeyEvent, Runtime};

fn window(app: App) -> Runtime<App> {
    sized(app, (1440.0, 900.0))
}

fn sized(app: App, size: (f32, f32)) -> Runtime<App> {
    let mut rt = Runtime::new(app, views::root, size, Env::new(true, 1.0));
    rt.hooks.on_key_capture = Some(App::shortcut);
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<App>) {
    for _ in 0..5 {
        rt.frame(0.05);
    }
}

fn rect(rt: &Runtime<App>, at: &SessionRef) -> [f32; 4] {
    let key = pane_key(at);
    let own = |e: &&rune::ElementInfo| e.key.as_deref() == Some(&*key);
    rt.elements().iter().find(own).expect("on screen").rect
}

fn press_at(rt: &mut Runtime<App>, x: f32, y: f32) {
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    settle(rt);
    rt.pointer_up(x, y);
    settle(rt);
}

/// A press on the title of a session.
fn press_on(rt: &mut Runtime<App>, at: &SessionRef) {
    let [x, y, ..] = rect(rt, at);
    press_at(rt, x + 120.0, y + 28.0);
}

fn focused(rt: &Runtime<App>) -> Option<String> {
    let focused = |e: &rune::ElementInfo| e.focused.then(|| e.key.clone()).flatten();
    rt.elements()
        .iter()
        .find_map(focused)
        .map(|k| k.to_string())
}

fn write(rt: &mut Runtime<App>, words: &str) {
    rt.key(KeyEvent::from(Key::Text(words.into())));
    settle(rt);
}

fn draft(rt: &Runtime<App>) -> &str {
    &rt.state.chats.draft.text.text
}

#[test]
fn a_press_moves_to_the_session_and_each_keeps_its_draft() {
    let mut rt = window(demo::split(2));
    let (left, right) = (demo::here("stream"), demo::here("titles"));
    press_on(&mut rt, &right);
    assert_eq!(rt.state.current.as_ref(), Some(&right));
    assert_eq!(focused(&rt).as_deref(), Some(COMPOSER));
    write(&mut rt, "for the right");
    press_on(&mut rt, &left);
    assert_eq!((rt.state.current.as_ref(), draft(&rt)), (Some(&left), ""));
    write(&mut rt, "for the left");
    press_on(&mut rt, &right);
    assert_eq!(draft(&rt), "for the right");
    assert_eq!(rt.state.panes().len(), 2);
}

#[test]
fn an_answer_in_another_pane_goes_to_its_session() {
    let mut rt = window(demo::split(2));
    assert_eq!(rt.state.current, Some(demo::here("stream")));
    rt.click("answer-Allow once");
    settle(&mut rt);
    assert_eq!(rt.state.current, Some(demo::here("titles")));
}

#[test]
fn the_keyboard_reaches_another_pane_too() {
    let mut rt = window(demo::split(2));
    let other = pane_key(&demo::here("titles"));
    rt.state.focus_pane(&demo::here("titles"));
    rt.state.focus_pane(&demo::here("stream"));
    for _ in 0..80 {
        rt.key(KeyEvent::from(Key::Tab));
        settle(&mut rt);
        if focused(&rt).as_deref() == Some("answer-Deny") {
            break;
        }
    }
    assert_eq!(focused(&rt).as_deref(), Some("answer-Deny"), "in {other}");
    assert_eq!(rt.state.current, Some(demo::here("titles")));
}

/// What is said of the limits, from left to right.
fn limits(rt: &Runtime<App>) -> Vec<String> {
    let names = rt.elements().into_iter().filter_map(|e| e.text);
    let of_limits = |n: &String| n.starts_with("5h ") || n.starts_with("Week ");
    names.filter(of_limits).collect()
}

#[test]
fn each_pane_shows_the_limits_of_its_own_account() {
    let mut rt = window(demo::two_accounts());
    assert_eq!(limits(&rt), ["5h 51%", "Week 80%", "5h –", "Week 34%"]);
    let mut same = demo::with_limits(demo::split(2), 80.0);
    same.open(demo::here("titles"));
    rt = window(same);
    assert_eq!(limits(&rt), ["5h 51%", "Week 80%", "5h 51%", "Week 80%"]);
}

#[test]
fn a_terminal_among_them_gets_the_keyboard() {
    let mut rt = window(demo::split(4));
    press_on(&mut rt, &demo::here("proxy"));
    assert_eq!(rt.state.current, Some(demo::here("proxy")));
    assert_eq!(focused(&rt).as_deref(), Some(TERMINAL));
    let widths = rt.state.panes().iter().map(|at| rect(&rt, at)[2]);
    let widths: Vec<f32> = widths.collect();
    assert!(widths.iter().all(|w| (w - widths[0]).abs() < 1.0));
}

#[test]
fn panes_come_and_go_with_the_menu() {
    let mut rt = window(demo::app());
    let (first, other) = (demo::here("stream"), demo::here("titles"));
    let menu = |rt: &mut Runtime<App>, at: &SessionRef| {
        let target = Target::Session(at.clone());
        rt.state.open_context(target, From::Point(20.0, 20.0));
        rt.invalidate();
        settle(rt);
    };
    menu(&mut rt, &first);
    assert!(rt.find("do-Add to split view").is_none(), "it is on screen");
    rt.state.context = None;
    menu(&mut rt, &other);
    rt.click("do-Add to split view");
    settle(&mut rt);
    assert_eq!(rt.state.panes(), [first.clone(), other.clone()]);
    assert_eq!(rt.state.current.as_ref(), Some(&other));
    menu(&mut rt, &other);
    rt.click("do-Remove from split view");
    settle(&mut rt);
    assert_eq!(rt.state.panes(), std::slice::from_ref(&first));
    assert!(rt.state.split.is_empty());
}

#[test]
fn a_menu_over_another_pane_stays_with_its_session() {
    let mut rt = window(demo::split(2));
    let [x, y, ..] = rect(&rt, &demo::here("titles"));
    let target = Target::Session(demo::here("stream"));
    rt.state
        .open_context(target, From::Point(x + 50.0, y + 50.0));
    rt.invalidate();
    settle(&mut rt);
    press_at(&mut rt, x + 80.0, y + 70.0);
    assert_eq!(rt.state.current, Some(demo::here("stream")));
}

#[test]
fn a_group_is_tiled_and_another_session_ends_it() {
    let mut rt = window(demo::app());
    let place = Default::default();
    let panes = rt.state.group_panes(&place, "lumen");
    assert!((2..=4).contains(&panes.len()));
    rt.state.open_context(
        Target::Group(place, Some("lumen".into())),
        From::Point(20.0, 20.0),
    );
    rt.invalidate();
    settle(&mut rt);
    rt.click("do-Tile group");
    settle(&mut rt);
    assert_eq!(rt.state.panes(), panes);
    let sessions = &rt.state.sections[0].list.sessions;
    let outside = sessions
        .iter()
        .find(|s| !panes.iter().any(|p| p.id == s.id));
    let outside = demo::here(&outside.unwrap().id);
    rt.state.open(outside.clone());
    assert_eq!(rt.state.panes(), [outside]);
}

#[test]
fn the_narrow_window_shows_one() {
    let rt = sized(demo::split(3), (420.0, 800.0));
    assert!(rt.find(&pane_key(&demo::here("stream"))).is_some());
    assert!(rt.find(&pane_key(&demo::here("titles"))).is_none());
}
