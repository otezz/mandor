//! The app as a page of a browser, without the browser.

use mandor_ui::app::{App, Shown};
use mandor_ui::{demo, views};
use rune::{Env, Key, KeyEvent, Mods, Runtime, Tx};

const URL: &str = "https://mandor.example/";

fn page(mut app: App, w: f32) -> Runtime<App> {
    app.in_page(URL.into(), w < 700.0);
    let mut rt = Runtime::new(app, views::root, (w, 800.0), Env::new(true, 1.0));
    rt.poll = Some(App::poll);
    rt.hooks.on_url_change = Some(App::address_changed);
    rt.set_current_url(Some(URL));
    rest(&mut rt);
    rt
}

fn rest(rt: &mut Runtime<App>) {
    for _ in 0..3 {
        rt.frame(0.02);
    }
}

fn on_the_list() -> App {
    let mut app = demo::app();
    app.shown = Shown::List;
    app
}

#[test]
fn back_leads_from_a_session_to_the_list_and_not_out_of_the_page() {
    let mut rt = page(on_the_list(), 390.0);
    assert!(rt.take_history_requests().is_empty());
    rt.state.open(demo::here("titles"));
    rest(&mut rt);
    assert_eq!(rt.take_history_requests().len(), 1);
    rt.notify_popstate(URL);
    rest(&mut rt);
    assert_eq!(rt.state.shown, Shown::List);
    assert!(rt.take_history_requests().is_empty());
    assert_eq!(rt.take_history_back_requests(), 0, "the browser went");
}

#[test]
fn the_button_for_the_list_takes_its_entry_away() {
    let mut rt = page(on_the_list(), 390.0);
    rt.state.open(demo::here("titles"));
    rest(&mut rt);
    rt.state.go_back();
    rest(&mut rt);
    assert_eq!(rt.take_history_back_requests(), 1);
    rt.notify_popstate(URL);
    rest(&mut rt);
    assert_eq!(rt.state.shown, Shown::List);
}

#[test]
fn back_closes_what_is_over_a_session_first() {
    let mut rt = page(on_the_list(), 390.0);
    rt.state.open(demo::here("titles"));
    rt.state.dialog = Some(demo::close());
    rest(&mut rt);
    rt.take_history_requests();
    rt.notify_popstate(URL);
    rest(&mut rt);
    assert!(rt.state.dialog.is_none());
    assert_eq!(rt.state.shown, Shown::Session);
    assert_eq!(rt.take_history_requests().len(), 1, "for the next time");
}

#[test]
fn a_wide_page_leaves_back_to_the_browser() {
    let mut rt = page(on_the_list(), 1240.0);
    rt.state.open(demo::here("titles"));
    rest(&mut rt);
    assert!(rt.take_history_requests().is_empty());
}

#[test]
fn a_notification_opens_its_session() {
    let mut rt = page(on_the_list(), 390.0);
    rt.state.open_told("titles");
    assert_eq!(rt.state.current, Some(demo::here("titles")));
    assert_eq!(rt.state.shown, Shown::Session);
    rt.state.open_told("not-there");
    assert_eq!(rt.state.current, Some(demo::here("titles")));
}

#[test]
fn a_browser_hands_over_what_is_pasted_by_itself() {
    let ctrl = Mods {
        ctrl: true,
        ..Mods::NONE
    };
    let key = |c| KeyEvent {
        key: Key::Command(c),
        mods: ctrl,
    };
    let mut app = demo::terminal();
    assert!(app.terminal_typed(&key('v'), &mut Tx::default()));
    app.in_page(URL.into(), false);
    assert!(!app.terminal_typed(&key('v'), &mut Tx::default()));
    assert!(app.terminal_key(&key('v'), &mut Tx::default()), "a button");
    assert!(app.terminal_typed(&key('l'), &mut Tx::default()));
}

#[test]
fn an_address_can_ask_for_a_session() {
    let mut rt = page(on_the_list(), 390.0);
    rt.notify_popstate(&format!("{URL}#session=titles"));
    rest(&mut rt);
    assert_eq!(rt.state.current, Some(demo::here("titles")));
    assert_eq!(rt.state.shown, Shown::Session);

    let mut app = on_the_list();
    app.in_page(format!("{URL}#session=config"), false);
    assert_eq!(app.current, Some(demo::here("config")));
}
