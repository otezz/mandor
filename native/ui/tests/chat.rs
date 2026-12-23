//! Drives a conversation and its message box without a window.

use mandor_ui::app::{App, COMPOSER, Menu};
use mandor_ui::{demo, views};
use rune::{Env, Key, Runtime};

fn window(app: App) -> Runtime<App> {
    let mut rt = Runtime::new(app, views::root, (1240.0, 1500.0), Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(0.02);
    rt
}

fn click(rt: &mut Runtime<App>, key: &str) {
    assert!(rt.find(key).is_some(), "no {key} on screen");
    rt.click(key);
    rt.frame(0.02);
}

fn press(rt: &mut Runtime<App>, key: Key) {
    rt.key(key.into());
    rt.frame(0.02);
}

fn typed(rt: &Runtime<App>) -> &str {
    &rt.state.chats.draft.text.text
}

#[test]
fn tools_and_thoughts_unfold() {
    let mut rt = window(demo::app());
    assert!(rt.find("call-e1").is_none());
    click(&mut rt, "work-6");
    assert!(rt.find("call-e1").is_some());
    assert!(rt.find("diff").is_some(), "a small change shows at once");
    click(&mut rt, "call-e1");
    assert!(rt.find("diff").is_none());
    click(&mut rt, "work-6");
    assert!(rt.find("call-e1").is_none());
}

#[test]
fn a_draft_stays_with_its_session() {
    let mut rt = window(demo::app());
    click(&mut rt, COMPOSER);
    press(&mut rt, Key::Text("hello".into()));
    assert_eq!(typed(&rt), "hello");
    click(&mut rt, "session---config");
    assert_eq!(typed(&rt), "");
    click(&mut rt, "session---stream");
    assert_eq!(typed(&rt), "hello");
    press(&mut rt, Key::Enter);
    assert_eq!(typed(&rt), "hello", "nothing is lost without a server");
}

#[test]
fn up_goes_through_what_was_sent() {
    let mut rt = window(demo::app());
    click(&mut rt, COMPOSER);
    press(&mut rt, Key::Up);
    assert!(typed(&rt).starts_with("The event stream drops"));
    press(&mut rt, Key::Down);
    assert_eq!(typed(&rt), "");
    press(&mut rt, Key::Text("x".into()));
    press(&mut rt, Key::Up);
    assert_eq!(typed(&rt), "x");
}

#[test]
fn a_picker_opens_a_menu_that_changes_it() {
    let mut rt = window(demo::app());
    click(&mut rt, "pick-mode");
    assert_eq!(rt.state.menu, Some(Menu::Mode));
    click(&mut rt, "item-plan");
    assert_eq!(rt.state.menu, None);
    let mode = |rt: &Runtime<App>| rt.state.conversation().unwrap().model.info.mode.clone();
    assert_eq!(mode(&rt), "plan");
    click(&mut rt, "pick-mode");
    press(&mut rt, Key::Escape);
    assert_eq!((rt.state.menu, mode(&rt).as_str()), (None, "plan"));
}

#[test]
fn questions_come_one_at_a_time() {
    let mut rt = window(demo::question());
    click(&mut rt, "choice-1");
    let on_screen = |rt: &Runtime<App>| rt.state.conversation().unwrap().question().map(|q| q.1);
    assert_eq!(on_screen(&rt), Some(1));
    click(&mut rt, "choice-0");
    click(&mut rt, "choice-1");
    let picked = rt.state.conversation().unwrap().picked();
    assert_eq!(picked.as_deref(), Some("Desktop, Phone"));
    click(&mut rt, "answer-Done");
    assert_eq!(on_screen(&rt), None);
}

#[test]
fn a_request_can_be_answered() {
    let mut rt = window(demo::app());
    click(&mut rt, "session---titles");
    let answering = |rt: &Runtime<App>| rt.state.conversation().unwrap().model.asks[0].answering;
    assert!(!answering(&rt));
    click(&mut rt, "answer-Allow once");
    assert!(answering(&rt));
}

#[test]
fn a_queued_message_offers_its_actions() {
    let mut rt = window(demo::app());
    click(&mut rt, "session---config");
    assert!(rt.find("edit").is_some() && rt.find("send-now").is_some());
}
