//! The screens, put together from `components`.

mod chat;
mod connect;
mod limits;
mod menus;
mod panel;
mod settings;
mod sidebar;
mod start;
mod terminal;

pub(crate) use chat::hits;

use rune::{Cx, Drag, El, Phase, Side, SwipeEdge, Tx};

use crate::app::{App, Menu, UNREACHABLE};
use crate::components::icons::{PALETTE, PANEL, PEN};
use crate::components::{
    attention_bell, banner, color_sample, icon_button, keyboard, link_button, menu, menu_item_with,
    panes, screen, surfaced, title_bar, toast,
};
use crate::sessions::{Place, attention, needs_you};
use crate::style::{TILE_NAMES, Ui};

/// Where a swipe back begins, from the edge, and how far it goes at least.
const EDGE: f32 = 24.0;
const SWIPED: f32 = 60.0;

/// While Mandor doesn't answer.
const STARTING: &str = "Starting Mandor. Your sessions come back by themselves.";
const LOST: &str = "Can't reach Mandor. What you see may be out of date; trying again.";

/// How much larger everything gets for the text size that is set on the phone. The largest ones,
/// three times the usual, would leave no room for a line; smaller ones would be hard to touch.
fn text_scale(system: f32) -> f32 {
    system.clamp(0.9, 1.6)
}

pub fn root(app: &App, cx: &mut Cx<App>) -> El {
    let scale = if app.phone {
        text_scale(cx.system_text_scale())
    } else {
        1.0
    };
    let (w, h) = cx.window_size();
    app.saw_window((w / scale, h / scale), cx.is_maximized());
    cx.zoom(app.zoom * scale);
    let mut ui = app.ui(cx.window_size().0);
    keyboard(&ui, cx);
    let bar = app.color.map_or(ui, |color| ui.on_tile(color));
    cx.caption_color(bar.c.quiet);
    ui.clear = {
        let [top, right, bottom, left] = cx.safe_area();
        // Told as if there were no zoom.
        let zoom = app.zoom * scale;
        [top, right, bottom.max(cx.keyboard_inset()), left].map(|inset| inset / zoom)
    };
    if let Some(page) = &app.connecting {
        let page = connect::page(&ui, page, app.can_scan());
        return goes_back(app, surfaced(&ui, screen(&ui))).child(page);
    }
    let list = sidebar::sidebar_shown(app, &ui);
    let main = !list || !ui.narrow;
    let any = app.sections.iter().any(|s| !s.list.sessions.is_empty());
    let lost = app.trouble.as_ref().filter(|_| any);
    let sidebar = list.then(|| sidebar::view(app, &ui));
    let panel = main.then(|| match &app.settings {
        Some(page) => settings::view(app, &ui, page, list),
        None if app.start.page => start::page(app, &ui, list),
        None => panel::view(app, &ui, list),
    });
    let screen = match (app.phone, list) {
        (true, false) => surfaced(&ui, screen(&ui)),
        _ => screen(&ui),
    };
    let screen = goes_back(app, screen);
    // A phone has no window to move, and its screen is small, also in a browser.
    let small = app.phone || (cfg!(target_arch = "wasm32") && ui.narrow);
    let title_bar = (!small).then(|| {
        let buttons = window_buttons(app, &bar);
        title_bar(&bar, cx.chrome_insets(), buttons, color_button(&bar))
    });
    let limits = small.then(|| limits::line(app, &ui)).flatten();
    let root = screen
        .children(title_bar)
        .children(limits)
        .children(lost.map(|why| {
            let others = app.computers.iter().next().is_some();
            let words = match others.then(|| app.main_name()) {
                _ if app.starting => STARTING.into(),
                Some(name) if why == UNREACHABLE => {
                    format!(
                        "Can't reach {name}. What you see of it may be out of date; trying again."
                    )
                }
                Some(name) => format!("{name}: {why}"),
                None if why == UNREACHABLE => LOST.into(),
                None => why.clone(),
            };
            let start = (app.own_mandor && why == UNREACHABLE && !app.starting).then(|| {
                link_button(&ui, "Start Mandor")
                    .key("start-mandor")
                    .on_press(App::start_mandor)
            });
            banner(&ui, &words, start)
        }))
        .child(panes(sidebar.into_iter().chain(panel)))
        .children(chat::suggestions(app, &ui))
        .children(chat::open_menu(app, &ui))
        .children(settings::open_menu(app, &ui))
        .children(chat::viewer(app, &ui))
        .children(sidebar::attention_menu(app, &ui))
        .children(limits::list(app, &ui))
        .children(color_menu(app, &ui))
        .children(menus::overlays(app, &ui))
        .children(settings::group_menu(app, &ui))
        .children(start::folders(app, &ui))
        .children(start::open_menu(app, &ui))
        .children(menus::text_menu(app, &ui))
        .children(app.said().map(|said| toast(&ui, &said.words, said.error)));
    match app.push() {
        Some(_) => root.on_paste_content(App::paste_in_page),
        None => root,
    }
}

/// A phone's ways back: a swipe from the edge, and Android's Back. Android only asks an app that
/// listens for it, and leaves the app otherwise; what isn't taken here comes as Escape.
fn goes_back(app: &App, screen: El) -> El {
    if !app.phone || !app.can_step_back() {
        return screen;
    }
    screen
        .on_back_gesture(|_: &mut App, _, _| false)
        .on_edge_drag(
            SwipeEdge::Left,
            EDGE,
            |a: &mut App, drag: &mut Drag, _: &mut Tx| {
                if drag.phase == Phase::Up && !drag.cancelled() && drag.dx > SWIPED {
                    a.go_back();
                }
            },
        )
}

/// How many sessions want a look, where the sidebar doesn't say so.
fn bell(app: &App, ui: &Ui) -> Option<El> {
    let found = attention(&app.sections, app.current.as_ref());
    let listed = !found.is_empty() || app.menu == Some(Menu::Attention);
    (listed && !sidebar::sidebar_shown(app, ui)).then(|| {
        let asks = found.iter().any(|a| a.asks);
        let bell = attention_bell(ui, found.len(), asks, &needs_you(&found));
        sidebar::opens_attention(bell)
    })
}

/// What stays in reach whether or not the sidebar is there.
fn sidebar_button(app: &App, ui: &Ui) -> El {
    let open = app.sidebar_open;
    let label = if open { "Hide sidebar" } else { "Show sidebar" };
    icon_button(ui, &PANEL, label)
        .key("toggle-sidebar")
        .on_press(|a: &mut App| a.sidebar_open = !a.sidebar_open)
}

/// For the top of what is there without the sidebar, on a phone that is held sideways or a
/// tablet: those have no title bar for it.
fn brings_sidebar(app: &App, ui: &Ui) -> Option<El> {
    let hidden = !ui.narrow && !app.sidebar_open && !app.only_session();
    (app.phone && hidden).then(|| sidebar_button(app, ui))
}

/// Gives this window's title bar a colour, to tell windows apart.
fn color_button(ui: &Ui) -> El {
    icon_button(ui, &PALETTE, "Window color")
        .key(Menu::Tint.key())
        .on_press(|a: &mut App| a.menu = Some(Menu::Tint))
}

fn color_menu(app: &App, ui: &Ui) -> Option<El> {
    app.menu.filter(|m| *m == Menu::Tint)?;
    let item = |color: Option<usize>, name: &str| {
        menu_item_with(ui, color_sample(ui, color), name, app.color == color)
            .key(format!("color-{name}"))
            .on_press(move |a: &mut App| {
                a.menu = None;
                a.choose_color(color);
            })
    };
    let colors = TILE_NAMES.iter().enumerate();
    let items: Vec<El> = [item(None, "None")]
        .into_iter()
        .chain(colors.map(|(i, name)| item(Some(i), name)))
        .collect();
    let close = |a: &mut App| a.menu = None;
    let head = "This window's color";
    Some(menu(ui, Menu::Tint.key(), Side::Bottom, head, items, close))
}

fn window_buttons(app: &App, ui: &Ui) -> Vec<El> {
    if app.only_session() {
        return Vec::new();
    }
    let bell = bell(app, ui);
    if ui.narrow {
        return bell.into_iter().collect();
    }
    let open = app.sidebar_open;
    let new = icon_button(ui, &PEN, "New session")
        .key("title-new-session")
        .on_press(|a: &mut App, tx: &mut Tx| {
            a.new_session(Place::default(), None, tx);
        });
    [Some(sidebar_button(app, ui)), (!open).then_some(new), bell]
        .into_iter()
        .flatten()
        .collect()
}
