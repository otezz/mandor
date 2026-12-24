//! What the program that runs in a browser does. The page has to come from the Mandor it shows.

mod push;

use rune::AppSpec;

use crate::api::Api;
use crate::app::{App, Only};
use crate::{style, views};

pub use push::{ask, look, on_open as on_notification, turn_off, turn_on};

/// Where a notification leads when no page was open.
const TOLD: &str = "#session=";

fn load() -> App {
    let window = web_sys::window();
    let address = window.as_ref().map(|w| w.location());
    let from = address.as_ref().and_then(|a| a.origin().ok());
    // The browser has a cookie that lets it in.
    let api = Api::new(from.unwrap_or_default(), String::new(), false);
    let mut app = App::new(Some(api));
    app.remember_in("mandor/window.json".into());
    let touch = window.is_some_and(|w| push::matches(&w, "(pointer: coarse)"));
    let hash = address.and_then(|a| a.hash().ok()).unwrap_or_default();
    app.in_page(rune::web::current_url().unwrap_or_default(), touch);
    if let Some(id) = hash.strip_prefix(TOLD) {
        app.open_told(id);
    }
    if let Some(only) = Only::asked_for() {
        app.limit_to(only);
    }
    app
}

pub fn run() {
    rune::App::new(AppSpec::<App> {
        families: (style::SANS, style::MONO),
        setup: Some(|app, waker| {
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
    .on_url_change(App::went_back)
    .on_close(App::closing)
    .on_quit(|app, _| app.keep_drafts())
    .run();
}
