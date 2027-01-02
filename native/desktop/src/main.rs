//! Mandor's native desktop client: a window around `mandor-ui`, talking to a running Mandor.
//!
//! MANDOR_URL (default http://127.0.0.1:7420), MANDOR_TOKEN or MANDOR_TOKEN_FILE,
//! MANDOR_READONLY=1 (never write), MANDOR_THEME (over the saved one),
//! MANDOR_PROGRAM (the Mandor to start when none runs).

mod tray;

use std::path::PathBuf;
use std::time::Duration;

use mandor_ui::api::{Api, access};
use mandor_ui::app::{
    App, Confirm, Dialog, Frame, From, HIDDEN, LOGIN_ID, Menu, Only, SCHEME, Target,
};
use mandor_ui::conversation::Load;
use mandor_ui::find::Find;
use mandor_ui::settings::Section;
use mandor_ui::{demo, gallery, style, views};
use rune::{AppHandle, AppSpec, Cx, El, Titlebar};

pub const ID: &str = LOGIN_ID;

/// What the window remembers, in the folder of its own.
const LOOK: &str = "window.json";
const SIZE: (f32, f32) = (1240.0, 800.0);

type Scene = (&'static str, fn(&mut App));

/// Made-up content, for pictures: `mandor-native --scene sidebar --snap out.png`.
const SCENES: &[Scene] = &[
    ("sidebar", |a| replace(a, demo::app())),
    ("recent", |a| {
        replace(a, demo::app());
        a.filter = mandor_ui::sessions::Filter::Recent;
    }),
    ("asking", |a| {
        replace(a, demo::app());
        a.open(demo::here("titles"));
    }),
    ("working", |a| {
        replace(a, demo::app());
        a.open(demo::here("config"));
    }),
    ("new", |a| replace(a, demo::new_session())),
    ("new-folder", |a| {
        replace(a, demo::new_session());
        a.menu = Some(Menu::Folder);
    }),
    ("resume", |a| replace(a, demo::resume())),
    ("empty", |a| replace(a, demo::nothing_open())),
    ("folders", |a| {
        replace(a, demo::new_session());
        a.picking = Some(demo::picking());
        a.name_new_folder();
    }),
    ("naming", |a| {
        replace(a, demo::app());
        let name = rune::edit::TextEdit::new("Migrate config loader");
        a.renaming = Some((Target::Session(demo::here("config")), name));
    }),
    ("menu", |a| {
        replace(a, demo::app());
        a.shown = mandor_ui::app::Shown::Session;
        let target = Target::Session(demo::here("stream"));
        a.open_context(target, From::Key("session-menu"));
    }),
    ("chosen", |a| {
        replace(a, demo::app());
        let target = Target::Session(demo::here("titles"));
        a.open_context(target, From::Point(150.0, 360.0));
    }),
    ("chosen-group", |a| {
        replace(a, demo::app());
        let group = Some(a.sections[0].list.groups[0].id.clone());
        let target = Target::Group(demo::here("titles").place, group);
        a.open_context(target, From::Point(150.0, 200.0));
    }),
    ("edit-group", |a| {
        replace(a, demo::app());
        let group = a.sections[0].list.groups[0].id.clone();
        a.edit_group(&demo::here("titles").place, &group);
    }),
    ("edit-group-model", |a| {
        replace(a, demo::app());
        let group = a.sections[0].list.groups[0].id.clone();
        a.edit_group(&demo::here("titles").place, &group);
        a.menu = Some(Menu::GroupModel);
    }),
    ("choices", |a| {
        replace(a, demo::app());
        a.shown = mandor_ui::app::Shown::Session;
        a.menu = Some(Menu::Model);
    }),
    ("choices-older", |a| {
        replace(a, demo::app());
        a.menu = Some(Menu::OlderModels);
    }),
    ("programs", |a| {
        replace(a, demo::app());
        a.open_programs(&demo::here("stream"), From::Key("session-path"));
    }),
    ("restart", |a| {
        replace(a, demo::app());
        (a.update, a.when_idle) = (true, Some(false));
        a.dialog = Some(Dialog::Confirm(Confirm::Restart));
    }),
    ("close", |a| {
        replace(a, demo::app());
        a.dialog = Some(demo::close());
    }),
    ("find", |a| {
        replace(a, demo::app());
        a.shown = mandor_ui::app::Shown::Session;
        a.find = Some(Find {
            text: rune::edit::TextEdit::new("the s"),
            ..Find::default()
        });
    }),
    ("approval", |a| replace(a, demo::approval())),
    ("zoomed", |a| {
        replace(a, demo::app());
        a.zoom = 1.5;
        a.update = true;
    }),
    ("usage", |a| {
        replace(a, demo::servers());
        a.menu = Some(Menu::Usage);
    }),
    ("attention", |a| {
        replace(a, demo::app());
        a.menu = Some(Menu::Attention);
    }),
    ("unread", |a| {
        replace(a, demo::app());
        a.shown = mandor_ui::app::Shown::Session;
        let why = "Mandor's answer is incomplete or too large.".into();
        a.conversation_mut().unwrap().load = Load::Failed(why);
    }),
    ("lost", |a| {
        replace(a, demo::app());
        a.sidebar_open = false;
        a.trouble = Some("Can't reach Mandor".into());
    }),
    ("bell", |a| {
        replace(a, demo::app());
        a.sidebar_open = false;
        a.menu = Some(Menu::Attention);
    }),
    ("tasks", |a| {
        replace(a, demo::servers());
        a.menu = Some(Menu::Tasks);
    }),
    ("aside", |a| {
        replace(a, demo::aside());
    }),
    ("servers", |a| {
        replace(a, demo::servers());
        a.open_servers();
    }),
    ("settings", |a| replace(a, demo::settings(Section::General))),
    ("settings-look", |a| {
        replace(a, demo::settings(Section::Appearance));
        a.settings.as_mut().unwrap().adding = true;
    }),
    ("settings-theme", |a| {
        replace(a, demo::settings(Section::Appearance));
        a.menu = Some(Menu::Theme);
    }),
    ("settings-machines", |a| {
        replace(a, demo::settings(Section::Machines));
    }),
    ("settings-machine", |a| {
        replace(a, demo::settings(Section::Machines));
        let first = a.machines.as_ref().and_then(|m| m.first().cloned());
        a.edit_machine(first.as_ref());
    }),
    ("settings-remote", |a| {
        replace(a, demo::settings(Section::Remote))
    }),
    ("settings-notifications", |a| {
        replace(a, demo::settings(Section::Notifications));
    }),
    ("settings-groups", |a| {
        replace(a, demo::settings(Section::Groups));
    }),
    ("settings-about", |a| {
        replace(a, demo::settings(Section::About))
    }),
    ("question", |a| replace(a, demo::question())),
    ("plan", |a| replace(a, demo::plan())),
    ("limits", |a| {
        replace(a, demo::with_limits(demo::app(), 73.0));
        a.on_phone();
    }),
    ("limits-high", |a| {
        replace(a, demo::with_limits(demo::app(), 84.0));
        a.on_phone();
    }),
    ("limits-list", |a| {
        replace(a, demo::with_limits(demo::app(), 92.0));
        a.on_phone();
        a.shown = mandor_ui::app::Shown::Session;
        a.menu = Some(Menu::Limits);
    }),
    ("limited", |a| replace(a, demo::limited())),
    ("cut-off", |a| replace(a, demo::cut_off())),
    ("unsent", |a| {
        replace(a, demo::unsent());
        a.shown = mandor_ui::app::Shown::Session;
    }),
    ("unfolded", |a| {
        replace(a, demo::app());
        a.toggle_row("work-6");
        a.toggle_row("work-4");
        a.toggle_row("thought-2");
    }),
    // For measuring: far more than anyone scrolls through.
    ("long", |a| replace(a, demo::long(1000))),
    ("terminal", |a| replace(a, demo::terminal())),
    ("split", |a| replace(a, demo::split(2))),
    ("accounts", |a| replace(a, demo::two_accounts())),
    ("accounts-usage", |a| {
        replace(a, demo::two_accounts());
        a.menu = Some(Menu::Usage);
    }),
    ("colored", |a| {
        replace(a, demo::app());
        a.choose_color(Some(6));
    }),
    ("coloring", |a| {
        replace(a, demo::app());
        a.choose_color(Some(2));
        a.menu = Some(mandor_ui::app::Menu::Tint);
    }),
    ("tiled", |a| replace(a, demo::split(4))),
    ("gallery", |a| {
        replace(a, demo::app());
        a.gallery = Some(gallery::view);
    }),
    ("gallery-dialogs", |a| {
        replace(a, demo::new_session());
        a.gallery = Some(gallery::dialogs);
    }),
    ("gallery-terminal", |a| {
        replace(a, demo::terminal());
        a.gallery = Some(gallery::terminal);
    }),
    ("gallery-viewer", |a| {
        replace(a, demo::app());
        a.gallery = Some(gallery::viewer);
    }),
    ("gallery-chat", |a| {
        replace(a, demo::app());
        a.gallery = Some(gallery::chat);
    }),
];

fn replace(app: &mut App, mut with: App) {
    with.fixed_theme = app.fixed_theme.take();
    *app = with;
}

fn view(app: &App, cx: &mut Cx<App>) -> El {
    app.gallery.unwrap_or(views::root)(app, cx)
}

/// Where this program keeps what is its own.
fn own_folder() -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        return Some(home()?.join("Library/Application Support/mandor-native"));
    }
    let set = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from);
    let state = set.filter(|p| p.is_absolute());
    let state = state.or_else(|| Some(home()?.join(".local/state")));
    Some(state?.join("mandor-native"))
}

/// Whether the Mandor to talk to is this computer's, which can be started.
fn own_mandor() -> bool {
    std::env::var_os("MANDOR_URL").is_none()
}

fn load() -> App {
    let readonly = std::env::var("MANDOR_READONLY").is_ok_and(|v| v == "1");
    let found = || access(|name| std::env::var(name).ok());
    let mut app = match found() {
        Ok((url, token)) => {
            let api = Api::new(url, token, readonly).following(move || found().ok());
            App::new(Some(api))
        }
        Err(e) => {
            let mut app = App::new(None);
            app.trouble = Some(format!("{e:#}"));
            app
        }
    };
    if let Some(folder) = own_folder() {
        app.remember_in(folder.join(LOOK));
    }
    if let Some(only) = Only::asked_for() {
        app.limit_to(only);
    }
    app.fixed_theme = std::env::var("MANDOR_THEME").ok();
    app.own_mandor = own_mandor();
    app.built = mandor_ui::built!();
    app
}

/// The window can go to the tray and come back from it.
fn stay(window: AppHandle<App>) {
    let shown = window.clone();
    window.update(move |app, _| app.watch_tray(move |on| tray::show(on, &shown)));
    if own_mandor() && std::env::var("MANDOR_READONLY").as_deref() != Ok("1") {
        window.update(|app, _| app.start_mandor());
    }
    // A window that can't be made would leave a program that nobody sees.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(10));
        if let Some(why) = window.window_error() {
            log::error!("{why}");
            window.quit();
        }
    });
}

fn main() {
    env_logger::init();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let hidden = args.iter().any(|a| a == HIDDEN);
    rune::url_schemes([SCHEME]);
    // Rune finds the links by itself.
    args.retain(|a| a != HIDDEN && !a.starts_with(&format!("{SCHEME}://")));
    let only = Only::asked_for();
    // Not for pictures and tests, nor for a window next to the one there is.
    let main = args.is_empty() && only.is_none();
    if main && own_mandor() && !rune::single_instance(ID) {
        return;
    }
    let window = rune::App::new(AppSpec::<App> {
        min_size: Some((360.0, 420.0)),
        scenes: SCENES,
        families: (style::SANS, style::MONO),
        setup: Some(|app, waker| app.start(waker)),
        poll: Some(App::poll),
        ..AppSpec::new("Mandor", only.as_ref().map_or(SIZE, Only::size), load, view)
    })
    .args(args)
    // The same everywhere, over a desktop that would draw its own frame too.
    .titlebar(Titlebar::new(style::TITLEBAR_H).own_frame(true))
    .on_ime(App::ime)
    .on_focus(App::focus_changed)
    .on_key_capture(App::shortcut)
    .on_popup_menu(App::open_text_menu)
    .on_placement(App::placed)
    .on_close_request(App::close_asked)
    .on_close(App::closing)
    .on_open_url(App::open_address)
    .app_id(ID);
    if !main {
        return window.run();
    }
    let file = own_folder().map(|folder| folder.join(LOOK));
    let kept = file.as_deref().and_then(Frame::kept_in);
    let window = match kept {
        Some(place) => window.window_placement(place),
        None => window,
    };
    let front = window.handle();
    // Started again, with a link or without: with the token of that start, if it has one.
    let window = window.on_open_args(move |_, _, _| front.open());
    let window = window.keep_running();
    stay(window.handle());
    match hidden && file.is_some_and(|f| App::stays_in_tray(&f)) {
        true => window.windowless(),
        false => window,
    }
    .run();
}
