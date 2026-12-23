//! Mandor's sessions on an iPhone: the interface of `mandor-ui` in its narrow layout.

use std::path::PathBuf;

use mandor_ui::api::Api;
use mandor_ui::app::App;
use mandor_ui::{demo, style, views};
use rune::AppSpec;

/// The Mandor that a test in the simulator names, instead of asking for it.
fn given() -> Option<Api> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let (url, token) = (std::env::var("MANDOR_URL"), std::env::var("MANDOR_TOKEN"));
    Some(Api::new(url.ok()?, token.ok()?, false))
}

/// Made-up sessions instead of a Mandor, a few hundred entries long with `MANDOR_DEMO=long`.
fn made_up() -> Option<App> {
    let demo = std::env::var("MANDOR_DEMO").ok();
    let mut app = match demo.filter(|_| cfg!(debug_assertions))?.as_str() {
        "long" => demo::long(100),
        _ => demo::app(),
    };
    app.on_phone();
    Some(app)
}

fn load() -> App {
    if let Some(app) = made_up() {
        return app;
    }
    let mut app = App::new(given());
    app.on_phone();
    if let Some(home) = std::env::var_os("HOME") {
        app.remember_in(PathBuf::from(home).join("Library/Application Support/mandor/window.json"));
    }
    app
}

fn main() {
    rune::App::new(AppSpec::<App> {
        families: (style::SANS, style::MONO),
        setup: Some(|app, waker| {
            if !app.is_made_up() {
                app.start(waker);
            }
        }),
        poll: Some(App::poll),
        ..AppSpec::new("Mandor", (393.0, 852.0), load, views::root)
    })
    .on_ime(App::ime)
    .on_focus(App::focus_changed)
    .on_key_capture(App::shortcut)
    .on_popup_menu(App::open_text_menu)
    .on_close(App::closing)
    .run();
}
