//! Drives a conversation and its message box without a window.

use mandor_ui::app::{App, COMPOSER, Menu, Shown};
use mandor_ui::chat::info::Command;
use mandor_ui::chat::model::Kind;
use mandor_ui::components::{DRAG_CHIP, drag_chip};
use mandor_ui::conversation::Load;
use mandor_ui::pictures::dragged_chip;
use mandor_ui::sessions::LimitStop;
use mandor_ui::{demo, views};
use rune::{DragImage, Env, Ime, Key, KeyEvent, Mods, Runtime};

fn window(app: App) -> Runtime<App> {
    window_of(app, (1240.0, 1500.0))
}

fn window_of(app: App, size: (f32, f32)) -> Runtime<App> {
    let mut rt = Runtime::new(app, views::root, size, Env::new(true, 1.0));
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
fn a_session_that_does_not_run_has_a_resume_button() {
    assert!(window(demo::app()).find("resume").is_none());
    let mut app = demo::app();
    let sessions = app.sections.iter_mut().flat_map(|s| &mut s.list.sessions);
    let open = sessions.into_iter().find(|s| s.id == "stream").unwrap();
    (open.live, open.status) = (false, "suspended".into());
    let at = app.current.clone().unwrap();
    let mut rt = window(app);
    assert!(rt.find(Menu::Model.key()).is_none());
    click(&mut rt, "resume");
    assert!(rt.state.current == Some(at), "it stays open");
}

#[test]
fn a_conversation_that_can_not_be_read_offers_to_try_again() {
    let mut app = demo::app();
    let c = app.conversation_mut().unwrap();
    c.load = Load::Failed("Mandor's answer is incomplete or too large.".into());
    let mut rt = window(app);
    let (x, y) = rt.find("read-again").unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(0.02);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.conversation().unwrap().load, Load::Asked);
    assert!(rt.find("read-again").is_none());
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
fn return_breaks_the_line_on_a_phone_only() {
    let written = |phone: bool| {
        let mut app = demo::app();
        app.open(demo::here("stream"));
        if phone {
            app.on_phone();
        }
        let mut rt = window(app);
        click(&mut rt, COMPOSER);
        press(&mut rt, Key::Text("one".into()));
        press(&mut rt, Key::Enter);
        typed(&rt).to_owned()
    };
    assert_eq!(written(true), "one\n");
    assert_eq!(written(false), "one");
}

#[test]
fn a_command_for_the_shell_is_marked() {
    let mut rt = window(demo::app());
    assert!(rt.find("shell").is_none() && rt.find("pick-model").is_some());
    click(&mut rt, COMPOSER);
    press(&mut rt, Key::Text("!".into()));
    assert!(rt.find("shell").is_some() && rt.find("pick-model").is_none());
    press(&mut rt, Key::Text("ls".into()));
    assert_eq!(rt.state.chats.draft.shell_command().as_deref(), Some("ls"));
    press(&mut rt, Key::Enter);
    assert_eq!(typed(&rt), "!ls", "nothing is lost without a server");
}

#[test]
fn an_answer_to_claude_is_no_command() {
    let mut rt = window(demo::app());
    rt.state.open(demo::here("titles"));
    rt.frame(0.02);
    rt.frame(0.02);
    click(&mut rt, COMPOSER);
    press(&mut rt, Key::Text("!no".into()));
    assert!(rt.find("shell").is_none());
}

#[test]
fn code_is_copied_with_its_button() {
    let mut rt = window(demo::app());
    let board = rune::clipboard::memory();
    rt.use_clipboard(&board);
    click(&mut rt, "copy-code");
    let copied = board.text().expect("something was copied");
    assert!(copied.starts_with("const QUIET_MS"), "{copied:?}");
    assert_eq!(rt.state.said().unwrap().words, "Copied");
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
fn one_button_offers_the_model_and_the_rest() {
    for size in [(1240.0, 1500.0), (390.0, 844.0)] {
        let mut app = demo::app();
        app.shown = Shown::Session;
        let mut rt = window_of(app, size);
        let info = |rt: &Runtime<App>| rt.state.conversation().unwrap().model.info.clone();
        click(&mut rt, "pick-model");
        click(&mut rt, "open-Permissions");
        assert_eq!(rt.state.menu, Some(Menu::Mode));
        click(&mut rt, "menu-back");
        assert_eq!(rt.state.menu, Some(Menu::Model));
        click(&mut rt, "open-Permissions");
        click(&mut rt, "item-plan");
        assert_eq!((rt.state.menu, info(&rt).mode.as_str()), (None, "plan"));
        assert_eq!(info(&rt).choices_label(), "High · Plan");
        click(&mut rt, "pick-model");
        press(&mut rt, Key::Escape);
        assert_eq!((rt.state.menu, info(&rt).mode.as_str()), (None, "plan"));
    }
}

#[test]
fn older_models_are_on_a_page_of_their_own() {
    let mut rt = window(demo::app());
    click(&mut rt, "pick-model");
    assert!(rt.find("item-opus").is_some() && rt.find("item-claude-opus-5-5").is_none());
    click(&mut rt, "open-More models");
    assert!(rt.find("item-opus").is_none());
    click(&mut rt, "item-claude-opus-5-5");
    assert_eq!(rt.state.menu, None);
    let info = &rt.state.conversation().unwrap().model.info;
    assert_eq!(info.model_label(), "Opus 5.5");
}

#[test]
fn ultracode_is_a_switch_where_the_session_has_it() {
    let mut rt = window(demo::app());
    let on = |rt: &Runtime<App>| rt.state.conversation().unwrap().model.info.ultracode;
    click(&mut rt, "pick-model");
    click(&mut rt, "ultracode");
    assert!(
        on(&rt) && rt.state.menu == Some(Menu::Model),
        "it stays open"
    );
    click(&mut rt, "open-Effort");
    click(&mut rt, "item-low");
    assert!(on(&rt), "another effort leaves it on");
    let info = |app: &mut App, has| app.conversation_mut().unwrap().model.info.has_ultracode = has;
    let mut app = demo::app();
    info(&mut app, false);
    let mut rt = window(app);
    click(&mut rt, "pick-model");
    assert!(rt.find("ultracode").is_none());
}

#[test]
fn questions_are_answered_together() {
    let mut rt = window(demo::question());
    let c = |rt: &Runtime<App>, i| rt.state.conversation().unwrap().given(i).unwrap().clone();
    let answering = |rt: &Runtime<App>| rt.state.conversation().unwrap().model.asks[0].answering;
    click(&mut rt, "choice-0-1");
    click(&mut rt, "choice-1-0");
    click(&mut rt, "choice-1-1");
    click(&mut rt, "choice-0-0");
    assert_eq!(c(&rt, 0).picked, [0].into());
    assert_eq!(c(&rt, 1).picked, [0, 1].into());
    assert!(!answering(&rt));
    click(&mut rt, "answer-Done");
    assert!(answering(&rt));
}

#[test]
fn an_answer_of_ones_own_goes_to_the_open_question() {
    let mut rt = window(demo::question());
    click(&mut rt, "choice-0-1");
    let c = rt.state.conversation_mut().unwrap();
    c.write_answer("The watch".into());
    click(&mut rt, "choice-0-0");
    let given = rt.state.conversation().unwrap().given(1).cloned();
    assert_eq!(given.unwrap().own.as_deref(), Some("The watch"));
    click(&mut rt, "own-1");
    assert!(rt.find("own-1").is_none());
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
fn a_plan_has_the_conversations_place_until_it_is_put_aside() {
    let mut rt = window(demo::plan());
    let shown = |rt: &Runtime<App>| {
        let plan = rt.find("plan-ask").is_some();
        assert_ne!(plan, rt.find("rows").is_some(), "one or the other");
        plan
    };
    assert!(shown(&rt));
    click(&mut rt, "flip-plan");
    assert!(!shown(&rt));
    click(&mut rt, "flip-plan");
    assert!(shown(&rt));
    click(&mut rt, "answer-Start");
    let c = rt.state.conversation().unwrap();
    assert!(c.model.asks[0].answering);
}

#[test]
fn a_plan_put_aside_is_not_the_next_one() {
    let mut app = demo::plan();
    let c = app.conversation_mut().unwrap();
    c.flip_plan();
    assert!(!c.plan().unwrap().2);
    c.model.asks[0].id = "next".into();
    assert!(c.plan().unwrap().2);
}

#[test]
fn a_queued_message_offers_its_actions() {
    let mut rt = window(demo::app());
    click(&mut rt, "session---config");
    assert!(rt.find("edit").is_some() && rt.find("send-now").is_some());
}

#[test]
fn a_message_that_was_never_sent_offers_its_actions() {
    let mut rt = window(demo::unsent());
    for action in ["send-unsent", "edit-unsent", "remove-unsent"] {
        assert!(rt.find(action).is_some(), "no {action}");
    }
    let c = rt.state.conversation().unwrap();
    assert_eq!(c.model.unsent.len(), 3);
    assert!(c.model.unsent_text("u3").is_none(), "from another session");

    // Being sent, it can't be sent again or changed.
    let c = rt.state.conversation_mut().unwrap();
    c.model.unsent.truncate(1);
    c.resending.insert("u1".into());
    rt.invalidate();
    rt.frame(0.02);
    assert!(rt.find("send-unsent").is_none() && rt.find("edit-unsent").is_none());
}

#[test]
fn a_command_is_suggested_and_written() {
    let mut rt = window(demo::app());
    click(&mut rt, COMPOSER);
    for c in ["u", "s", "e", " ", "/", "c"] {
        press(&mut rt, Key::Text(c.into()));
    }
    assert!(rt.find("command-compact").is_some());
    press(&mut rt, Key::Escape);
    assert!(rt.find("suggestions").is_none());
    press(&mut rt, Key::Text("o".into()));
    assert!(rt.find("suggestions").is_some(), "typing on asks again");
    press(&mut rt, Key::Enter);
    assert_eq!(typed(&rt), "use /compact ");
    assert!(rt.find("suggestions").is_none());
}

/// As a phone's keyboard writes: the word is in the text only once it is finished.
fn compose(rt: &mut Runtime<App>, word: &str) {
    let end = Some((word.len(), word.len()));
    rt.ime(Ime::Preedit(word.into(), end, Vec::new()));
    rt.frame(0.02);
}

#[test]
fn commands_match_a_word_that_is_still_composed() {
    let mut rt = window(demo::app());
    click(&mut rt, COMPOSER);
    press(&mut rt, Key::Text("/".into()));
    let all = rt.state.suggestions().unwrap().0.len();
    compose(&mut rt, "comp");
    let (found, _) = rt.state.suggestions().unwrap();
    assert!(found.len() < all && found[0].name == "compact");
    click(&mut rt, "command-compact");
    assert_eq!(typed(&rt), "/compact ");
    compose(&mut rt, "now");
    assert!(rt.find("suggestions").is_none());

    let mut rt = window(demo::app());
    click(&mut rt, COMPOSER);
    press(&mut rt, Key::Text("/".into()));
    compose(&mut rt, "jira");
    assert!(rt.find("suggestions").is_none(), "none has that name");
}

#[test]
fn sending_takes_the_composed_word_along() {
    let mut rt = window(demo::app());
    click(&mut rt, COMPOSER);
    compose(&mut rt, "hello");
    assert!(!rt.state.chats.draft.is_empty());
    assert_eq!(rt.state.chats.draft.message(), "hello");
    rt.state.send(&mut rune::Tx::default());
    assert_eq!(typed(&rt), "hello");
}

/// A phone's keyboard starts over when its field moves in the tree, and loses the word it writes.
#[test]
fn the_keyboard_keeps_its_field_from_the_first_letter() {
    for (suggestion, busy) in [("Run the tests", false), ("", false), ("", true)] {
        for words in [["w", "wh"], ["/", "/c"], ["!", "!l"]] {
            let mut app = demo::app();
            app.touch = true;
            let model = &mut app.conversation_mut().unwrap().model;
            (model.busy, model.suggestion) = (busy, suggestion.into());
            let mut rt = window(app);
            click(&mut rt, COMPOSER);
            assert_eq!(rt.find("take-suggestion").is_some(), !suggestion.is_empty());
            let moves = rt.kbd.focus_gen;
            for word in words {
                compose(&mut rt, word);
                assert_eq!(rt.kbd.focus_gen, moves, "{word} with {suggestion:?}");
            }
            assert!(rt.find("take-suggestion").is_none());
            assert_eq!(rt.state.chats.draft.message(), words[1]);
        }
    }
}

#[test]
fn arrows_choose_among_the_suggestions() {
    let mut rt = window(demo::app());
    click(&mut rt, COMPOSER);
    press(&mut rt, Key::Text("/".into()));
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Tab);
    assert_eq!(typed(&rt), "/compact ");
}

#[test]
fn suggestions_scroll_where_there_is_little_room() {
    let mut rt = window_of(demo::app(), (1240.0, 360.0));
    let command = |n| Command {
        name: format!("many-{n}"),
        ..Command::default()
    };
    let info = &mut rt.state.conversation_mut().unwrap().model.info;
    info.commands = (0..8).map(command).collect();
    click(&mut rt, COMPOSER);
    for c in "/many".chars() {
        press(&mut rt, Key::Text(c.to_string()));
    }
    let end = |rt: &Runtime<App>, key: &str| {
        let [_, y, _, h] = rt.presented(key).unwrap().0;
        y + h
    };
    assert!(end(&rt, "suggestions") <= rt.presented(COMPOSER).unwrap().0[1]);
    assert!(end(&rt, "command-many-7") > end(&rt, "suggestions"));
    press(&mut rt, Key::Up);
    for n in 1..60 {
        rt.frame(1.0 + f64::from(n) / 60.0);
    }
    assert!(end(&rt, "command-many-7") <= end(&rt, "suggestions"));
}

#[test]
fn a_dropped_file_goes_along_and_can_be_taken_off() {
    let mut rt = window(demo::app());
    let file = std::env::temp_dir().join("mandor ui test.txt");
    std::fs::write(&file, "x").unwrap();
    rt.state.drop_files(
        &[rune::FileHandle::from_path(&file)],
        &mut rune::Tx::default(),
    );
    for _ in 0..100 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        rt.state.poll(0.0, &mut rune::Tx::default());
        if !rt.state.chats.draft.is_empty() {
            break;
        }
    }
    std::fs::remove_file(&file).unwrap();
    let quoted = format!("\"{}\"", file.display());
    assert_eq!(rt.state.chats.draft.message(), quoted);
    rt.invalidate();
    rt.frame(0.02);
    click(&mut rt, "remove-file-0");
    assert!(rt.state.chats.draft.is_empty());
}

#[test]
fn the_box_keeps_the_keyboard() {
    let mut rt = window(demo::app());
    click(&mut rt, "session---titles");
    rt.frame(0.02);
    press(&mut rt, Key::Text("no".into()));
    assert_eq!(typed(&rt), "no", "opening a session goes to its box");
    press(&mut rt, Key::Enter);
    press(&mut rt, Key::Text("a".into()));
    assert_eq!(typed(&rt), "noa", "and it stays there");
    click(&mut rt, "session---config");
    rt.frame(0.02);
    press(&mut rt, Key::Text("b".into()));
    assert_eq!(typed(&rt), "b");
}

#[test]
fn what_runs_out_is_under_the_box() {
    let mut rt = window(demo::servers());
    click(&mut rt, "limit-0");
    assert!(rt.state.menu == Some(Menu::Usage));
    press(&mut rt, Key::Escape);
    click(&mut rt, "servers");
    assert!(rt.find("search-servers").is_some());
}

#[test]
fn the_folder_is_copied_whole() {
    let mut rt = window(demo::app());
    let folder = rt.state.folder_of(&demo::here("stream")).to_owned();
    assert!(folder.starts_with('/'), "{folder}");
    click(&mut rt, "session-path");
    click(&mut rt, "do-Copy path");
    assert_eq!(rt.state.said().unwrap().words, "Copied");
}

#[test]
fn a_press_on_an_empty_conversation_goes_to_the_box() {
    let mut app = demo::app();
    app.conversation_mut().unwrap().model.entries.clear();
    let mut rt = window(app);
    click(&mut rt, "note");
    press(&mut rt, Key::Text("hi".into()));
    assert_eq!(typed(&rt), "hi");
}

#[test]
fn a_message_shows_before_mandor_has_it() {
    let mut rt = window(demo::app());
    let c = rt.state.conversation_mut().unwrap();
    c.show_sending("On its way".into(), Vec::new());
    rt.invalidate();
    rt.frame(0.02);
    let texts = |rt: &Runtime<App>, words: &str| {
        let mut all = rt.elements().into_iter();
        all.any(|e| e.label.as_deref() == Some(words) || e.text.as_deref() == Some(words))
    };
    assert!(texts(&rt, "On its way") && texts(&rt, "Sending"));
}

const PAGE: &str = "https://example.com/docs";

fn with_a_link() -> Runtime<App> {
    replying(&format!(
        "It is all in [the documents]({PAGE}), which say more than this."
    ))
}

fn replying(words: &str) -> Runtime<App> {
    let mut app = demo::app();
    let entries = &mut app.conversation_mut().unwrap().model.entries;
    let last = entries
        .iter_mut()
        .rev()
        .find_map(|e| match &mut e.kind {
            Kind::Reply { text, .. } => Some(text),
            _ => None,
        })
        .unwrap();
    *last = words.into();
    let mut rt = window(app);
    rt.set_os_drag(true);
    rt
}

fn drag(rt: &mut Runtime<App>, (x, y): (f32, f32)) {
    rt.pointer_move(x, y);
    rt.frame(0.02);
    rt.pointer_down(x, y);
    rt.frame(0.02);
    for by in [4.0, 12.0, 60.0] {
        rt.pointer_move(x + by, y);
    }
}

#[test]
fn a_link_is_dragged_out_to_another_program() {
    let mut rt = with_a_link();
    let at = rt.find(PAGE).expect("the link");
    drag(&mut rt, at);
    let carried = rt.take_drag_out().expect("a drag");
    assert_eq!(carried.item.url_str(), Some(PAGE));
}

/// Everywhere a link can be. Rune keeps most of these whole once they are drawn, apart from the
/// text around them.
#[test]
fn a_link_is_dragged_out_of_any_kind_of_text() {
    let link = format!("[KEY]({PAGE})");
    let other = "[OTHER](https://example.com/other)";
    let words = "and then some more words ".repeat(20);
    let many = "- Some words\n".repeat(70);
    let texts = [
        format!("{link} and more"),
        format!("The last one is {link}"),
        format!("## {link} and more"),
        format!("- {link} {words}"),
        format!("- {words} {link}"),
        format!("- {link}"),
        format!("- {link} and {other} {words}"),
        format!("- {other} and {link} {words}"),
        format!("Two of them:\n\n- {link} {words}\n- {other} {words}"),
        format!("Two of them:\n\n- {other} {words}\n- {link} {words}"),
        format!("- {link} {words}\n\n- Apart"),
        format!("- One\n  - {link} {words}"),
        format!("1. {link} {words}"),
        format!("- [ ] {link} {words}"),
        format!("| One | Two |\n|---|---|\n| {link} | {other} |"),
        format!("> {link} {words}"),
        format!("- **{link}** and more"),
        format!("- [`KEY`]({PAGE}) and more"),
        format!("- {PAGE} and more"),
        format!("{many}- {link} and more\n- Some words"),
        format!("{}{link} and more", "Some words.\n\n".repeat(40)),
    ];
    for words in texts {
        let mut rt = replying(&words);
        let at = rt.find(PAGE).expect(&words);
        drag(&mut rt, at);
        let carried = rt.take_drag_out().expect(&words);
        assert_eq!(carried.item.url_str(), Some(PAGE), "{words}");
    }
}

/// Long enough for the link there to be drawn.
fn rest_on(rt: &mut Runtime<App>, (x, y): (f32, f32)) {
    rt.pointer_move(x, y);
    for _ in 0..3 {
        rt.frame(0.02);
    }
}

/// What is under the pointer while a link with these words is dragged.
fn picture_of(rt: &mut Runtime<App>, words: &str) -> DragImage {
    let ui = rt.state.ui(1240.0);
    let (zoom, scale) = (rt.zoom(), rt.env.scale);
    let chip = rt.capture_el_pixels(drag_chip(&ui, words), DRAG_CHIP, scale);
    dragged_chip(&chip.unwrap(), zoom).expect("a picture")
}

fn dragged_picture(rt: &mut Runtime<App>, at: (f32, f32)) -> DragImage {
    rest_on(rt, at);
    drag(rt, at);
    let carried = rt.take_drag_out().expect("a drag");
    let picture = carried.item.drag_image().cloned();
    picture.expect("not a picture of all of the text")
}

#[test]
fn only_the_link_is_under_the_pointer_while_it_is_dragged() {
    let long = "words that go on ".repeat(20);
    let texts = [
        (
            format!("It is in [the documents]({PAGE}), which say more."),
            "the documents",
        ),
        (
            format!("- [the documents]({PAGE}) and more"),
            "the documents",
        ),
        (
            format!("| One |\n|---|\n| [the documents]({PAGE}) |"),
            "the documents",
        ),
        (
            format!("> See [the documents]({PAGE}) and more"),
            "the documents",
        ),
        (
            format!("See **[the documents]({PAGE})** and more"),
            "the documents",
        ),
        (format!("See [`KEY`]({PAGE}) and more"), "KEY"),
        (format!("See {PAGE} and more"), PAGE),
        (format!("See [{long}]({PAGE}) and more"), long.trim_end()),
    ];
    for (source, words) in texts {
        let mut rt = replying(&source);
        let at = rt.find(PAGE).expect(&source);
        let dragged = dragged_picture(&mut rt, at);
        assert_eq!(dragged, picture_of(&mut rt, words), "{source}");
    }
}

#[test]
fn a_link_to_the_same_page_shows_its_own_words() {
    let mut rt = replying(&format!("[AAAAAAAA]({PAGE}) [BBBBBBBB]({PAGE})"));
    let (x, y) = rt.find(PAGE).expect("the first link");
    let first = dragged_picture(&mut rt, (x, y));
    assert_eq!(first, picture_of(&mut rt, "AAAAAAAA"));
    rt.pointer_up(x + 60.0, y);
    rt.frame(0.02);
    let second = dragged_picture(&mut rt, (x + 90.0, y));
    assert_eq!(second, picture_of(&mut rt, "BBBBBBBB"));
}

#[test]
fn a_link_dragged_before_its_picture_is_there_shows_nothing() {
    let mut rt = with_a_link();
    let (x, y) = rt.find(PAGE).expect("the link");
    rt.pointer_move(x, y);
    rt.frame(0.02);
    rt.state.over_link = None;
    (rt.state.links().enter)(&mut rt.state, Some(PAGE));
    rt.pointer_down(x, y);
    for by in [4.0, 12.0, 60.0] {
        rt.pointer_move(x + by, y);
    }
    let carried = rt.take_drag_out().expect("a drag");
    let shown = carried.item.drag_image().expect("not all of the text");
    assert_eq!(shown, &DragImage::rgba(1, 1, &[0; 4]).unwrap());
}

#[test]
fn the_picture_of_a_link_goes_when_the_pointer_leaves_it() {
    let mut rt = with_a_link();
    let (x, y) = rt.find(PAGE).expect("the link");
    let picture = |rt: &Runtime<App>| (rt.state.links().picture)(&rt.state);
    rest_on(&mut rt, (x, y));
    assert!(picture(&rt).is_some());
    rt.pointer_move(x, y + 200.0);
    rt.frame(0.02);
    assert!(rt.state.over_link.is_none() && picture(&rt).is_none());
}

#[test]
fn the_picture_of_a_link_follows_the_zoom_and_the_screen() {
    let app = std::mem::replace(&mut with_a_link().state, App::new(None));
    let env = Env::new(true, 2.0);
    let mut rt = Runtime::new(app, views::root, (1240.0, 1500.0), env);
    rt.state.zoom = 1.25;
    rt.set_os_drag(true);
    rt.frame(0.02);
    rt.frame(0.02);
    let (x, y) = rt.find(PAGE).expect("the link");
    let dragged = dragged_picture(&mut rt, (x, y));
    assert_eq!(
        dragged.points(),
        Some((DRAG_CHIP.0 * 1.25, DRAG_CHIP.1 * 1.25))
    );
    let png = image::load_from_memory(dragged.png_data()).unwrap();
    assert_eq!((png.width(), png.height()), (830, 110));
}

const ITEM: &str = "- Before it [the documents](https://example.com/docs) and after it";

#[test]
fn a_link_is_dragged_out_of_a_reply_that_is_still_written() {
    let mut rt = replying(ITEM);
    let entries = &mut rt.state.conversation_mut().unwrap().model.entries;
    for e in entries {
        if let Kind::Reply { streaming, .. } = &mut e.kind {
            *streaming = true;
        }
    }
    rt.invalidate();
    rt.frame(0.02);
    rt.frame(0.02);
    let at = rt.find(PAGE).expect("the link");
    drag(&mut rt, at);
    assert!(rt.take_drag_out().is_some());
}

#[test]
fn a_link_is_dragged_out_by_its_second_line() {
    let words = "the documents that say more ".repeat(8);
    let mut rt = replying(&format!("- [{}]({PAGE}) and more", words.trim_end()));
    let (_, y) = rt.find(PAGE).expect("the link");
    for y in [y, y + 23.0] {
        drag(&mut rt, (460.0, y));
        let carried = rt.take_drag_out().expect("a drag");
        assert_eq!(carried.item.url_str(), Some(PAGE));
        rt.pointer_up(520.0, y);
        rt.frame(0.02);
    }
}

#[test]
fn a_link_is_dragged_out_of_an_older_reply() {
    let mut app = demo::long(30);
    for e in &mut app.conversation_mut().unwrap().model.entries {
        if let Kind::Reply { text, .. } = &mut e.kind {
            *text = ITEM.into();
        }
    }
    let mut rt = window_of(app, (1240.0, 700.0));
    rt.set_os_drag(true);
    rt.hooks.on_key_capture = Some(App::shortcut);
    for _ in 0..3 {
        let mut up = KeyEvent::from(Key::Up);
        up.mods = Mods::ALT;
        rt.key(up);
        for _ in 0..10 {
            rt.frame(0.1);
        }
    }
    assert!(!rt.state.conversation().unwrap().at_bottom);
    let items = rt.elements().into_iter();
    let mut items = items.filter(|e| {
        e.text
            .as_deref()
            .is_some_and(|t| t.starts_with("Before it"))
    });
    let [_, y, _, h] = items.find(|e| e.rect[1] > 200.0).expect("a reply").rect;
    drag(&mut rt, (545.0, y + h / 2.0));
    assert!(rt.take_drag_out().is_some());
}

#[test]
fn a_link_in_a_list_is_still_pressed_and_the_text_around_it_selected() {
    let mut rt = replying(ITEM);
    let (x, y) = rt.find(PAGE).expect("the link");
    rt.pointer_move(x, y);
    rt.frame(0.02);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.take_url_requests(), [PAGE]);

    rt.pointer_move(x - 90.0, y);
    rt.frame(0.02);
    rt.pointer_down(x - 90.0, y);
    rt.frame(0.02);
    for by in [-60.0, 0.0, 60.0, 110.0] {
        rt.pointer_move(x + by, y);
        rt.frame(0.02);
    }
    assert!(rt.take_drag_out().is_none());
    rt.pointer_up(x + 110.0, y);
    rt.frame(0.02);
    let selected = rt.selected_text().expect("a selection");
    assert!(selected.contains("the documents"), "{selected}");
    assert!(rt.take_url_requests().is_empty());

    rt.pointer_move(x, y);
    rt.frame(0.02);
    rt.frame(0.02);
    assert_eq!(rt.selected_text(), Some(selected), "it stays");
}

#[test]
fn a_drag_beside_a_link_still_selects() {
    let mut rt = with_a_link();
    let (x, y) = rt.find(PAGE).expect("the link");
    drag(&mut rt, (x, y));
    drop(rt.take_drag_out());
    rt.pointer_up(x + 60.0, y);
    rt.frame(0.02);
    drag(&mut rt, (x + 90.0, y));
    assert!(rt.take_drag_out().is_none());
    rt.pointer_up(x + 150.0, y);
    rt.frame(0.02);
    assert!(rt.selected_text().is_some_and(|t| !t.is_empty()));
}

#[test]
fn a_session_stopped_at_the_limit_says_what_comes_next() {
    let mut rt = window(demo::limited());
    let has = |rt: &Runtime<App>, key: &str| rt.find(key).is_some();
    assert!(has(&rt, "continue-now") && has(&rt, "continue-never"));
    assert!(!has(&rt, "continue-reset"));

    let stop = |rt: &mut Runtime<App>, change: fn(&mut LimitStop)| {
        let own = &mut rt.state.sections[0].list.sessions;
        let s = own.iter_mut().find(|s| s.id == "stream").unwrap();
        change(s.limit_stop.as_mut().unwrap());
        rt.invalidate();
        rt.frame(0.02);
        rt.frame(0.02);
    };
    stop(&mut rt, |s| s.continues = false);
    assert!(has(&rt, "continue-reset") && has(&rt, "continue-now"));
    stop(&mut rt, |s| s.resets_at = 1);
    assert!(has(&rt, "continue-now") && !has(&rt, "continue-reset"));

    rt.state.conversation_mut().unwrap().model.busy = true;
    rt.invalidate();
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(!has(&rt, "continue-now"), "it went on");
}

#[test]
fn a_session_cut_off_by_a_restart_can_go_on() {
    let mut rt = window(demo::cut_off());
    let has = |rt: &Runtime<App>, key: &str| rt.find(key).is_some();
    assert!(has(&rt, "continue-now") && has(&rt, "continue-never"));

    let own = &mut rt.state.sections[0].list.sessions;
    let s = own.iter_mut().find(|s| s.id == "stream").unwrap();
    s.cut_off.as_mut().unwrap().continues = true;
    rt.invalidate();
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(has(&rt, "continue-never") && !has(&rt, "continue-now"));
}
