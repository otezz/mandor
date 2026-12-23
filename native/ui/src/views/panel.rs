use rune::El;

use crate::app::{App, From, Shown, Target};
use crate::components::icons::{BACK, MORE};
use crate::components::{drop_note, header_bar, icon_button, main_panel, tile, title};
use crate::sessions::{SessionRef, find, tile_for};
use crate::style::Ui;
use crate::views::{chat, start, terminal};

/// Opens the menu of the session on screen.
const MENU: &str = "session-menu";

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
            let at = SessionRef {
                place: section.place.clone(),
                id: s.id.clone(),
            };
            head = head.children(chat::header(app, ui)).child(
                icon_button(ui, &MORE, "Session menu")
                    .key(MENU)
                    .on_press(move |a: &mut App| {
                        a.open_context(Target::Session(at.clone()), From::Key(MENU));
                    }),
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
