//! Every component in every state, in one picture: `mandor-native --scene gallery`.

use rune::{Cx, El, col, row, text};

use crate::app::App;
use crate::components::icons::{ALL, GEAR, LAPTOP, PANEL, PEN, icon};
use crate::components::*;
use crate::sessions::{GroupRow, Place, RowState, SessionRef, SessionRow, TILE_COLORS, Tile};
use crate::style::{SIDEBAR_W, Ui, space};

const STATES: [(RowState, &str); 5] = [
    (RowState::Asks, "Asks you something"),
    (RowState::Unseen, "Finished, not seen yet"),
    (RowState::Working, "Working"),
    (
        RowState::Idle,
        "Idle, with a title too long to fit in its row",
    ),
    (RowState::Asleep, "Suspended"),
];

fn part(ui: &Ui, name: &str, body: El) -> El {
    col()
        .gap(space::S2)
        .child(text(name).font(ui.small_strong()).color(ui.c.faint))
        .child(body)
}

fn session(state: RowState, title: &str, grouped: bool, current: bool) -> SessionRow {
    SessionRow {
        at: SessionRef {
            place: Place::default(),
            id: title.into(),
        },
        title: title.into(),
        state,
        age: "7h".into(),
        tile: Tile {
            letter: 'L',
            color: 0,
        },
        grouped,
        current,
    }
}

fn group(name: &str, tile: Option<usize>, collapsed: bool) -> GroupRow {
    GroupRow {
        key: name.into(),
        place: Place::default(),
        id: None,
        name: name.into(),
        tile: tile.map(|color| Tile { letter: 'L', color }),
        count: 4,
        collapsed,
        asks: collapsed,
    }
}

pub fn view(app: &App, cx: &mut Cx<App>) -> El {
    let ui = &app.ui(cx.window_size().0);
    focus_ring(ui, cx);
    let list = || col().w(SIDEBAR_W);
    let rows = |grouped| {
        let states =
            STATES.map(|(state, title)| session_row(ui, &session(state, title, grouped, false)));
        list().children(states).child(session_row(
            ui,
            &session(RowState::Idle, "The one on screen", grouped, true),
        ))
    };
    let controls = col()
        .gap(space::S5)
        .child(part(
            ui,
            "Icon button",
            icon_button(ui, &PANEL, "Hide sidebar"),
        ))
        .child(part(
            ui,
            "Navigation button",
            list().child(nav_button(ui, &PEN, "New session")),
        ))
        .child(part(
            ui,
            "Search",
            list().child(search_field(
                ui,
                "gallery-search",
                "Search sessions",
                &app.query,
                |a: &mut App| &mut a.query,
            )),
        ))
        .child(part(
            ui,
            "Tabs",
            tab_bar(ui)
                .child(tab(ui, "All", None, true))
                .child(tab(ui, "Active", Some(7), false)),
        ))
        .child(part(
            ui,
            "Project tiles",
            row().gap(space::S2).children((0..TILE_COLORS).map(|color| {
                let letter = (b'A' + color as u8) as char;
                tile(ui, Tile { letter, color })
            })),
        ))
        .child(part(
            ui,
            "Icons",
            row()
                .gap(space::S3)
                .children(ALL.iter().map(|i| icon(i, ui.c.text))),
        ))
        .child(part(ui, "Text", {
            let lines = [
                ("Small", ui.small()),
                ("Interface", ui.body()),
                ("Reading", ui.reading()),
                ("Heading", ui.heading()),
                ("let code = 1;", ui.code()),
            ];
            col()
                .gap(space::S1)
                .children(lines.map(|(name, font)| text(name).font(font).color(ui.c.text)))
        }));
    let headers = col()
        .gap(space::S5)
        .child(part(ui, "Rows in a group", rows(true)))
        .child(part(ui, "Rows on their own", rows(false)))
        .child(part(
            ui,
            "Headers",
            list()
                .child(group_header(ui, &group("A group", Some(2), false)))
                .child(group_header(ui, &group("A folded group", Some(3), true)))
                .child(group_header(ui, &group("Ungrouped", None, false)))
                .child(label_header(ui, "Inactive", 12))
                .child(place_header(ui, &LAPTOP, "Studio Mac", "Connected"))
                .child(empty_line(ui, "No session matches")),
        ))
        .child(part(
            ui,
            "A sidebar",
            sidebar_panel(ui)
                .h(260.0)
                .child(brand_bar(ui).child(icon_button(ui, &PANEL, "Hide sidebar")))
                .child(nav_list().child(nav_button(ui, &PEN, "New session")))
                .child(row_list(
                    "gallery-rows",
                    [session_row(
                        ui,
                        &session(RowState::Unseen, "A session", false, false),
                    )],
                ))
                .child(
                    footer_bar(ui, "2 sessions need you").child(icon_button(ui, &GEAR, "Settings")),
                ),
        ))
        .child(part(
            ui,
            "Marks",
            row()
                .gap(space::S4)
                .center_y()
                .child(unseen_dot(ui))
                .child(working_mark(ui))
                .child(state_mark(ui, RowState::Asks, "")),
        ));
    screen(ui)
        .padding(space::S5)
        .gap(space::S6)
        .child(controls)
        .child(headers)
        .child(
            main_panel(ui, true)
                .child(header_bar(ui).child(title(ui, "lumen", "Session title")))
                .child(note(
                    ui,
                    "What should Claude work on?",
                    "It starts in ~/code/lumen",
                )),
        )
}
