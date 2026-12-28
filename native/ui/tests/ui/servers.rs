//! Drives the usage menu and the panel of MCP servers without a window.

use mandor_ui::app::{App, COMPOSER, Dialog, Menu};
use mandor_ui::chat::mcp::Login;
use mandor_ui::{demo, views};
use rune::{Env, Key, Runtime};
use serde_json::json;

fn window(app: App) -> Runtime<App> {
    let mut rt = Runtime::new(app, views::root, (1240.0, 900.0), Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(0.02);
    rt
}

fn click(rt: &mut Runtime<App>, key: &str) {
    assert!(rt.find(key).is_some(), "no {key} on screen");
    rt.click(key);
    rt.frame(0.02);
    rt.frame(0.02);
}

fn has(rt: &Runtime<App>, key: &str) -> bool {
    rt.find(key).is_some()
}

#[test]
fn the_usage_menu_leads_to_the_servers() {
    let mut rt = window(demo::servers());
    click(&mut rt, "usage");
    assert_eq!(rt.state.menu, Some(Menu::Usage));
    click(&mut rt, "open-servers");
    assert_eq!(rt.state.menu, None);
    assert!(matches!(rt.state.dialog, Some(Dialog::Servers(_))));
}

#[test]
fn background_tasks_are_listed_from_the_header() {
    let mut rt = window(demo::app());
    assert!(!has(&rt, "pick-tasks"));
    assert!(has(&rt, "tasks-mark"), "on its row in the sidebar");
    rt = window(demo::servers());
    click(&mut rt, "pick-tasks");
    assert_eq!(rt.state.menu, Some(Menu::Tasks));
    rt.key(Key::Escape.into());
    rt.frame(0.02);
    assert_eq!(rt.state.menu, None);
}

#[test]
fn each_server_offers_what_suits_it() {
    let mut app = demo::servers();
    app.open_servers();
    let mut rt = window(app);
    assert!(has(&rt, "Reconnect-database"));
    assert!(has(&rt, "Log in-calendar"));
    assert!(has(&rt, "Turn on-design"));
    assert!(!has(&rt, "Reconnect-browser"));
    click(&mut rt, "search-servers");
    rt.key(Key::Text("data".into()).into());
    rt.frame(0.02);
    assert!(has(&rt, "server-database"));
    assert!(!has(&rt, "server-browser"));
}

#[test]
fn signing_in_takes_the_address_the_browser_ends_on() {
    let mut app = demo::servers();
    app.open_servers();
    app.conversation_mut().unwrap().servers.login = Some(Login {
        server: "calendar".into(),
        url: "https://example.com/in".into(),
        takes_address: true,
    });
    let mut rt = window(app);
    assert!(has(&rt, "login-address"));
    assert!(!has(&rt, "Log in-calendar"));
    click(&mut rt, "cancel-login");
    assert!(!has(&rt, "login-address"));
}

#[test]
fn nothing_is_offered_while_claude_is_not_running() {
    let mut app = demo::servers();
    app.open_servers();
    app.conversation_mut().unwrap().running = false;
    app.conversation_mut()
        .unwrap()
        .model
        .info
        .set_servers(&json!([]));
    let rt = window(app);
    assert!(has(&rt, "servers"));
    assert!(rt.find(COMPOSER).is_some());
}

#[test]
fn a_command_written_in_full_runs_at_once() {
    let mut app = demo::servers();
    app.chats.draft.text = rune::edit::TextEdit::new("/mcp");
    assert!(app.typed_own_command());
    app.chats.draft.text = rune::edit::TextEdit::new("/mc");
    assert!(!app.typed_own_command());
}

#[test]
fn what_is_known_never_covers_the_computers_name() {
    for width in [1240.0, 1000.0, 800.0, 720.0] {
        let size = (width, 900.0);
        let mut rt = Runtime::new(demo::servers(), views::root, size, Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);
        let [x, y, w, h] = rt.presented("place").unwrap().0;
        let [known_x, known_y, ..] = rt.presented("known").unwrap().0;
        assert!(x + w <= known_x || y + h <= known_y, "covered at {width}");
        assert!(w > 60.0, "no room for the name at {width}: {w}");
    }
}

#[test]
fn a_question_on_the_side_has_a_dialog_of_its_own() {
    let app = demo::aside();
    let entries = app.conversation().unwrap().model.entries.len();
    let mut rt = window(app);
    for key in ["asked-0", "answer-0", "asked-1", "answer-1", "aside-ask"] {
        assert!(has(&rt, key), "no {key}");
    }
    click(&mut rt, "aside-close");
    assert!(rt.state.dialog.is_none());
    let now = rt.state.conversation().unwrap().model.entries.len();
    assert_eq!(now, entries, "nothing of it is in the conversation");
}
