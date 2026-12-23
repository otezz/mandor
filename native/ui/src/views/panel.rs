use rune::El;

use crate::app::{App, Shown};
use crate::components::icons::{BACK, CHAT, TERMINAL};
use crate::components::{drop_note, header_bar, icon_button, main_panel, tile, title};
use crate::sessions::{find, tile_for};
use crate::style::Ui;
use crate::views::{chat, start, terminal};

pub fn view(app: &App, ui: &Ui, beside_sidebar: bool) -> El {
    let mut head = header_bar(ui);
    if ui.narrow {
        head = head.child(
            icon_button(ui, &BACK, "Back to sessions")
                .key("back")
                .on_press(|a: &mut App| a.shown = Shown::List),
        );
    }
    let open = app.current.as_ref().and_then(|at| find(&app.sections, at));
    let body = match open {
        Some((section, s)) => {
            let group = section.list.group_of(s).map_or("", |g| &g.name);
            head = head
                .child(tile(ui, tile_for(s, &section.list)))
                .child(title(ui, group, s.title()));
            let in_terminal = s.kind == "terminal";
            let (icon, other) = match in_terminal {
                true => (&CHAT, "Switch to chat view"),
                false => (&TERMINAL, "Switch to terminal view"),
            };
            head = head.children(chat::header(app, ui)).child(
                icon_button(ui, icon, other)
                    .key("switch-view")
                    .on_press(App::switch_view),
            );
            match in_terminal {
                true => terminal::view(app, ui),
                false => chat::view(app, ui),
            }
        }
        None => {
            head = head.child(title(ui, "", "New session"));
            start::view(app, ui)
        }
    };
    let panel = main_panel(ui, beside_sidebar).child(head).children(body);
    if open.is_some() && app.conversation().is_none() && app.terminal().is_none() {
        return panel;
    }
    panel
        .on_drop_files(App::drop_files)
        .on_drop_hover(|a: &mut App, over, _| a.dropping = over)
        .children(app.dropping.then(|| drop_note(ui)))
}
