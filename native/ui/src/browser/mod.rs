//! What the program that runs in a browser does. The page has to come from the Mandor it shows.

mod push;

use std::cell::Cell;

use rune::AppSpec;

use crate::api::Api;
use crate::app::{App, Only};
use crate::version::Built;
use crate::{style, views};

pub use push::{ask, look, on_open as on_notification, turn_off, turn_on};

thread_local!(static BUILT: Cell<Built> = const { Cell::new(Built { manifest: "", number: None }) });

fn load() -> App {
    let window = web_sys::window();
    let address = window.as_ref().map(|w| w.location());
    let from = address.as_ref().and_then(|a| a.origin().ok());
    // The browser has a cookie that lets it in.
    let api = Api::new(from.unwrap_or_default(), String::new(), false);
    let mut app = App::new(Some(api));
    app.built = BUILT.get();
    app.remember_in("mandor/window.json".into());
    let touch = window.is_some_and(|w| push::matches(&w, "(pointer: coarse)"));
    app.in_page(rune::web::current_url().unwrap_or_default(), touch);
    if let Some(only) = Only::asked_for() {
        app.limit_to(only);
    }
    app
}

pub fn run(built: Built) {
    BUILT.set(built);
    rune::App::new(AppSpec::<App> {
        families: (style::SANS, style::MONO),
        setup: Some(|app, waker| {
            // The highlighter is a file of its own here: code gets its colours once that is there.
            let wake = waker.clone();
            rune_kit::syntax::set_web_waker(move || wake());
            app.start(waker);
            app.hear_notifications();
        }),
        poll: Some(App::poll),
        ..AppSpec::new("Mandor", (1240.0, 800.0), load, views::root)
    })
    .on_ime(App::ime)
    .on_focus(App::focus_changed)
    .on_key_capture(App::shortcut)
    .on_popup_menu(App::open_text_menu)
    .on_url_change(App::address_changed)
    .on_close(App::closing)
    .on_quit(|app, _| app.keep_drafts())
    .run();
}
