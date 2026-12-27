//! The main panel: a session, several side by side, or the way to one.

use rune::{El, PointerButton, PointerEvent, Tx};

use crate::app::{App, From, Shown, Target, pane_key, short_path};
use crate::components::icons::{BACK, CLOSE, CODE, MORE, TERMINAL};
use crate::components::{
    drop_note, header_bar, icon_button, main_panel, more_button, pane, path_button, path_line,
    program_button, program_icon, split_panel, tile, title, title_with, whole_panel,
};
use crate::sessions::{Section, Session, SessionRef, find, tile_for};
use crate::settings::Line;
use crate::style::Ui;
use crate::views::menus::opens_folders;
use crate::views::{bell, brings_sidebar, chat, start, terminal};

/// Opens the menu of the current session.
const MENU: &str = "session-menu";
/// Both open the list of programs for its folder.
const PROGRAMS: &str = "open-programs";
const PATH: &str = "session-path";

pub fn view(app: &App, ui: &Ui, beside_sidebar: bool) -> El {
    let panes = app.panes();
    if panes.len() > 1 && !ui.narrow {
        let one = |at| beside_others(app, ui, at);
        return split_panel(ui, beside_sidebar, panes.iter().map(one).collect());
    }
    let panel = main_panel(ui, beside_sidebar);
    let current = app.current.as_ref();
    match current.and_then(|at| Some((at, find(&app.sections, at)?))) {
        Some((at, (section, s))) => {
            let head = back(app, ui, header_bar(ui)).children(names(app, ui, section, s, true));
            let head = head
                .children(app.phone.then(|| bell(app, ui)).flatten())
                .children(chat::header(app, ui))
                .children(programs(app, ui, at))
                .child(menu(ui, at));
            // Its own for each session, so that nothing of one is taken for another's.
            panel.child(session(app, ui, at, s, true, head, whole_panel()))
        }
        None => {
            let head = back(app, ui, header_bar(ui));
            panel.child(head).child(start::empty(app, ui))
        }
    }
}

fn back(app: &App, ui: &Ui, head: El) -> El {
    let back = (ui.narrow && !app.only_session()).then(|| {
        icon_button(ui, &BACK, "Back to sessions")
            .key("back")
            .on_press(|a: &mut App| a.shown = Shown::List)
    });
    head.children(back).children(brings_sidebar(app, ui))
}

/// What the session is called, over where it works; that opens elsewhere when it is `current`.
fn names(app: &App, ui: &Ui, section: &Section, s: &Session, current: bool) -> [El; 2] {
    let group = section.list.group_of(s).map_or("", |g| &g.name);
    let at = SessionRef {
        place: section.place.clone(),
        id: s.id.clone(),
    };
    let path = short_path(app.folder_of(&at));
    let path = match path.rsplit_once('/') {
        Some((_, own)) if ui.narrow && !own.is_empty() => own,
        _ => &path,
    };
    let line = path_line(ui, path, app.branch_of(&at));
    let title = title(ui, group, s.title());
    let opens = |what: El, label: &str| {
        path_button(ui, what, label)
            .key(PATH)
            .on_press(move |a: &mut App| a.open_programs(&at, From::Key(PATH)))
    };
    const LABEL: &str = "Open or copy the folder";
    let names = match (current, ui.narrow) {
        (true, true) => opens(title_with(title, line), &format!("{}. {LABEL}", s.title())),
        (true, false) => title_with(title, opens(line, LABEL)),
        (false, _) => title_with(title, line),
    };
    [tile(ui, tile_for(s, &section.list)), names]
}

fn menu(ui: &Ui, at: &SessionRef) -> El {
    let at = at.clone();
    icon_button(ui, &MORE, "Session menu")
        .key(MENU)
        .on_press(move |a: &mut App| {
            a.open_context(Target::Session(at.clone()), From::Key(MENU));
        })
}

/// Opens the session's folder in the editor or the terminal used last, or in another one.
fn programs(app: &App, ui: &Ui, at: &SessionRef) -> Vec<El> {
    if ui.narrow || !opens_folders(app, at) {
        return Vec::new();
    }
    let one = |line: Line, other| {
        let (program, with) = (app.program(line), line.with());
        let picture = program.and_then(|p| p.picture.as_ref()).map(|i| i.pixels());
        let label = format!("Open in {}", program.map_or(with, |p| &p.name));
        let at = at.clone();
        program_button(ui, program_icon(ui, picture, other), &label)
            .key(format!("open-{with}"))
            .on_press(move |a: &mut App| a.open_folder(&at, with))
    };
    let open = app.context.as_ref().map(|c| &c.from) == Some(&From::Key(PROGRAMS));
    let to = at.clone();
    let more = more_button(ui, "Open in another program", open)
        .key(PROGRAMS)
        .on_press(move |a: &mut App| a.open_programs(&to, From::Key(PROGRAMS)));
    vec![
        one(Line::Editor, &CODE),
        one(Line::Terminal, &TERMINAL),
        more,
    ]
}

/// A session that shares the panel with others.
fn beside_others(app: &App, ui: &Ui, at: &SessionRef) -> El {
    let current = app.current.as_ref() == Some(at);
    let frame = pane(ui, current);
    let Some((section, s)) = find(&app.sections, at) else {
        return frame.key(pane_key(at));
    };
    let gone = at.clone();
    let remove = icon_button(ui, &CLOSE, "Remove from split view")
        .key("remove-pane")
        .on_press(move |a: &mut App, tx: &mut Tx| a.remove_pane(&gone, tx));
    let first = app.panes().first() == Some(at);
    let head = header_bar(ui)
        .children(first.then(|| brings_sidebar(app, ui)).flatten())
        .children(names(app, ui, section, s, current))
        .children(chat::header(app, ui).into_iter().filter(|_| current))
        .children(current.then(|| programs(app, ui, at)).into_iter().flatten())
        .children(current.then(|| menu(ui, at)))
        .child(remove);
    let (pressed, reached) = (at.clone(), at.clone());
    session(app, ui, at, s, current, head, frame)
        // Before the press does what it does, as that is done to the current session.
        .on_any_press(
            move |a: &mut App, _: PointerButton, p: PointerEvent, tx: &mut Tx| {
                let inside = p.x >= 0.0 && p.y >= 0.0 && p.x <= p.w && p.y <= p.h;
                if inside && a.nothing_over() && a.focus_pane(&pressed) {
                    a.focus_main(tx);
                }
            },
        )
        .on_focus_within_change(move |a: &mut App, within, _: &mut Tx| {
            if within {
                a.focus_pane(&reached);
            }
        })
}

fn session(
    app: &App,
    ui: &Ui,
    at: &SessionRef,
    s: &Session,
    current: bool,
    head: El,
    frame: El,
) -> El {
    let body = match s.kind == "terminal" {
        true => terminal::view(app, ui, at, current),
        false => chat::view(app, ui, at, current),
    };
    let panel = frame.key(pane_key(at)).child(head).children(body);
    if app.conversation_of(at).is_none() && app.terminal_of(at).is_none() {
        return panel;
    }
    let (onto, over) = (at.clone(), at.clone());
    panel
        .on_drop_file_handles(move |a: &mut App, files, tx| {
            a.focus_pane(&onto);
            a.drop_files(files, tx);
        })
        .on_drop_hover(move |a: &mut App, held, _| {
            if held {
                a.dropping = Some(over.clone());
            } else if a.dropping.as_ref() == Some(&over) {
                a.dropping = None;
            }
        })
        .children((app.dropping.as_ref() == Some(at)).then(|| drop_note(ui)))
}
