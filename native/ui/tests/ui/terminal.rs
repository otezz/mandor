//! Drives a terminal session without a window or a server.

use mandor_ui::app::{App, TERMINAL};
use mandor_ui::term::Emulator;
use mandor_ui::terminal::Terminal;
use mandor_ui::{demo, views};
use rune::{Env, Key, KeyEvent, Mods, Runtime, TouchPhase, WheelEvent};

fn window(app: App) -> Runtime<App> {
    let mut rt = Runtime::new(app, views::root, (1240.0, 800.0), Env::new(true, 1.0));
    for i in 0..4 {
        rt.frame(f64::from(i) * 0.02);
    }
    rt
}

fn size(rt: &Runtime<App>) -> (usize, usize) {
    rt.state.terminal().unwrap().size
}

#[test]
fn the_screen_fills_its_place() {
    let mut rt = window(demo::terminal());
    let (cols, rows) = size(&rt);
    assert!(cols > 90 && rows > 30, "{cols} x {rows}");
    assert!(rt.find("terminal-grid").is_some());
    assert!(rt.find("composer").is_none());
    rt.click("toggle-sidebar");
    rt.frame(0.1);
    rt.frame(0.2);
    assert!(size(&rt).0 > cols, "there is more room without the sidebar");
}

#[test]
fn it_takes_every_key_while_it_has_the_keyboard() {
    let mut rt = window(demo::terminal());
    rt.click(TERMINAL);
    rt.frame(0.02);
    assert!(rt.state.terminals.focused);
    for key in [Key::Tab, Key::Escape, Key::Up, Key::PageUp] {
        rt.key(key.into());
        rt.frame(0.02);
        assert!(rt.state.terminals.focused, "the key moved the keyboard");
    }
    assert!(rt.state.query.text.is_empty());
}

/// A terminal with far more lines than fit.
fn full() -> Runtime<App> {
    let mut app = demo::terminal();
    let mut t = Terminal::new(app.terminal_colors());
    for i in 0..200 {
        t.write(format!("line {i} {}\r\n", "word ".repeat(12)).as_bytes());
    }
    app.put_terminal(demo::here("stream"), t);
    window(app)
}

fn emulator(rt: &Runtime<App>) -> &Emulator {
    rt.state.terminal().unwrap().emulator()
}

#[test]
fn a_drag_selects_and_ctrl_c_copies_it() {
    let mut rt = full();
    let (x, y) = rt.find("terminal-grid").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_move(x - 150.0, y);
    rt.pointer_up(x - 150.0, y);
    rt.frame(0.1);
    let selected = emulator(&rt).selection_text().unwrap();
    assert!(selected.contains("word") && !selected.contains('\n'));
    rt.key(KeyEvent {
        key: Key::Command('c'),
        mods: Mods::CTRL.union(Mods::CMD),
    });
    rt.frame(0.12);
    assert_eq!(emulator(&rt).selection_text(), None);
}

#[test]
fn the_wheel_shows_what_scrolled_away() {
    let mut rt = full();
    let (x, y) = rt.find("terminal-grid").unwrap();
    assert!(rt.find("jump").is_none());
    rt.wheel_event(WheelEvent::new(0.0, 60.0).at(x, y));
    rt.frame(0.1);
    rt.frame(0.12);
    assert!(emulator(&rt).scrolled_back());
    assert!(rt.find("jump").is_some());
    rt.click("jump");
    rt.frame(0.14);
    assert!(!emulator(&rt).scrolled_back());
}

fn phone(mut app: App) -> Runtime<App> {
    app.on_phone();
    let mut rt = Runtime::new(app, views::root, (402.0, 874.0), Env::new(true, 1.0));
    for _ in 0..4 {
        rt.frame(0.02);
    }
    rt
}

/// Moves a finger, resting `held` seconds before it does.
fn finger(rt: &mut Runtime<App>, from: (f32, f32), to: (f32, f32), held: f64) {
    // So that it isn't the second tap of two.
    rt.frame(1.0);
    rt.touch(1, TouchPhase::Started, from.0, from.1, 0.0);
    rt.frame(held);
    let mut at = held;
    for step in 1..=8 {
        let part = step as f32 / 8.0;
        let (x, y) = (
            from.0 + (to.0 - from.0) * part,
            from.1 + (to.1 - from.1) * part,
        );
        at += 0.02;
        rt.touch(1, TouchPhase::Moved, x, y, at);
        rt.frame(0.02);
    }
    rt.touch(1, TouchPhase::Ended, to.0, to.1, at);
    rt.frame(0.02);
    rt.frame(0.02);
}

fn many_lines() -> App {
    let mut app = demo::terminal();
    let mut t = Terminal::new(app.terminal_colors());
    for i in 0..200 {
        t.write(format!("line {i} word word\r\n").as_bytes());
    }
    app.put_terminal(demo::here("stream"), t);
    app
}

#[test]
fn a_finger_scrolls_without_opening_the_keyboard_and_a_tap_opens_it() {
    let mut rt = phone(many_lines());
    finger(&mut rt, (150.0, 300.0), (150.0, 500.0), 0.0);
    assert!(emulator(&rt).scrolled_back());
    assert_eq!(emulator(&rt).selection_text(), None);
    assert!(!rt.state.terminals.focused);
    finger(&mut rt, (150.0, 300.0), (150.0, 300.0), 0.0);
    assert!(rt.state.terminals.focused);
    finger(&mut rt, (150.0, 300.0), (150.0, 400.0), 0.0);
    assert!(rt.state.terminals.focused, "scrolling leaves it open");
}

#[test]
fn a_held_finger_selects_words_and_a_key_copies_them() {
    let mut rt = phone(many_lines());
    assert!(rt.find("key-copy").is_none());
    finger(&mut rt, (30.0, 300.0), (30.0, 300.0), 0.7);
    assert_eq!(emulator(&rt).selection_text().as_deref(), Some("line"));
    assert!(!rt.state.terminals.focused);
    rt.click("key-copy");
    rt.frame(0.02);
    assert_eq!(emulator(&rt).selection_text(), None);
    assert!(rt.find("key-copy").is_none());
}

#[test]
fn the_extra_keys_leave_the_keyboard_as_it_is() {
    let mut rt = phone(many_lines());
    rt.click("key-down");
    rt.frame(0.02);
    assert!(!rt.state.terminals.focused);
    rt.click("key-keyboard");
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(rt.state.terminals.focused);
    rt.click("key-escape");
    rt.frame(0.02);
    assert!(rt.state.terminals.focused);
    rt.click("key-keyboard");
    rt.frame(0.02);
    assert!(!rt.state.terminals.focused);
}

#[test]
fn only_a_phone_has_the_extra_keys() {
    assert!(window(demo::terminal()).find("key-bar").is_none());
}

#[test]
fn the_edges_of_the_screen_stay_clear_at_any_size() {
    for zoom in [1.0, 1.5] {
        let mut app = demo::terminal();
        app.on_phone();
        app.zoom = zoom;
        let mut rt = Runtime::new(app, views::root, (402.0, 874.0), Env::new(true, 1.0));
        rt.set_safe_area([60.0, 0.0, 34.0, 0.0]);
        for _ in 0..4 {
            rt.frame(0.02);
        }
        let (_, y) = rt.find("key-keyboard").unwrap();
        let under = 874.0 - y * zoom - 24.0 * zoom;
        assert!((under - 34.0).abs() < 1.0, "{under} at {zoom}");
    }
}
