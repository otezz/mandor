//! The screens, put together from `components`.

mod chat;
mod panel;
mod sidebar;

use rune::{Cx, El};

use crate::app::{App, Shown};
use crate::components::{focus_ring, screen};

pub fn root(app: &App, cx: &mut Cx<App>) -> El {
    let ui = app.ui(cx.window_size().0);
    focus_ring(&ui, cx);
    let (list, main) = if ui.narrow {
        (app.shown == Shown::List, app.shown == Shown::Session)
    } else {
        (app.sidebar_open, true)
    };
    let mut root = screen(&ui);
    if list {
        root = root.child(sidebar::view(app, &ui));
    }
    if main {
        root = root.child(panel::view(app, &ui, list));
    }
    root.children(chat::open_menu(app, &ui))
}
