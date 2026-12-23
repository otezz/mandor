//! The screens, put together from `components`.

mod chat;
mod menus;
mod panel;
mod settings;
mod sidebar;
mod start;
mod terminal;

pub(crate) use chat::hits;

use rune::{Cx, El, Tx};

use crate::app::{App, Confirm, Dialog, Shown};
use crate::components::icons::{PANEL, PEN};
use crate::components::{icon_button, keyboard, link_button, panes, screen, title_bar, toast};
use crate::sessions::Place;
use crate::style::Ui;

pub fn root(app: &App, cx: &mut Cx<App>) -> El {
    cx.zoom(app.zoom);
    let ui = app.ui(cx.window_size().0);
    keyboard(&ui, cx);
    cx.caption_color(ui.c.quiet);
    let (list, main) = if ui.narrow {
        (app.shown == Shown::List, app.shown == Shown::Session)
    } else {
        (app.sidebar_open, true)
    };
    let sidebar = list.then(|| sidebar::view(app, &ui));
    let panel = main.then(|| match &app.settings {
        Some(page) => settings::view(app, &ui, page, list),
        None if app.start.page => start::page(app, &ui, list),
        None => panel::view(app, &ui, list),
    });
    screen(&ui)
        .child(title_bar(&ui, cx.chrome_insets(), window_buttons(app, &ui)))
        .child(panes(sidebar.into_iter().chain(panel)))
        .children(chat::suggestions(app, &ui))
        .children(chat::open_menu(app, &ui))
        .children(settings::open_menu(app, &ui))
        .children(chat::viewer(app, &ui))
        .children(menus::overlays(app, &ui))
        .children(start::folders(app, &ui))
        .children(start::open_menu(app, &ui))
        .children(menus::text_menu(app, &ui))
        .children(app.said().map(|words| toast(&ui, words)))
}

/// What stays in reach whether or not the sidebar is there.
fn window_buttons(app: &App, ui: &Ui) -> Vec<El> {
    if ui.narrow {
        return Vec::new();
    }
    let open = app.sidebar_open;
    let label = if open { "Hide sidebar" } else { "Show sidebar" };
    let toggle = icon_button(ui, &PANEL, label)
        .key("toggle-sidebar")
        .on_press(|a: &mut App| a.sidebar_open = !a.sidebar_open);
    let new = icon_button(ui, &PEN, "New session")
        .key("title-new-session")
        .on_press(|a: &mut App, tx: &mut Tx| {
            a.new_session(Place::default(), None, tx);
        });
    let update = app.update.then(|| {
        link_button(ui, "Restart to update")
            .key("update")
            .on_press(|a: &mut App| a.dialog = Some(Dialog::Confirm(Confirm::Restart)))
    });
    [Some(toggle), (!open).then_some(new), update]
        .into_iter()
        .flatten()
        .collect()
}
