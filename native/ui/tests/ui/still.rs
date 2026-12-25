//! What comes and goes must not set what is next to it in motion.

use mandor_ui::app::App;
use mandor_ui::find::Find;
use mandor_ui::{demo, views};
use rune::{Env, Runtime};

/// Makes a change and takes it back. What has no key of its own is known by its position, so
/// that something in front of it has it taken for something else, and glide there.
fn stays_still(what: &str, app: App, there: impl Fn(&mut App), back: impl Fn(&mut App)) {
    let mut rt = Runtime::new(app, views::root, (1240.0, 800.0), Env::new(true, 1.0));
    rt.enable_key_warnings();
    for _ in 0..5 {
        rt.frame(0.05);
    }
    for change in [&there as &dyn Fn(&mut App), &back] {
        change(&mut rt.state);
        rt.invalidate();
        rt.frame(0.05);
        rt.frame(0.05);
    }
    let shifts = rt.key_warnings().unwrap_or_default();
    assert!(shifts.is_empty(), "{what}: {shifts:#?}");
}

fn scrolled(at_bottom: bool) -> impl Fn(&mut App) {
    move |a| a.set_at_bottom(&demo::here("stream"), at_bottom)
}

#[test]
fn the_jump_button_leaves_the_line_below_alone() {
    stays_still("jump button", demo::app(), scrolled(false), scrolled(true));
}

#[test]
fn the_find_bar_leaves_the_message_box_alone() {
    let open = |a: &mut App| a.find = Some(Find::default());
    stays_still("find bar", demo::app(), open, |a| a.find = None);
}

#[test]
fn a_file_leaves_the_text_alone() {
    let add = |a: &mut App| a.chats.draft.files.push("/tmp/notes.txt".into());
    stays_still("file", demo::app(), add, |a| a.chats.draft.files.clear());
}

#[test]
fn a_question_leaves_the_message_box_alone() {
    let mut app = demo::app();
    app.open(demo::here("titles"));
    let asks = app.conversation().unwrap().model.asks.clone();
    let clear = |a: &mut App| a.conversation_mut().unwrap().model.asks.clear();
    let ask = move |a: &mut App| a.conversation_mut().unwrap().model.asks = asks.clone();
    stays_still("question", app, clear, ask);
}
