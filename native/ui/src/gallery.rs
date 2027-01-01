//! Every component in every state, in a few pictures: `mandor-native --scene gallery` for the
//! sidebar's, `gallery-chat` for the conversation's.

use rune::{Cx, El, Tx, col, row, text};

use crate::app::App;
use crate::chat::diff::diff;
use crate::components::icons::{
    ALL, CHEVRON_DOWN, CHEVRON_UP, CODE, DOWN, EYE, GEAR, KEYBOARD, LAPTOP, MOON, PALETTE, PANEL,
    PEN, PICTURE, RESTART, TERMINAL, UP, icon, quiet_icon,
};
use crate::components::terminal::Rows;
use crate::components::*;
use crate::limits::Level;
use crate::sessions::{
    Edge, GroupRow, Heading, Place, PlaceRow, RowState, SessionRef, SessionRow, TILE_COLORS, Tile,
};
use crate::style::{SIDEBAR_W, Ui, space};
use crate::terminal::Drawn;

const STATES: [(RowState, &str); 6] = [
    (RowState::Asks, "Asks you something"),
    (RowState::Unseen, "Finished, not seen yet"),
    (RowState::Working, "Working"),
    (
        RowState::Idle,
        "Idle, with a title too long to fit in its row",
    ),
    (RowState::Asleep, "Suspended"),
    (RowState::Exited, "Ended by itself"),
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
        stopped: (state == RowState::Exited)
            .then(|| ("continues 01:10".into(), "It reached the usage limit")),
        tile: Tile {
            letter: 'L',
            color: 0,
        },
        pinned: matches!(state, RowState::Idle | RowState::Asleep) && grouped,
        tasks: usize::from(state == RowState::Idle) * 2,
        live: true,
        muted: state == RowState::Asleep,
        yolo: state == RowState::Asleep,
        pr: None,
        cwd: String::new(),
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
        dir: None,
    }
}

fn place(collapsed: bool) -> PlaceRow {
    PlaceRow {
        key: format!("gallery-{collapsed}"),
        place: Place::default(),
        heading: Heading {
            name: "Studio Mac".into(),
            note: "Connected".into(),
            ..Heading::default()
        },
        count: 3,
        first: false,
        collapsed,
        asks: true,
    }
}

pub fn view(app: &App, cx: &mut Cx<App>) -> El {
    let ui = &app.ui(cx.window_size().0);
    keyboard(ui, cx);
    let list = || col().w(SIDEBAR_W);
    let rows = |grouped| {
        let states = STATES
            .map(|(state, title)| session_row(ui, &session(state, title, grouped, false), None));
        list().children(states).child(session_row(
            ui,
            &session(RowState::Idle, "The one on screen", grouped, true),
            None,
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
            "Program buttons",
            col().child(
                header_bar(ui)
                    .child(program_button(
                        ui,
                        program_icon(ui, None, &CODE),
                        "Open in VS Code",
                    ))
                    .child(more_button(ui, "Open in another program", false)),
            ),
        ))
        .child(part(
            ui,
            "Title bar",
            list().child(title_bar(
                ui,
                cx.chrome_insets(),
                [icon_button(ui, &PANEL, "Hide sidebar")],
                icon_button(ui, &PALETTE, "Window color"),
            )),
        ))
        .child(part(
            ui,
            "Title bar with a color",
            list().child({
                let ui = &ui.on_tile(6);
                title_bar(
                    ui,
                    cx.chrome_insets(),
                    [icon_button(ui, &PANEL, "Hide sidebar")],
                    icon_button(ui, &PALETTE, "Window color"),
                )
            }),
        ))
        .child(part(
            ui,
            "Top of a phone's page",
            surfaced(
                ui,
                list().child(page_head(
                    ui,
                    "Mandor",
                    [icon_button(ui, &PEN, "New session")],
                )),
            ),
        ))
        .child(part(
            ui,
            "What another app shares",
            list()
                .child(shared_line(ui, false, "2 pictures"))
                .child(shared_line(ui, true, "A link worth reading")),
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
            "Another name for a row",
            list().child(name_field(
                ui,
                "gallery-name",
                &app.query,
                |a: &mut App| &mut a.query,
                |_: &mut App, _, _| {},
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
                .max_w(288.0)
                .flex_wrap()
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
                .child(place_header(ui, &LAPTOP, &place(false)))
                .child(place_header(ui, &LAPTOP, &place(true)))
                .child(row_actions(
                    ui,
                    session_row(
                        ui,
                        &session(RowState::Idle, "Point here for its buttons", true, false),
                        Some(pr_mark(ui, 12)),
                    ),
                    [
                        kept_mark(pr_mark(ui, 12)),
                        mini_button(ui, &MOON, "Suspend"),
                    ],
                ))
                .child(chosen_row(
                    ui,
                    session_row(
                        &ui.on_control(),
                        &session(RowState::Idle, "Its menu is open", true, false),
                        None,
                    ),
                ))
                .child(chosen_row(
                    ui,
                    group_header(ui, &group("A group with its menu open", Some(2), false)),
                ))
                .child(empty_line(ui, "No session matches")),
        ))
        .child(part(ui, "Where a dragged row lands", {
            let onto = |title, edge| {
                let row = session_row(ui, &session(RowState::Idle, title, true, false), None);
                landing_mark(ui, row, edge)
            };
            let folded = group_header(ui, &group("Into a group", Some(2), false));
            list()
                .child(landing_mark(ui, folded, Edge::Inside))
                .child(onto("Above this one", Edge::Above))
                .child(onto("Below this one", Edge::Below))
        }))
        .child(part(
            ui,
            "A sidebar",
            sidebar_panel(ui)
                .h(260.0)
                .child(nav_list().child(nav_button(ui, &PEN, "New session")))
                .child(row_list(
                    "gallery-rows",
                    [session_row(
                        ui,
                        &session(RowState::Unseen, "A session", false, false),
                        None,
                    )],
                ))
                .child(
                    footer_bar(attention_line(ui, true, "2 sessions need you"))
                        .child(icon_button(ui, &GEAR, "Settings")),
                )
                .child(
                    footer_bar(footer_text(ui, "Nothing needs you")).child(notice_button(
                        ui,
                        &RESTART,
                        "Restart Mandor to update it",
                    )),
                )
                .child(banner(
                    ui,
                    "Can't reach Mandor",
                    Some(link_button(ui, "Start Mandor")),
                )),
        ))
        .child(part(
            ui,
            "Marks",
            row()
                .gap(space::S4)
                .center_y()
                .child(unseen_dot(ui))
                .child(working_mark(ui))
                .child(state_mark(ui, RowState::Asks, ""))
                .child(pin_mark(ui)),
        ));
    let body = [
        controls,
        headers,
        main_panel(ui, true).child(
            whole_panel()
                .child(header_bar(ui).child(title_with(
                    title(ui, "lumen", "Session title"),
                    path_button(ui, path_line(ui, "~/code/lumen", "main"), "Open the folder"),
                )))
                .child(note(
                    ui,
                    "What should Claude work on?",
                    "It starts in ~/code/lumen",
                )),
        ),
        split_panel(
            ui,
            true,
            vec![
                pane(ui, true).child(header_bar(ui).child(title(ui, "", "Has the keyboard"))),
                pane(ui, false).child(resting_field(ui, "Message Claude", "")),
                pane(ui, false).child(resting_field(ui, "", "Half a message")),
            ],
        ),
    ];
    screen(ui).child(panes(body).padding(space::S5).gap(space::S6))
}

/// The terminal's components, and what floats over a screen.
pub fn terminal(app: &App, cx: &mut Cx<App>) -> El {
    let ui = &app.ui(cx.window_size().0);
    keyboard(ui, cx);
    let Some(t) = app.terminal() else {
        return screen(ui);
    };
    let colors = app.terminal_colors();
    let shown = |rows: &mut Rows, focused, composing| {
        let drawn = |d: &mut Drawn| {
            let frame = &d.frame;
            terminal_screen(ui, &colors, 11.0, frame, rows, focused, composing)
        };
        col().w(680.0).h(400.0).child(t.draw(drawn))
    };
    let mut rows = Rows::default();
    let start = button(ui, "Start", true);
    let over = main_panel(ui, true).child(floating(jump_button(ui, &DOWN, "Jump to the latest")));
    let notes = col()
        .w(400.0)
        .gap(space::S5)
        .child(part(
            ui,
            "A note under it",
            terminal_note(ui, "Claude isn't running", Some(start)),
        ))
        .child(part(
            ui,
            "Keys that a phone's keyboard lacks",
            key_bar(
                ui,
                [
                    extra_key(ui, Cap::Word("Esc")),
                    extra_key(ui, Cap::Icon(&UP, "Up")),
                ],
                [extra_key(ui, Cap::Icon(&KEYBOARD, "Show the keyboard"))],
            ),
        ))
        .child(part(ui, "Floating", col().h(120.0).child(over)))
        .child(part(
            ui,
            "A passing word",
            col()
                .h(60.0)
                .child(toast(ui, "Copied 24 characters", false)),
        ))
        .child(part(
            ui,
            "When something went wrong",
            col().h(60.0).child(toast(ui, "The folder is gone", true)),
        ));
    let screens = col()
        .gap(space::S5)
        .child(part(
            ui,
            "In use",
            shown(&mut rows, true, "\u{306b}\u{307b}"),
        ))
        .child(part(
            ui,
            "Without the keyboard",
            shown(&mut rows, false, ""),
        ));
    screen(ui).child(panes([screens, notes]).padding(space::S5).gap(space::S6))
}

/// The conversation's components.
pub fn chat(app: &App, cx: &mut Cx<App>) -> El {
    let ui = &app.ui(cx.window_size().0);
    keyboard(ui, cx);
    let wide = || col().w(480.0);
    let one = |name: &str, el: El| part(ui, name, wide().child(el));
    let tool = |icon, name, arg, changes, trouble: Option<&str>, open| {
        tool_row(
            ui,
            &ToolLine {
                icon,
                name,
                arg,
                changes,
                verdict: trouble.map(|_| "Allowed"),
                trouble,
                open,
            },
        )
    };
    let said = "Some **bold**, `code` and a [link](https://example.com).\n\n- one\n- two\n\n```rust\nlet a_long_line = \"that is wrapped to the width of the conversation until told otherwise\";\n```";
    let change = diff("a\nold\nb", "a\nnew\nmore\nb");
    let tools = [
        thought_step(ui, "Thinking between two tools."),
        tool(&EYE, "Read", "src/main.rs", None, None, Some(false)),
        tool(&TERMINAL, "Bash", "cargo test", None, Some("Failed"), None),
        tool(&PEN, "Edit", "src/lib.rs", Some((2, 1)), None, Some(true)),
        diff_block(ui, &change),
        code_block(ui, "What a tool printed\n  as it is", App::copy),
        todo_list(ui, [("Done", "The first thing"), ("Now", "The second")]),
    ];
    let peer = |open: bool| {
        let body = open.then(|| {
            small_prose::<App>(
                ui,
                &"All of the message.".into(),
                Seek::default(),
                App::copy,
                app.links(),
            )
        });
        peer_card(ui, peer_head(ui, "api", "How it starts", open), body)
    };
    let waits = bubble_foot(ui, "Waits for this turn").child(link_button(ui, "Edit"));
    let unsent = ["Send", "Edit", "Remove"].map(|label| link_button(ui, label));
    let unsent = bubble_foot(ui, "Not sent, the session stopped").children(unsent);
    let talk = col()
        .gap(space::S5)
        .child(one(
            "Message",
            stack([
                bubble(ui, "What you said", vec![], false),
                under_bubble(ui, "14:32"),
            ]),
        ))
        .child(one(
            "Answers",
            answers_card(ui, [("Which one?", "The first"), ("And where?", "Here")]),
        ))
        .child(one(
            "Message with a picture, waiting",
            stack([
                bubble(ui, "Look", vec![thumbnail(ui, None, &PICTURE)], true),
                waits,
            ]),
        ))
        .child(one(
            "Message that was never sent",
            stack([bubble(ui, "And then?", vec![], true), unsent]),
        ))
        .child(one(
            "Reply",
            prose(
                ui,
                &said.into(),
                false,
                Seek::default(),
                |_| None,
                App::view_picture,
                CodeActions {
                    copy: App::copy,
                    unwrapped: vec![],
                    flip: Some(std::rc::Rc::new(|_, _| {})),
                },
                Links {
                    over: Some("https://example.com".into()),
                    ..app.links()
                },
            ),
        ))
        .child(one(
            "Link or selected text while it is dragged",
            stack([
                drag_chip(ui, "a link"),
                drag_chip(
                    ui,
                    "a link with more words than there is room for in one line",
                ),
            ]),
        ))
        .child(one(
            "Folded",
            disclosure(ui, None, "Explored 2 files", false),
        ))
        .child(one(
            "Unfolded",
            stack([
                disclosure(ui, Some(&EYE), "Thought for 4s", true),
                nest(ui, [thought(ui, "What claude thought.")]),
            ]),
        ))
        .child(one("Tools", nest(ui, tools)))
        .child(one("From another session", peer(false)))
        .child(one("The same, unfolded", peer(true)))
        .child(one("Working", live_line(ui, "Running cargo test")))
        .child(one(
            "Event",
            event_line(ui, "Conversation compacted", false),
        ))
        .child(one("Trouble", event_line(ui, "Error: no network", true)))
        .child(one(
            "Event to follow",
            event_with(
                event_line(ui, "Remote control on: https://claude.ai/code", false),
                link_button(ui, "Open"),
            ),
        ))
        .child(one("Picture", {
            let checks = [255, 90, 90, 255, 90, 160, 255, 255].repeat(2);
            picture(&rune::Pixels::from_rgba(2, 2, checks)).h(48.0)
        }))
        .child(one("Under a reply", under_reply(ui, "14:32")));
    let field = |hint| {
        message_field(
            ui,
            "gallery-message",
            BoxFor::Message,
            hint,
            &app.chats.draft.text,
            false,
            App::draft_text,
            App::send,
            |_, _, _| false,
            |_, _| false,
        )
    };
    let foot = |stop, enabled| {
        box_foot(ui)
            .child(picker_row(
                ui,
                [
                    picker_with(ui, Some(quiet_icon(ui, &PEN)), "Permissions", "Ask", false),
                    picker_more(ui, "Model", "Opus 5.6", "High", true),
                    picker(ui, "Effort", "High", false),
                ],
            ))
            .child(spacer())
            .child(send_button(ui, stop, enabled))
    };
    let taken = attachment(
        ui,
        thumbnail(ui, None, &PICTURE),
        remove_button(ui, "Remove picture"),
    );
    let ask = ask_panel(ui, "Run a command?", "1 of 2", "What it is for.")
        .child(ask_detail(ui, ask_code(ui, "bun test")))
        .child(choice_list(
            ui,
            [
                choice(ui, "An answer", "What it means", true),
                choice(ui, "Another answer", "", false),
            ],
        ))
        .child(
            ask_actions()
                .child(button(ui, "Allow once", true))
                .child(button(ui, "Deny", false)),
        );
    let several = [("Which one?", ""), ("And where?", "Pick any that apply.")];
    let several = several.map(|(q, about)| {
        let choices = [choice(ui, "An answer", "", about.is_empty())];
        question_part(ui, q, about, choices)
    });
    let several = ask_panel(ui, "Claude has 2 questions", "1 of 2 answered", "")
        .child(question_list(ui, several));
    let boxes = col()
        .gap(space::S5)
        .child(one("Several questions", several))
        .child(one(
            "Suggested message",
            message_box(ui, "suggested", false, BoxFor::Message).child(field_with(
                resting_field(ui, "What claude suggests", ""),
                Some(take_button(ui, "Use")),
            )),
        ))
        .child(one(
            "Message box",
            dock(ui)
                .child(
                    message_box(ui, "box", false, BoxFor::Message)
                        .child(attachment_row([
                            taken,
                            file_chip(ui, "/tmp/notes.txt", remove_button(ui, "Remove file")),
                        ]))
                        .child(field("Message Claude"))
                        .child(foot(false, true)),
                )
                .child(fact_line(
                    line_fact(ui, "This computer", false),
                    [
                        line_fact(ui, "Week 91%, resets Dec 26, 09:00", true),
                        line_fact(ui, "MCP 3/3", false),
                    ],
                )),
        ))
        .child(one(
            "Asking",
            message_box(ui, "box-asking", false, BoxFor::Answer)
                .child(ask)
                .child(divider(ui))
                .child(foot(true, true)),
        ))
        .child(one(
            "A shell command",
            message_box(ui, "box-shell", true, BoxFor::Shell)
                .child(resting_field(ui, "", "!git status"))
                .child(
                    box_foot(ui)
                        .child(shell_mark(ui))
                        .child(spacer())
                        .child(waiting_button(ui)),
                ),
        ))
        .child(one(
            "Jump to your messages or the latest, and files held over",
            {
                let jumps = [
                    jump_button(ui, &CHEVRON_UP, "Your previous message"),
                    jump_button(ui, &CHEVRON_DOWN, "Your next message"),
                    jump_button(ui, &DOWN, "Jump to the latest"),
                ];
                let floating = dock(ui).child(above_box(ui, jumps));
                stack([
                    floating.pt(space::S6),
                    nothing().child(drop_note(ui)).h(60.0),
                ])
            },
        ))
        .child(one("Suggestions", {
            let items = [
                suggestion(ui, "review", "[branch]", "Look at the changes", true),
                suggestion(ui, "compact", "", "Shorten the conversation", false),
            ];
            let anchor = row().key("gallery-box").child(link_button(ui, "/re"));
            stack([anchor.pt(80.0)]).child(suggestion_list(ui, "gallery-box", "gallery", items))
        }))
        .child(part(
            ui,
            "Usage",
            row()
                .gap(space::S4)
                .center_y()
                .child(usage_ring(ui, 75.0))
                .child(usage(ui, Some(32.0), "64.6K")),
        ))
        .child(one(
            "Menu items",
            stack([
                menu_item(ui, "Opus 5.6", "For complex work", true),
                menu_item(ui, "Plan", "", false),
                menu_item_with(ui, theme_sample(ui, ui), "Neutral dark", true),
                menu_item_with(ui, color_sample(ui, None), "None", true),
                menu_item_with(ui, color_sample(ui, Some(6)), "Blue", false),
                menu_link(ui, "Effort", "High"),
                menu_switch(ui, "Ultracode", "Many agents for big tasks", true),
            ]),
        ))
        .child(one("Menu", {
            let items = [menu_item(ui, "Plan", "", false)];
            let anchor = row()
                .key("gallery-anchor")
                .child(link_button(ui, "Opens here"));
            let side = rune::Side::Bottom;
            let menu = menu::<App>(ui, "gallery-anchor", side, "Menu", items, |_| {});
            stack([anchor]).child(wide_menu(menu))
        }))
        .child(one("Choices", {
            let groups = vec![
                vec![menu_item(ui, "Opus 5.6", "For complex work", true)],
                vec![menu_link(ui, "Effort", "High")],
            ];
            let anchor = row()
                .key("gallery-choices")
                .child(link_button(ui, "Opens here"));
            let menu = choices_menu::<App>(ui, "gallery-choices", "Model", None, groups, |_| {});
            stack([anchor]).child(menu)
        }))
        .child(one("Found words", {
            let seek = Seek {
                query: "the",
                now: Some(0),
            };
            let said = event_line(ui, "The words you look for, and the others", false);
            let said = mark_found(ui, said, seek).0;
            stack([
                said,
                prose(
                    ui,
                    &"And **the**m".into(),
                    false,
                    seek,
                    |_| None,
                    App::view_picture,
                    CodeActions::copy(App::copy),
                    app.links(),
                ),
            ])
        }))
        .child(one(
            "Looking for words",
            find_bar(
                ui,
                "gallery-find",
                &app.query,
                "2 of 14",
                |a: &mut App| &mut a.query,
                |_, _, _| {},
                |_, _| {},
            ),
        ))
        .child(one("Conversation", {
            let row = |a: &App, i: usize| {
                transcript_row(
                    &a.ui(SIDEBAR_W * 4.0),
                    event_line(&a.ui(SIDEBAR_W * 4.0), &i.to_string(), false),
                )
            };
            col().h(160.0).child(transcript(
                ui,
                "gallery-transcript".into(),
                9,
                |_: &mut App, _| {},
                |_: &App, i| i.to_string().into(),
                row,
            ))
        }));
    screen(ui)
        .fill(ui.c.surface)
        .child(panes([talk, boxes]).padding(space::S5).gap(space::S6))
}

/// Dialogs, and what is used in them.
pub fn dialogs(app: &App, cx: &mut Cx<App>) -> El {
    let ui = &app.ui(cx.window_size().0);
    keyboard(ui, cx);
    let column = || col().w(400.0).gap(space::S5);
    let field = |key, name: &str| {
        text_field(
            ui,
            key,
            name,
            "What goes here",
            &app.start.name,
            App::start_name,
            |_: &mut App, _| {},
        )
    };
    let parts = column()
        .child(part(ui, "Text field", field("gallery-name", "Name")))
        .child(part(
            ui,
            "In a menu",
            menu_part(field("gallery-in-menu", "")),
        ))
        .child(part(
            ui,
            "On or off",
            col()
                .child(check_row(ui, "Worktree", "Work in a copy", true))
                .child(check_row(ui, "Remote control", "", false)),
        ))
        .child(part(
            ui,
            "A list with a search",
            listing(
                ui,
                "Resume a session here",
                field_end(search_field(
                    ui,
                    "gallery-earlier",
                    "Search",
                    &app.start.query,
                    App::start_query,
                )),
                [framed_list(
                    ui,
                    "gallery-short",
                    [
                        earlier_row(ui, "Load the sidebar", "", "It asks for each list", "26h"),
                        earlier_row(ui, "First paint", "~/code/lumen/web", "", "3d"),
                    ],
                )],
            ),
        ));
    let page =
        col()
            .w(400.0)
            .h(160.0)
            .child(
                note(ui, "No session is open", "Start a new one.").child(button_row([
                    button(ui, "Resume", false),
                    button(ui, "New", true),
                ])),
            );
    let plan = dialog_text(ui, "A plan, which has the conversation's place.");
    let plan = col()
        .w(400.0)
        .h(60.0)
        .child(reading_page(ui, "gallery-plan".into(), plan));
    let form = col().w(400.0).h(420.0).child(form_page(
        ui,
        "New session",
        [
            select_field(
                ui,
                "gallery-select",
                "Directory",
                "lumen",
                "/home/me/code/lumen",
                false,
                |_: &mut App, _| {},
            ),
            field_pair(
                ui,
                ["Group", "Model"].map(|name| {
                    select_field(
                        ui,
                        "gallery-pair",
                        name,
                        "One",
                        "",
                        true,
                        |_: &mut App, _| {},
                    )
                }),
            ),
            address_field(
                ui,
                "gallery-address",
                "Address",
                "100.64.0.1:7420",
                &app.start.query,
                App::start_query,
                |_: &mut App, _| {},
            ),
            secret_field(
                ui,
                "gallery-secret",
                "Access token",
                "From its settings",
                false,
                &app.start.query,
                App::start_query,
                |_: &mut App, _| {},
            ),
            prefixed_field(
                ui,
                "gallery-prefixed",
                "Name",
                "web: ",
                "lumen",
                &app.start.name,
                App::start_name,
                |_: &mut App, _| {},
            ),
            end_buttons([button(ui, "Create", true)]),
        ],
    ));
    let asks = col().w(520.0).h(260.0).child(asking_dialog(
        ui,
        "Close a session?",
        [dialog_text(ui, "Another session wants to close it.")],
        [button(ui, "Close it", false), button(ui, "Keep it", true)],
        |_: &mut App, _: &mut Tx| {},
    ));
    let open = dialog(
        ui,
        "Choose a folder",
        [
            dialog_text(ui, "~/code"),
            dialog_talk(
                "gallery-talk",
                [talk_question(ui, "Why 25?"), live_line(ui, "Thinking")],
            ),
            dialog_list(
                ui,
                "gallery-list",
                [folder_row(ui, "lumen"), file_row(ui, "bell.mp3")],
            ),
        ],
        [button(ui, "Cancel", false), button(ui, "Use it", true)],
        |_: &mut App| {},
    );
    let beside = col().w(520.0).h(480.0).child(open);
    let items = [
        menu_item(ui, "Move to group", "lumen", false),
        menu_item(ui, "Mute notifications", "", true),
        menu_session(ui, "Fix the export", "Waiting for you", true, "lumen"),
        menu_session(ui, "Trim titles", "Finished", false, "lumen"),
        menu_divider(ui),
        menu_off(ui, "Copy"),
        menu_danger(ui, "Close session"),
    ];
    let facts = stack([
        limits_line(
            ui,
            [
                ("5h 51% · 2h 10m".into(), Level::Fine),
                ("Week 92% · 1d 3h".into(), Level::Nearly),
            ],
            "Studio Mac",
        ),
        limits_line(
            ui,
            [
                ("5h –".into(), Level::Fine),
                ("Week 80% · 1d 3h".into(), Level::High),
            ],
            "",
        ),
        fact(ui, "Tokens", "64.6K"),
        tasks_button(ui, 2),
        tasks_mark(ui, 1),
        yolo_mark(ui),
        muted_mark(ui),
        attention_bell(ui, 2, true, "2 sessions need you"),
        attention_bell(ui, 1, false, "1 session finished"),
        meter(ui, "Context", "32%", 32.0),
        limit_fact(ui, "5h 84%", Level::High),
        meter(ui, "5-hour limit", "84%, starts again in 2h 10m", 84.0),
        meter(ui, "Weekly limit", "94%, starts again in 2d 3h", 94.0),
        server_row(
            ui,
            "maps",
            "project",
            "It can't be reached",
            true,
            [link_button(ui, "Reconnect")],
        ),
    ]);
    let under = menu_at(ui, (24.0, 760.0), "", items, |_: &mut App, _| {});
    let settings = col().w(400.0).h(420.0).child(settings_page(
        ui,
        [
            settings_tabs(ui, [tab(ui, "General", None, true)]),
            setting_head(ui, "Some settings"),
            setting_link(ui, "More of them", "On a page of their own"),
            setting_row(ui, "On", "What it does.", switch(ui, "On", true)),
            setting_row(ui, "Off", "", switch(ui, "Off", false)),
            setting_row(
                ui,
                "Several things to do",
                "",
                setting_buttons(["Edit", "Delete"].map(|label| button(ui, label, false))),
            ),
            setting_row(
                ui,
                "Text size",
                "",
                stepper(
                    ui,
                    "11",
                    step_button(ui, "\u{2212}", "Less"),
                    step_button(ui, "+", "More"),
                ),
            ),
            setting_part(ui, qr_code("http://192.168.1.5:7420")),
            setting_part(
                ui,
                [text_area(
                    ui,
                    "gallery-area",
                    "Palette",
                    "Paste it here",
                    &app.start.name,
                    App::start_name,
                )],
            ),
        ],
    ));
    screen(ui)
        .child(
            panes([
                parts,
                column().child(page).child(plan).child(form).child(settings),
                stack([asks, beside]),
            ])
            .padding(space::S5)
            .gap(space::S6),
        )
        .child(under)
        .child(menu_at(
            ui,
            (24.0, 500.0),
            "",
            [menu_part(facts)],
            |_: &mut App, _| {},
        ))
}

/// A picture over everything.
pub fn viewer(app: &App, cx: &mut Cx<App>) -> El {
    let ui = &app.ui(cx.window_size().0);
    keyboard(ui, cx);
    let shade = |i: u32| [(i % 320 * 255 / 320) as u8, (i / 320) as u8, 160, 255];
    let picture = rune::Pixels::new();
    picture.set(320, 200, (0..320 * 200).flat_map(shade).collect::<Vec<_>>());
    screen(ui).child(picture_viewer(ui, &picture, App::close_picture))
}
