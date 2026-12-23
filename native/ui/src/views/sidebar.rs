use rune::{El, PointerPress, Tx};

use crate::app::{App, Dragged, From, Target};
use crate::components::icons::{CLOCK, GEAR, LAPTOP, PEN, PERSON};
use crate::components::{
    empty_line, footer_bar, group_header, icon_button, label_header, landing_mark, nav_button,
    nav_list, place_header, row_list, search_field, session_row, sidebar_panel, tab, tab_bar,
};
use crate::sessions::{Filter, Item, Place, SessionRef, active_count, needs_you};
use crate::style::Ui;

pub fn view(app: &App, ui: &Ui) -> El {
    let rows = app.items();
    sidebar_panel(ui)
        .child(nav(app, ui))
        .child(filters(app, ui))
        .child(with_menu(
            row_list("sessions", rows.iter().map(|i| item(app, ui, i))),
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

/// Can be dropped on, and dragged itself if it `moves`.
fn movable(app: &App, ui: &Ui, row: El, target: &Target, moves: bool) -> El {
    if !app.arranges() {
        return row;
    }
    let row = match app.landing(target) {
        Some(edge) => landing_mark(ui, row, edge),
        None => row,
    };
    let (over, on, own) = (target.clone(), target.clone(), target.clone());
    let row = row
        .on_payload_hover(move |a: &mut App, hover, _| a.drag_over(&over, hover))
        .on_payload_drop_as(move |a: &mut App, dragged: &Dragged, at, _| {
            a.drop_on(&on, dragged, at);
        });
    if moves {
        row.drag_payload(Dragged(own))
    } else {
        row
    }
}

fn nav(app: &App, ui: &Ui) -> El {
    nav_list()
        .child(
            nav_button(ui, &PEN, "New session")
                .key("new-session")
                .on_press(|a: &mut App, tx: &mut Tx| a.new_session(Place::default(), None, tx)),
        )
        .child(
            nav_button(ui, &CLOCK, "Resume a session")
                .key("resume-session")
                .on_press(|a: &mut App, tx: &mut Tx| a.resume_session(Place::default(), tx)),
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

fn item(app: &App, ui: &Ui, item: &Item) -> El {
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
            let target = Target::Group(g.place.clone(), g.id.clone());
            let header = movable(app, ui, header, &target, g.id.is_some());
            with_menu(header, target)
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
                            a.focus_main(tx);
                        }
                    });
            let target = Target::Session(s.at.clone());
            with_menu(movable(app, ui, row, &target, true), target)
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
    footer_bar(ui, &status).child(
        icon_button(ui, &GEAR, "Settings")
            .key("settings")
            .on_press(App::open_settings),
    )
}
