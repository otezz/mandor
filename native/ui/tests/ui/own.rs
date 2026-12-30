//! Goes from one of the user's own messages to the next without a window.

use mandor_ui::app::App;
use mandor_ui::chat::Kind;
use mandor_ui::{demo, views};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn window(app: App, size: (f32, f32)) -> Runtime<App> {
    let mut rt = Runtime::new(app, views::root, size, Env::new(true, 1.0));
    rt.hooks.on_key_capture = Some(App::shortcut);
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<App>) {
    for _ in 0..10 {
        rt.frame(0.1);
    }
}

fn press(rt: &mut Runtime<App>, key: Key) {
    let mut ev = KeyEvent::from(key);
    ev.mods = Mods::ALT;
    rt.key(ev);
    settle(rt);
}

/// `Runtime::click` would first go back to the end.
fn click(rt: &mut Runtime<App>, key: &str) {
    let (x, y) = rt.find(key).expect(key);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn top(rt: &Runtime<App>) -> usize {
    rt.state.conversation().unwrap().first_row
}

fn own(rt: &Runtime<App>) -> Vec<usize> {
    let entries = &rt.state.conversation().unwrap().model.entries;
    let own = |i: &usize| matches!(entries[*i].kind, Kind::User { .. });
    (0..entries.len()).filter(own).collect()
}

fn goes_through_them(app: App, size: (f32, f32)) {
    let mut rt = window(app, size);
    let own = own(&rt);
    assert!(rt.find("own-before").is_none(), "at the end");
    press(&mut rt, Key::Up);
    let last = own.iter().rposition(|i| *i == top(&rt)).expect("at one");
    let near = &own[last - 5..=last];
    for i in near.iter().rev().skip(1) {
        click(&mut rt, "own-before");
        assert_eq!(top(&rt), *i);
    }
    for i in &near[1..] {
        click(&mut rt, "own-after");
        assert_eq!(top(&rt), *i);
    }
    for _ in last..own.len() {
        press(&mut rt, Key::Down);
    }
    assert!(rt.state.conversation().unwrap().at_bottom);
}

#[test]
fn it_goes_through_your_own_messages_and_back_to_the_end() {
    goes_through_them(demo::long(30), (1240.0, 700.0));
}

#[test]
fn a_phone_does_too() {
    let mut app = demo::long(30);
    app.on_phone();
    app.shown = mandor_ui::app::Shown::Session;
    goes_through_them(app, (393.0, 800.0));
}

#[test]
fn before_the_first_one_is_the_start() {
    let mut rt = window(demo::long(3), (1240.0, 700.0));
    for _ in 0..own(&rt).len() + 2 {
        press(&mut rt, Key::Up);
    }
    assert_eq!(top(&rt), 0);
}

#[test]
fn it_stays_there_while_claude_goes_on() {
    let mut rt = window(demo::long(5), (1240.0, 700.0));
    press(&mut rt, Key::Up);
    let at = top(&rt);
    let entries = &mut rt.state.conversation_mut().unwrap().model.entries;
    let mut more = entries[at + 1].clone();
    more.id = entries.iter().map(|e| e.id).max().unwrap() + 1;
    entries.push(more);
    rt.invalidate();
    settle(&mut rt);
    assert_eq!(top(&rt), at);
}
