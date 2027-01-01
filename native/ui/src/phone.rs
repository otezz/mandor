//! The whole of the phone programs, which only start it.

use std::cell::Cell;
use std::path::PathBuf;

use rune::{AppSpec, ColorScheme, Tx};

use crate::api::Api;
use crate::app::{App, Camera, Device, Scanner, Shared};
use crate::version::Built;
use crate::{demo, style, views};

/// The Mandor that a test names, instead of asking for it.
fn given() -> Option<Api> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let (url, token) = (std::env::var("MANDOR_URL"), std::env::var("MANDOR_TOKEN"));
    Some(Api::new(url.ok()?, token.ok()?, false))
}

/// Made-up sessions instead of a Mandor, a few hundred entries long with `MANDOR_DEMO=long`, or
/// in a terminal with `MANDOR_DEMO=terminal`.
fn made_up() -> Option<App> {
    let demo = std::env::var("MANDOR_DEMO").ok();
    let app = match demo.filter(|_| cfg!(debug_assertions))?.as_str() {
        "long" => demo::long(100),
        "terminal" => demo::terminal(),
        _ => demo::app(),
    };
    Some(app)
}

/// Where this app's own files go.
fn folder() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    return rune::android::files_dir();
    #[cfg(not(target_os = "android"))]
    {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        Some(home.join("Library/Application Support/mandor"))
    }
}

/// What the phone's own program can do besides.
#[derive(Clone, Copy, Default)]
pub struct Phone {
    pub built: Built,
    /// Notifications while the app is closed.
    pub device: Option<&'static dyn Device>,
    pub scanner: Option<&'static dyn Scanner>,
    /// Takes pictures for a message.
    pub camera: Option<&'static dyn Camera>,
    /// The folder where the app's part in the share sheet leaves things, if it has one.
    pub shared: Option<fn() -> Option<PathBuf>>,
}

thread_local!(static PHONE: Cell<Phone> = const { Cell::new(Phone { built: Built { manifest: "", number: None }, device: None, scanner: None, camera: None, shared: None }) });

fn load() -> App {
    let phone = PHONE.get();
    let made_up = made_up();
    let demo = made_up.is_some();
    let mut app = made_up.unwrap_or_else(|| App::new(given()));
    app.built = phone.built;
    app.on_phone();
    if let Some(camera) = phone.camera {
        app.on_camera(camera);
    }
    if demo {
        return app;
    }
    if let Some(device) = phone.device {
        app.on_device(device);
    }
    if let Some(scanner) = phone.scanner {
        app.on_scanner(scanner);
    }
    if let Some(folder) = folder() {
        app.remember_in(folder.join("window.json"));
    }
    app
}

/// Asks for a session for what came through the share sheet.
fn take_shared(app: &mut App) {
    let from = PHONE.get().shared.and_then(|folder| folder());
    let (Some(from), Some(own)) = (from, folder()) else {
        return;
    };
    if let Some(shared) = Shared::take(&from, &own.join("shared")) {
        app.share(shared);
    }
}

/// Has the phone draw its clock and battery to be read on the chosen theme.
fn match_bars(app: &App, tx: &mut Tx) {
    thread_local!(static TOLD: Cell<Option<bool>> = const { Cell::new(None) });
    let dark = app.ui(0.0).dark;
    if TOLD.replace(Some(dark)) != Some(dark) {
        tx.set_color_scheme(match dark {
            true => ColorScheme::Dark,
            false => ColorScheme::Light,
        });
    }
}

pub fn run_with(phone: Phone) {
    PHONE.set(phone);
    run();
}

pub fn run() {
    rune::App::new(AppSpec::<App> {
        families: (style::SANS, style::MONO),
        setup: Some(|app, waker| {
            if !app.is_made_up() {
                app.start(waker);
            }
        }),
        poll: Some(|app, clock, tx| {
            let changed = app.poll(clock, tx);
            match_bars(app, tx);
            changed
        }),
        ..AppSpec::new("Mandor", (393.0, 852.0), load, views::root)
    })
    // As the first theme is. Android's window isn't there yet when the app tells it at first.
    .color_scheme(ColorScheme::Dark)
    .on_ime(App::ime)
    .on_focus(|app: &mut App, focused, tx| {
        app.focus_changed(focused, tx);
        if focused {
            take_shared(app);
        }
    })
    .on_key_capture(App::shortcut)
    .on_popup_menu(App::open_text_menu)
    .on_open_url(|app: &mut App, url, tx| {
        app.open_address(url, tx);
        take_shared(app);
    })
    .on_share(|app: &mut App, given, _| {
        let (title, text) = (given.subject.as_deref(), given.text.as_deref());
        app.share(Shared::new(title, text, given.files.clone()));
    })
    .on_close(App::closing)
    .run();
}
