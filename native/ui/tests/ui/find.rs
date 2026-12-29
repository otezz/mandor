//! Looks for words in a conversation without a window.

use mandor_ui::app::{App, FIND, From, Shown, Target};
use mandor_ui::{demo, views};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn window(app: App) -> Runtime<App> {
    let size = if app.phone {
        (390.0, 800.0)
    } else {
        (1240.0, 700.0)
    };
    let mut rt = Runtime::new(app, views::root, size, Env::new(true, 1.0));
    rt.hooks.on_key_capture = Some(App::shortcut);
    rt.poll = Some(App::poll);
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<App>) {
    for _ in 0..15 {
        rt.frame(0.1);
    }
}

fn press(rt: &mut Runtime<App>, key: Key, mods: Mods) {
    let mut ev = KeyEvent::from(key);
    ev.mods = mods;
    rt.key(ev);
    settle(rt);
}

fn look_for(app: App, words: &str) -> Runtime<App> {
    let mut rt = window(app);
    press(&mut rt, Key::Command('f'), Mods::CTRL.union(Mods::CMD));
    assert!(rt.find(FIND).is_some());
    press(&mut rt, Key::Text(words.into()), Mods::NONE);
    rt
}

fn count(rt: &Runtime<App>) -> String {
    rt.state.find.as_ref().unwrap().count()
}

#[test]
fn what_is_found_comes_into_view() {
    let mut rt = look_for(demo::app(), "quiet_ms");
    assert!(
        !rt.state.find.as_ref().unwrap().hits.is_empty(),
        "{}",
        count(&rt)
    );
    let first = rt.state.find.as_ref().unwrap().at;
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_ne!(rt.state.find.as_ref().unwrap().at, first);
    press(&mut rt, Key::Enter, Mods::SHIFT);
    assert_eq!(rt.state.find.as_ref().unwrap().at, first);
    press(&mut rt, Key::Escape, Mods::NONE);
    assert!(rt.state.find.is_none());
}

#[test]
fn what_is_folded_away_is_unfolded_when_it_is_reached() {
    let mut rt = look_for(demo::app(), "watchdog(stream, reconnect)");
    let find = rt.state.find.as_ref().unwrap();
    let hit = find.hit().expect("a tool printed it").clone();
    assert!(!hit.folds.is_empty());
    let c = rt.state.conversation().unwrap();
    assert!(hit.folds.iter().all(|(row, first)| c.is_open(row, *first)));
    settle(&mut rt);
    assert!(rt.find(&hit.folds.last().unwrap().0).is_some(), "on screen");
}

#[test]
fn a_far_away_match_is_scrolled_to() {
    let mut rt = look_for(demo::long(300), "laptop sleeps, and");
    let find = rt.state.find.as_ref().unwrap();
    let (n, row) = (find.hits.len(), find.hits[0].entry);
    assert!(n > 1);
    rt.state.find.as_mut().unwrap().at = n - 1;
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(rt.state.find.as_ref().unwrap().hit().unwrap().entry, row);
    let c = rt.state.conversation().unwrap();
    let first = c.model.entries.iter().position(|e| e.id == row).unwrap();
    assert!(
        c.first_row <= first && first < c.first_row + 12,
        "{} {first}",
        c.first_row
    );
}

#[test]
fn nothing_found_says_so() {
    let rt = look_for(demo::app(), "xyzzy");
    assert_eq!(count(&rt), "Not found");
}

#[test]
fn looking_for_words_brings_the_conversation_back_from_behind_a_plan() {
    let mut rt = look_for(demo::plan(), "title");
    assert!(rt.find("plan-ask").is_none() && rt.find("rows").is_some());
    rt.click("flip-plan");
    settle(&mut rt);
    assert!(rt.state.find.is_none());
    assert!(rt.find("plan-ask").is_some(), "the plan, not put aside");
}

#[test]
fn a_phone_finds_from_the_menu_of_the_conversation() {
    let mut app = demo::app();
    app.phone = true;
    app.shown = Shown::Session;
    let mut rt = window(app);
    rt.click("session-menu");
    settle(&mut rt);
    rt.click("do-Find in conversation");
    settle(&mut rt);
    press(&mut rt, Key::Text("quiet_ms".into()), Mods::NONE);
    assert!(!rt.state.find.as_ref().unwrap().hits.is_empty());
    rt.click("close-find");
    settle(&mut rt);
    assert!(rt.state.find.is_none());
    press(&mut rt, Key::Text("typed".into()), Mods::NONE);
    assert_eq!(rt.state.draft_text().text, "", "nothing has the focus");
}

#[test]
fn the_menu_of_a_row_does_not_look_in_another_conversation() {
    let mut app = demo::app();
    let point = From::Point(20.0, 20.0);
    app.open_context(Target::Session(demo::here("titles")), point);
    let rt = window(app);
    assert!(rt.find("do-Rename").is_some());
    assert!(rt.find("do-Find in conversation").is_none());
}
