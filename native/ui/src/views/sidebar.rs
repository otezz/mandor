use rune::{El, PointerPress, Tx};

use crate::app::{App, From, Target};
use crate::components::icons::{GEAR, LAPTOP, PEN, PERSON};
use crate::components::{
    empty_line, footer_bar, group_header, icon_button, label_header, nav_button, nav_list,
    place_header, row_list, search_field, session_row, sidebar_panel, tab, tab_bar,
};
use crate::sessions::{Filter, Item, Place, SessionRef, active_count, needs_you};
use crate::style::Ui;

pub fn view(app: &App, ui: &Ui) -> El {
    let rows = app.items();
    sidebar_panel(ui)
        .child(nav(app, ui))
        .child(filters(app, ui))
        .child(with_menu(
            row_list("sessions", rows.iter().map(|i| item(ui, i))),
            Target::Group(Place::default(), None),
        ))
        .child(footer(app, ui))
}

/// A right click opens the menu of `target`.
fn with_menu(el: El, target: Target) -> El {
    el.on_secondary_press(move |a: &mut App, at: PointerPress, _: &mut Tx| {
        a.open_context(target.clone(), From::Point(at.x, at.y));
    })
}

fn nav(app: &App, ui: &Ui) -> El {
    nav_list()
        .child(
            nav_button(ui, &PEN, "New session")
                .key("new-session")
                .on_press(|a: &mut App, tx: &mut Tx| a.new_session(Place::default(), None, tx)),
        )
        .child(search_field(
            ui,
            "search",
            "Search sessions",
            &app.query,
            |a: &mut App| &mut a.query,
        ))
}

fn filters(app: &App, ui: &Ui) -> El {
    let active = active_count(&app.sections);
    let choices = [
        ("All", Filter::All, None),
        ("Active", Filter::Active, Some(active)),
        ("Recent", Filter::Recent, None),
    ];
    tab_bar(ui).children(choices.map(|(label, filter, count)| {
        tab(ui, label, count, app.filter == filter)
            .key(format!("filter-{label}"))
            .on_press(move |a: &mut App| a.filter = filter)
    }))
}

fn item(ui: &Ui, item: &Item) -> El {
    match item {
        Item::Heading(h) => {
            let icon = if h.machine { &LAPTOP } else { &PERSON };
            let header = place_header(ui, icon, &h.name, &h.note).key(format!("place-{}", h.name));
            match &h.trouble {
                Some(trouble) => header.help(trouble.as_str()),
                None => header,
            }
        }
        Item::Label { name, count } => label_header(ui, name, *count).key(format!("label-{name}")),
        Item::Empty(text) => empty_line(ui, text).key("empty"),
        Item::Group(g) => {
            let group = g.clone();
            let header = group_header(ui, g)
                .key(format!("group-{}", g.key))
                .on_press(move |a: &mut App| a.toggle_group(&group));
            with_menu(header, Target::Group(g.place.clone(), g.id.clone()))
        }
        Item::Session(s) => {
            let (at, narrow) = (s.at.clone(), ui.narrow);
            let row =
                session_row(ui, s)
                    .key(row_key(&s.at))
                    .on_press(move |a: &mut App, tx: &mut Tx| {
                        tx.instant();
                        a.open(at.clone());
                        if !narrow {
                            tx.focus_when_shown(a.main_field(), false);
                        }
                    });
            with_menu(row, Target::Session(s.at.clone()))
        }
    }
}

pub fn row_key(at: &SessionRef) -> String {
    let place = |p: &Option<String>| p.clone().unwrap_or_default();
    let (machine, profile) = (place(&at.place.machine), place(&at.place.profile));
    format!("session-{machine}-{profile}-{}", at.id)
}

fn footer(app: &App, ui: &Ui) -> El {
    let status = match &app.trouble {
        Some(trouble) => trouble.clone(),
        None => needs_you(&app.sections),
    };
    footer_bar(ui, &status).child(icon_button(ui, &GEAR, "Settings").key("settings"))
}
