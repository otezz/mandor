//! The screens, put together from `components`.

mod chat;
mod connect;
mod menus;
mod panel;
mod settings;
mod sidebar;
mod start;
mod terminal;

pub(crate) use chat::hits;

use rune::{Cx, El, Tx};

use crate::app::{App, Confirm, Dialog, Menu};
use crate::components::icons::{CLOSE, PANEL, PEN};
use crate::components::{
    attention_bell, banner, icon_button, keyboard, link_button, mini_button, panes, screen,
    title_bar, toast,
};
use crate::sessions::{Place, attention, needs_you};
use crate::style::Ui;

/// While Mandor doesn't answer.
const LOST: &str = "Can't reach Mandor. What you see may be out of date; trying again.";

pub fn root(app: &App, cx: &mut Cx<App>) -> El {
    app.saw_window(cx.window_size(), cx.is_maximized());
    cx.zoom(app.zoom);
    let ui = app.ui(cx.window_size().0);
    keyboard(&ui, cx);
    cx.caption_color(ui.c.quiet);
    let clear = {
        let [top, right, bottom, left] = cx.safe_area();
        [top, right, bottom.max(cx.keyboard_inset()), left]
    };
    if let Some(page) = &app.connecting {
        return screen(&ui, clear).child(connect::page(&ui, page));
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
    screen(&ui, clear)
        .child(title_bar(&ui, cx.chrome_insets(), window_buttons(app, &ui)))
        .children(lost.map(|_| banner(&ui, LOST)))
        .child(panes(sidebar.into_iter().chain(panel)))
        .children(chat::suggestions(app, &ui))
        .children(chat::open_menu(app, &ui))
        .children(settings::open_menu(app, &ui))
        .children(chat::viewer(app, &ui))
        .children(sidebar::attention_menu(app, &ui))
        .children(menus::overlays(app, &ui))
        .children(start::folders(app, &ui))
        .children(start::open_menu(app, &ui))
        .children(menus::text_menu(app, &ui))
        .children(app.said().map(|said| toast(&ui, &said.words, said.error)))
}

/// What stays in reach whether or not the sidebar is there.
fn window_buttons(app: &App, ui: &Ui) -> Vec<El> {
    if app.only_session() {
        return Vec::new();
    }
    let found = attention(&app.sections, app.current.as_ref());
    let listed = !found.is_empty() || app.menu == Some(Menu::Attention);
    let bell = (listed && !sidebar::sidebar_shown(app, ui)).then(|| {
        let asks = found.iter().any(|a| a.asks);
        let bell = attention_bell(ui, found.len(), asks, &needs_you(&found));
        sidebar::opens_attention(bell)
    });
    if ui.narrow {
        return bell.into_iter().collect();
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
    let update = (app.update && !app.update_later).then(|| {
        link_button(ui, "Restart to update")
            .key("update")
            .on_press(|a: &mut App| a.dialog = Some(Dialog::Confirm(Confirm::Restart)))
    });
    let later = update.is_some().then(|| {
        mini_button(ui, &CLOSE, "Not now")
            .key("update-later")
            .on_press(|a: &mut App| a.update_later = true)
    });
    [Some(toggle), (!open).then_some(new), bell, update, later]
        .into_iter()
        .flatten()
        .collect()
}
