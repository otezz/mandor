//! Drives the menu of a right click on text, without a window.

use mandor_ui::app::{App, COMPOSER};
use mandor_ui::{demo, views};
use rune::{AppSpec, Env, Key, Runtime, clipboard};

fn window() -> Runtime<App> {
    let spec = AppSpec::new("test", (1240.0, 1500.0), demo::app, views::root);
    let mut rt = rune::App::new(spec)
        .on_key_capture(App::shortcut)
        .on_popup_menu(App::open_text_menu)
        // The Mac would show a menu of its own.
        .in_window_popup_menus(true)
        .headless_runtime((1240.0, 1500.0), Env::new(true, 1.0));
    rt.enable_key_warnings();
    rt.frame(0.0);
    rt.frame(0.02);
    rt
}

fn settle(rt: &mut Runtime<App>) {
    rt.frame(0.02);
    rt.frame(0.02);
}

/// Where the user's first message is.
fn message(rt: &Runtime<App>) -> (f32, f32) {
    let entries = &rt.state.conversation().unwrap().model.entries;
    let (x, y) = rt.find(&format!("entry-{}", entries[0].id)).unwrap();
    // The bubble is at the right of its row, over the space to the next one.
    (x + 100.0, y - 8.0)
}

fn right_click(rt: &mut Runtime<App>, (x, y): (f32, f32)) {
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(rt);
}

fn click(rt: &mut Runtime<App>, key: &str) {
    rt.click(key);
    settle(rt);
}

#[test]
fn a_message_is_copied_whole() {
    let mut rt = window();
    let board = clipboard::memory();
    rt.use_clipboard(&board);
    let at = message(&rt);
    right_click(&mut rt, at);
    click(&mut rt, "text-copy-message");
    assert!(rt.find("text-menu").is_none());
    let copied = board.text().expect("something was copied");
    assert!(copied.starts_with("The event stream drops"), "{copied:?}");
    assert_eq!(rt.key_warnings().unwrap_or(&[]), [""; 0]);
}

#[test]
fn what_is_selected_is_copied() {
    let mut rt = window();
    let board = clipboard::memory();
    rt.use_clipboard(&board);
    let (x, y) = message(&rt);
    rt.pointer_down(x - 60.0, y);
    rt.pointer_move(x + 20.0, y);
    rt.pointer_up(x + 20.0, y);
    settle(&mut rt);
    right_click(&mut rt, (x, y));
    click(&mut rt, "text-copy");
    let copied = board.text().expect("something was copied");
    assert!(!copied.is_empty() && copied.len() < 40, "{copied:?}");
}

#[test]
fn escape_closes_it_and_the_next_one_opens() {
    let mut rt = window();
    let at = message(&rt);
    for _ in 0..2 {
        right_click(&mut rt, at);
        assert!(rt.find("text-menu").is_some());
        rt.key(Key::Escape.into());
        settle(&mut rt);
        assert!(rt.find("text-menu").is_none());
    }
}

#[test]
fn the_message_box_can_be_pasted_into() {
    let mut rt = window();
    let board = clipboard::memory();
    board.set_text("from elsewhere");
    rt.use_clipboard(&board);
    click(&mut rt, COMPOSER);
    let at = rt.find(COMPOSER).unwrap();
    right_click(&mut rt, at);
    click(&mut rt, "text-paste");
    assert_eq!(rt.state.chats.draft.text.text, "from elsewhere");
}

#[test]
fn a_selection_is_copied_at_once_when_wanted() {
    for wanted in [false, true] {
        let mut rt = window();
        rt.state.copy_on_select = wanted;
        let board = clipboard::memory();
        rt.use_clipboard(&board);
        let (x, y) = message(&rt);
        rt.pointer_down(x - 60.0, y);
        rt.pointer_move(x + 20.0, y);
        settle(&mut rt);
        assert_eq!(board.text(), None, "not while it is being made");
        rt.pointer_up(x + 20.0, y);
        settle(&mut rt);
        assert_eq!(board.text().is_some(), wanted);
    }
}
