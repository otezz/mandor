//! What the program that runs in a browser does. The page has to come from the Mandor it shows.

use rune::AppSpec;

use crate::api::Api;
use crate::app::{App, Only};
use crate::{style, views};

fn load() -> App {
    let from = web_sys::window().and_then(|w| w.location().origin().ok());
    // The browser has a cookie that lets it in.
    let api = Api::new(from.unwrap_or_default(), String::new(), false);
    let mut app = App::new(Some(api));
    app.remember_in("mandor/window.json".into());
    if let Some(only) = Only::asked_for() {
        app.limit_to(only);
    }
    app
}

pub fn run() {
    rune::App::new(AppSpec::<App> {
        families: (style::SANS, style::MONO),
        setup: Some(|app, waker| app.start(waker)),
        poll: Some(App::poll),
        ..AppSpec::new("Mandor", (1240.0, 800.0), load, views::root)
    })
    .on_ime(App::ime)
    .on_focus(App::focus_changed)
    .on_key_capture(App::shortcut)
    .on_popup_menu(App::open_text_menu)
    .on_close(App::closing)
    .on_quit(|app, _| app.keep_drafts())
    .run();
}
