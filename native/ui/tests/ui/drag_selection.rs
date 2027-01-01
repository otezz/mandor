//! Drags selected text out of a conversation, without a window.

use std::sync::Arc;

use mandor_ui::app::{App, COMPOSER};
use mandor_ui::chat::model::Kind;
use mandor_ui::components::{DRAG_CHIP, drag_chip};
use mandor_ui::pictures::dragged_chip;
use mandor_ui::{demo, views};
use rune::{AppSpec, DragImage, Env, Key, KeyEvent, Mods, PhysicalInput, Runtime, clipboard};

const PAGE: &str = "https://example.com/docs";
const BLOCKS: &str = "AAAA first words here.\n\n- BBBB in a list\n- CCCC with more\n\n> DDDD quoted\n\n| EEEE | FFFF |\n|---|---|\n| GGGG | HHHH |\n\n```rust\nfn IIII() {\n    jjjj();\n}\n```\n\nKKKK last words here.";

const CTRL: Mods = Mods::CTRL.union(Mods::CMD);

type At = (f32, f32);

fn window(app: fn() -> App, env: Env) -> Runtime<App> {
    let spec = AppSpec::new("test", (1240.0, 1500.0), app, views::root);
    let mut rt = rune::App::new(spec)
        .on_key_capture(App::shortcut)
        .on_popup_menu(App::open_text_menu)
        .in_window_popup_menus(true)
        .headless_runtime((1240.0, 1500.0), env);
    rt.set_os_drag(true);
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<App>) {
    for _ in 0..4 {
        rt.frame(0.02);
    }
}

fn reply(rt: &mut Runtime<App>, words: &str) {
    let entries = &mut rt.state.conversation_mut().unwrap().model.entries;
    let last = entries.iter_mut().rev().find_map(|e| match &mut e.kind {
        Kind::Reply { text, .. } => Some(text),
        _ => None,
    });
    *last.unwrap() = Arc::from(words);
    rt.invalidate();
    settle(rt);
}

fn replying(words: &str) -> Runtime<App> {
    let mut rt = window(demo::app, Env::new(true, 1.0));
    reply(&mut rt, words);
    rt
}

/// The first line of the last text that begins with `words`, `along` points from its start.
fn at(rt: &Runtime<App>, words: &str, along: f32) -> At {
    let elements = rt.elements();
    let mut found = elements.iter().rev();
    let found = found.find(|e| e.text.as_deref().is_some_and(|t| t.starts_with(words)));
    let [x, y, ..] = found.expect(words).rect;
    (x + along, y + 9.0)
}

fn click(rt: &mut Runtime<App>, (x, y): At) {
    rt.pointer_move(x, y);
    settle(rt);
    rt.pointer_down(x, y);
    rt.frame(0.01);
    rt.pointer_up(x, y);
    rt.frame(0.01);
}

fn select(rt: &mut Runtime<App>, from: At, to: At) -> String {
    rt.pointer_move(from.0, from.1);
    settle(rt);
    rt.pointer_down(from.0, from.1);
    for part in [0.3, 0.6, 1.0] {
        rt.pointer_move(
            from.0 + (to.0 - from.0) * part,
            from.1 + (to.1 - from.1) * part,
        );
        rt.frame(0.02);
    }
    rt.pointer_up(to.0, to.1);
    // Long enough for the next press not to be the second of two.
    rt.frame(1.0);
    settle(rt);
    rt.selected_text().expect("a selection")
}

fn press(rt: &mut Runtime<App>, (x, y): At) {
    rt.pointer_move(x, y);
    settle(rt);
    rt.pointer_down(x, y);
    rt.frame(0.02);
}

fn press_and_move(rt: &mut Runtime<App>, (x, y): At) {
    press(rt, (x, y));
    rt.pointer_move(x + 20.0, y);
    rt.frame(0.02);
}

/// What another program gets when the pointer goes there from `from`: the text and the address.
fn dragged_out(rt: &mut Runtime<App>, from: At) -> (Option<String>, Option<String>) {
    press(rt, from);
    rt.pointer_move(from.0 + 20.0, from.1);
    leave(rt, from.1)
}

fn leave(rt: &mut Runtime<App>, y: f32) -> (Option<String>, Option<String>) {
    rt.pointer_move(-20.0, y);
    let carried = rt.take_drag_out().map(|drag| drag.item);
    rt.pointer_up(-20.0, y);
    settle(rt);
    let words = |it: Option<&str>| it.map(str::to_owned);
    carried.map_or((None, None), |item| {
        (words(item.plain_text()), words(item.url_str()))
    })
}

fn copied(rt: &mut Runtime<App>) -> String {
    let board = clipboard::memory();
    rt.use_clipboard(&board);
    rt.key(KeyEvent {
        key: Key::Command('c'),
        mods: CTRL,
    });
    settle(rt);
    board.text().expect("something was copied").to_string()
}

fn with_shift(rt: &mut Runtime<App>, at: At) {
    rt.physical_input(PhysicalInput::Modifiers(Mods::SHIFT));
    click(rt, at);
    rt.physical_input(PhysicalInput::Modifiers(Mods::NONE));
}

#[test]
fn a_selection_over_any_kind_of_text_is_dragged_as_it_is_copied() {
    let mut rt = replying(BLOCKS);
    let (from, to) = (at(&rt, "AAAA", 50.0), at(&rt, "KKKK", 60.0));
    let selected = select(&mut rt, from, to);
    let copy = copied(&mut rt);
    for word in ["BBBB", "CCCC", "DDDD", "EEEE", "HHHH", "IIII", "KKKK"] {
        assert!(copy.contains(word), "{word} in {copy}");
    }
    for block in ["AAAA", "BBBB", "DDDD", "GGGG", "fn IIII", "KKKK"] {
        let along = if block == "AAAA" { 80.0 } else { 12.0 };
        let from = at(&rt, block, along);
        let (words, url) = dragged_out(&mut rt, from);
        assert_eq!(words.as_ref(), Some(&copy), "from {block}");
        assert_eq!(url, None);
        assert_eq!(rt.selected_text().as_ref(), Some(&selected), "it stays");
    }
}

#[test]
fn a_selection_that_reaches_out_of_sight_is_dragged_whole() {
    let mut rt = replying(&format!("{}AAAA the end.", "Some words.\n\n".repeat(2000)));
    let start = at(&rt, "AAAA", 30.0);
    click(&mut rt, start);
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: CTRL,
    });
    rt.frame(1.0);
    settle(&mut rt);
    let copy = copied(&mut rt);
    assert!(copy.len() > 20_000, "only {} bytes", copy.len());
    assert_eq!(dragged_out(&mut rt, start).0, Some(copy));
}

#[test]
fn clicks_on_a_selection_do_what_they_do_elsewhere() {
    let mut rt = replying(BLOCKS);
    let (from, to, on) = (
        at(&rt, "AAAA", 0.0),
        at(&rt, "KKKK", 60.0),
        at(&rt, "AAAA", 15.0),
    );
    for (clicks, selected) in [
        (1, None),
        (2, Some("AAAA")),
        (3, Some("AAAA first words here.")),
    ] {
        select(&mut rt, from, to);
        for _ in 0..clicks {
            click(&mut rt, on);
        }
        settle(&mut rt);
        let now = rt.selected_text();
        assert_eq!(now.as_deref().map(str::trim_end), selected, "{clicks}");
        rt.frame(1.0);
    }
}

#[test]
fn a_drag_beside_the_selection_selects() {
    let mut rt = replying(BLOCKS);
    let (a, k) = (at(&rt, "AAAA", 0.0), at(&rt, "KKKK", 2.0));
    select(&mut rt, a, (a.0 + 60.0, a.1));
    let now = select(&mut rt, k, (k.0 + 40.0, k.1));
    assert!(now.starts_with("KKK"), "{now}");
    assert!(rt.take_drag_out().is_none());
}

#[test]
fn shift_and_click_changes_the_selection() {
    let mut rt = replying(BLOCKS);
    let (a, b, k) = (
        at(&rt, "AAAA", 0.0),
        at(&rt, "BBBB", 30.0),
        at(&rt, "KKKK", 60.0),
    );
    select(&mut rt, a, b);
    with_shift(&mut rt, k);
    let more = rt.selected_text().unwrap();
    assert!(more.starts_with("AAAA") && more.contains("KKK"), "{more}");
    rt.frame(1.0);
    with_shift(&mut rt, b);
    let less = rt.selected_text().unwrap();
    assert!(less.starts_with("AAAA") && !less.contains("CCCC"), "{less}");
}

#[test]
fn a_right_click_on_the_selection_keeps_and_copies_it() {
    let mut rt = replying(BLOCKS);
    let (a, b) = (at(&rt, "AAAA", 0.0), at(&rt, "BBBB", 30.0));
    let selected = select(&mut rt, a, b);
    let board = clipboard::memory();
    rt.use_clipboard(&board);
    rt.secondary_down(a.0 + 20.0, a.1);
    rt.secondary_up(a.0 + 20.0, a.1);
    settle(&mut rt);
    rt.click("text-copy");
    settle(&mut rt);
    assert_eq!(*board.text().unwrap(), selected);
}

#[test]
fn a_link_in_the_selection_is_dragged_with_it() {
    for source in [
        format!("AAAA before [the documents]({PAGE}) and after"),
        format!("- AAAA before [the documents]({PAGE}) and after"),
        format!("> AAAA before [the documents]({PAGE}) and after"),
        format!("AAAA before {PAGE} and after"),
    ] {
        let mut rt = replying(&source);
        let link = rt.find(PAGE).expect("the link");
        let start = at(&rt, "AAAA", 0.0);
        let selected = select(&mut rt, start, (start.0 + 500.0, start.1));
        let carried = dragged_out(&mut rt, link);
        assert_eq!(carried, (Some(selected.clone()), None), "{source}");
        assert_eq!(rt.selected_text(), Some(selected), "it stays");

        click(&mut rt, link);
        settle(&mut rt);
        assert_eq!(rt.take_url_requests(), [PAGE], "a click opens it");
        rt.frame(1.0);
        let carried = dragged_out(&mut rt, link);
        assert_eq!(carried.1.as_deref(), Some(PAGE), "and it drags again");
    }
}

#[test]
fn the_rest_of_a_link_selected_in_part_is_still_a_link() {
    let mut rt = replying(&format!("AAAA [WWWWWWWWWWWWWWWWWWWW]({PAGE})"));
    let (x, y) = rt.find(PAGE).expect("the link");
    let start = at(&rt, "AAAA", 0.0);
    let selected = select(&mut rt, start, (x, y));
    let carried = dragged_out(&mut rt, (x + 30.0, y));
    assert_eq!(carried.1.as_deref(), Some(PAGE));
    let start = at(&rt, "AAAA", 0.0);
    let again = select(&mut rt, start, (x, y));
    assert_eq!(again, selected);
    assert_eq!(dragged_out(&mut rt, (x - 30.0, y)), (Some(selected), None));
}

#[test]
fn a_link_in_a_reply_like_the_selected_one_is_dragged_by_itself() {
    let line = format!("AAAA before [the documents]({PAGE}) and after");
    let mut rt = replying("");
    for e in &mut rt.state.conversation_mut().unwrap().model.entries {
        if let Kind::Reply { text, .. } = &mut e.kind {
            *text = Arc::from(line.as_str());
        }
    }
    reply(&mut rt, &line);
    let (x, y) = at(&rt, "AAAA", 0.0);
    let link = rt.find(PAGE).expect("the first link");
    assert!(link.1 < y - 10.0, "the other one is selected");
    select(&mut rt, (x, y), (x + 500.0, y));
    assert_eq!(dragged_out(&mut rt, link).1.as_deref(), Some(PAGE));
}

#[test]
fn a_selection_is_dropped_into_the_message_box() {
    let mut rt = replying(BLOCKS);
    let (a, b) = (at(&rt, "AAAA", 0.0), at(&rt, "BBBB", 30.0));
    let selected = select(&mut rt, a, b);
    press_and_move(&mut rt, (a.0 + 20.0, a.1));
    let (x, y) = rt.find(COMPOSER).unwrap();
    rt.pointer_move(x, y);
    rt.frame(0.02);
    rt.pointer_up(x, y);
    settle(&mut rt);
    let draft = &rt.state.chats.draft;
    assert_eq!(draft.text.text, selected);
}

#[test]
fn escape_and_a_drop_on_nothing_leave_the_selection() {
    let mut rt = replying(BLOCKS);
    let (a, b) = (at(&rt, "AAAA", 0.0), at(&rt, "BBBB", 30.0));
    let selected = select(&mut rt, a, b);
    let on = (a.0 + 20.0, a.1);
    press_and_move(&mut rt, on);
    rt.key(Key::Escape.into());
    assert_eq!(leave(&mut rt, on.1), (None, None), "escape ended it");
    assert_eq!(rt.selected_text().as_ref(), Some(&selected));

    press_and_move(&mut rt, on);
    rt.pointer_up(on.0 + 20.0, on.1);
    settle(&mut rt);
    assert_eq!(rt.selected_text(), Some(selected));
}

#[test]
fn a_reply_that_grows_changes_nothing_about_a_drag_from_above_it() {
    let mut rt = replying("AAAA a finished paragraph.\n\nBBBB still");
    let a = at(&rt, "AAAA", 0.0);
    let selected = select(&mut rt, a, (a.0 + 120.0, a.1));
    press_and_move(&mut rt, (a.0 + 20.0, a.1));
    reply(
        &mut rt,
        "AAAA a finished paragraph.\n\nBBBB still being written",
    );
    assert_eq!(leave(&mut rt, a.1).0, Some(selected));
}

#[test]
fn a_selection_is_dragged_in_a_zoomed_window_on_a_scaled_screen() {
    let mut rt = window(demo::app, Env::new(true, 2.0));
    rt.state.zoom = 1.25;
    reply(&mut rt, &format!("AAAA before [the documents]({PAGE})"));
    let link = rt.find(PAGE).expect("the link");
    let (x, y) = (link.0 - 110.0, link.1);
    let selected = select(&mut rt, (x, y), (link.0 + 200.0, y));
    assert!(selected.contains("the documents"), "{selected}");
    assert_eq!(dragged_out(&mut rt, link), (Some(selected.clone()), None));
    let (words, _) = dragged_out(&mut rt, (x + 60.0, y));
    assert_eq!(words, Some(selected));
}

#[test]
fn a_selection_in_the_paragraph_that_grows_is_dragged() {
    let mut rt = replying("AAAA still");
    let a = at(&rt, "AAAA", 0.0);
    let selected = select(&mut rt, a, (a.0 + 40.0, a.1));
    reply(&mut rt, "AAAA still being");
    assert_eq!(rt.selected_text().as_ref(), Some(&selected), "it stays");
    press_and_move(&mut rt, (a.0 + 10.0, a.1));
    reply(&mut rt, "AAAA still being written");
    assert_eq!(leave(&mut rt, a.1).0, Some(selected));
}

/// What is under the pointer while the selection is dragged out by `from`.
fn picture_under(rt: &mut Runtime<App>, from: At) -> Option<DragImage> {
    press(rt, from);
    picture_taken(rt, from)
}

fn picture_taken(rt: &mut Runtime<App>, (x, y): At) -> Option<DragImage> {
    rt.pointer_move(x + 20.0, y);
    rt.pointer_move(-20.0, y);
    let carried = rt.take_drag_out().expect("a drag").item;
    rt.pointer_up(-20.0, y);
    settle(rt);
    carried.drag_image().cloned()
}

fn label(rt: &mut Runtime<App>, words: &str) -> Option<DragImage> {
    let ui = rt.state.ui(1240.0);
    let (zoom, scale) = (rt.state.zoom, rt.env.scale);
    let chip = rt.capture_el_pixels(drag_chip(&ui, words), DRAG_CHIP, scale);
    Some(dragged_chip(&chip.unwrap(), zoom).expect("a picture"))
}

fn in_one_line(words: &str) -> String {
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn dragged_text_has_a_label_with_its_start() {
    let mut rt = replying(BLOCKS);
    let (a, c, k) = (
        at(&rt, "AAAA", 0.0),
        at(&rt, "CCCC", 30.0),
        at(&rt, "KKKK", 60.0),
    );
    for (from, to) in [(a, (a.0 + 40.0, a.1)), (a, c), (a, k), (c, k)] {
        let selected = select(&mut rt, from, to);
        let expected = label(&mut rt, &in_one_line(&selected));
        let on = (from.0 + 5.0, from.1);
        assert_eq!(picture_under(&mut rt, on), expected, "{selected}");
    }
}

#[test]
fn a_very_long_selection_has_a_label_of_the_same_size() {
    let mut rt = replying(&format!("{}AAAA the end.", "Some words.\n\n".repeat(2000)));
    let start = at(&rt, "AAAA", 30.0);
    click(&mut rt, start);
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: CTRL,
    });
    rt.frame(1.0);
    settle(&mut rt);
    let selected = rt.selected_text().unwrap();
    let expected = label(&mut rt, &in_one_line(&selected));
    let picture = picture_under(&mut rt, start);
    assert_eq!(picture, expected);
    assert_eq!(picture.unwrap().points(), Some(DRAG_CHIP));
}

#[test]
fn a_label_is_never_that_of_an_earlier_selection() {
    let mut rt = replying(BLOCKS);
    let (a, k) = (at(&rt, "AAAA", 0.0), at(&rt, "KKKK", 0.0));
    let first = select(&mut rt, a, (a.0 + 60.0, a.1));
    let first = label(&mut rt, &first);
    assert_eq!(picture_under(&mut rt, (a.0 + 5.0, a.1)), first);

    rt.pointer_move(k.0, k.1);
    settle(&mut rt);
    rt.frame(1.0);
    rt.pointer_down(k.0, k.1);
    rt.pointer_move(k.0 + 60.0, k.1);
    rt.pointer_up(k.0 + 60.0, k.1);
    // Dragged before anything is drawn again.
    let on = (k.0 + 10.0, k.1);
    rt.pointer_move(on.0, on.1);
    rt.pointer_down(on.0, on.1);
    assert_eq!(picture_taken(&mut rt, on), None);

    let second = rt.selected_text().unwrap();
    assert!(second.starts_with("KKKK"), "{second}");
    let second = label(&mut rt, &second);
    assert_ne!(first, second);
    rt.frame(1.0);
    assert_eq!(picture_under(&mut rt, on), second);
}

#[test]
fn a_label_follows_the_theme_and_the_zoom() {
    let mut rt = replying(BLOCKS);
    rt.poll = Some(App::poll);
    let a = at(&rt, "AAAA", 0.0);
    let selected = select(&mut rt, a, (a.0 + 60.0, a.1));
    let dark = label(&mut rt, &selected);
    assert_eq!(picture_under(&mut rt, (a.0 + 5.0, a.1)), dark);

    rt.state.fixed_theme = Some("neutral-light".into());
    rt.state.zoom = 1.25;
    rt.invalidate();
    settle(&mut rt);
    let light = label(&mut rt, &selected);
    assert_ne!(dark, light);
    let a = at(&rt, "AAAA", 5.0);
    let picture = picture_under(&mut rt, a);
    assert_eq!(picture, light);
    let (w, h) = DRAG_CHIP;
    assert_eq!(picture.unwrap().points(), Some((w * 1.25, h * 1.25)));
}

#[test]
fn a_link_in_the_selection_is_dragged_with_the_label_of_all_of_it() {
    let mut rt = replying(&format!("AAAA before [the documents]({PAGE}) and after"));
    let link = rt.find(PAGE).expect("the link");
    let alone = {
        press(&mut rt, link);
        picture_taken(&mut rt, link)
    };
    assert_eq!(alone, label(&mut rt, "the documents"));
    rt.frame(1.0);
    let start = at(&rt, "AAAA", 0.0);
    let selected = select(&mut rt, start, (start.0 + 500.0, start.1));
    let expected = label(&mut rt, &selected);
    assert_eq!(picture_under(&mut rt, link), expected);
}
