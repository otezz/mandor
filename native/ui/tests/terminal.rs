//! Drives a terminal session without a window or a server.

use mandor_ui::app::{App, TERMINAL};
use mandor_ui::term::Emulator;
use mandor_ui::terminal::Terminal;
use mandor_ui::{demo, views};
use rune::{Env, Key, KeyEvent, Mods, Runtime, WheelEvent};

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
