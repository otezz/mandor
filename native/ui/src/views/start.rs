//! The page a new session starts from, the dialog to resume one, and what is there without any.

use rune::{El, Side, Tx};

use crate::app::{App, Dialog, EARLIER, Joins, Menu, PickFor, START_NAME, Shown, short_path};
use crate::components::icons::{BACK, CLOSE};
use crate::components::*;
use crate::sessions::{Place, Section, age_text};
use crate::start::{Earlier, MODELS, Start, folder_name};
use crate::style::Ui;

/// The most earlier sessions listed; the filter finds the rest.
const LISTED: usize = 100;

/// The name of a folder to be made.
const NEW_FOLDER: &str = "new-folder-name";

/// The panel when no session is open.
pub fn empty(app: &App, ui: &Ui) -> El {
    let any = app.sections.iter().any(|s| !s.list.sessions.is_empty());
    let heading = if any {
        "No session is open"
    } else {
        "No sessions yet"
    };
    if let (Some(trouble), false) = (&app.trouble, any) {
        if app.starting {
            return note(ui, "Starting Mandor", "It takes a few seconds.");
        }
        let missing = note(ui, "Mandor isn't there", trouble);
        let start = app.own_mandor.then(|| {
            button(ui, "Start Mandor", true)
                .key("empty-start")
                .on_press(App::start_mandor)
        });
        return missing.children(start);
    }
    let buttons = [
        button(ui, "Resume a session", false)
            .key("empty-resume")
            .on_press(|a: &mut App, tx: &mut Tx| a.resume_session(Place::default(), tx)),
        button(ui, "New session", true)
            .key("empty-new")
            .on_press(|a: &mut App, tx: &mut Tx| a.new_session(Place::default(), None, tx)),
    ];
    note(ui, heading, "Start a new one, or resume one from before.").child(button_row(buttons))
}

/// Picks a folder on the computer it is for: by going through them, or by writing its path.
pub fn folders(app: &App, ui: &Ui) -> Option<El> {
    let picking = app.picking.as_ref().filter(|_| app.approvals.is_empty())?;
    let folder = &picking.folder;
    let row = |name: &str, path: &str| {
        let to = path.to_owned();
        folder_row(ui, name)
            .key(format!("folder-{path}"))
            .on_press(move |a: &mut App| a.go_to_folder(&to))
    };
    let up = folder.parent.as_ref().map(|p| row("Up one folder", p));
    let inside = folder.entries.iter().map(|e| row(&e.name, &e.path));
    let path = text_field(
        ui,
        "folder-path",
        "Path",
        "~/code",
        &folder.typed,
        App::typed_folder,
        |a: &mut App, _: &mut Tx| a.go_to_typed(),
    );
    let new = folder.new.as_ref().map(|name| {
        text_field(
            ui,
            NEW_FOLDER,
            "New folder in this one",
            "Name",
            name,
            App::new_folder_name,
            |a: &mut App, _: &mut Tx| a.make_folder(),
        )
    });
    let trouble =
        (!folder.trouble.is_empty()).then(|| event_line(ui, &folder.trouble, true).key("trouble"));
    let sound = picking.what == PickFor::Sound;
    let files = folder.files.iter().map(|f| {
        let path = f.path.clone();
        file_row(ui, &f.name)
            .key(format!("file-{}", f.path))
            .on_press(move |a: &mut App| a.take_file(&path))
    });
    let rows = up.into_iter().chain(inside).chain(files);
    let content = [path, dialog_list(ui, "folders", rows)];
    let making = folder.new.is_some();
    let make = button(
        ui,
        if making {
            "Create folder"
        } else {
            "New folder"
        },
        false,
    )
    .key("new-folder")
    .on_press(move |a: &mut App, tx: &mut Tx| {
        if making {
            return a.make_folder();
        }
        a.name_new_folder();
        tx.focus_when_shown(NEW_FOLDER, false);
    });
    let cancel = button(ui, "Cancel", false)
        .key("dialog-cancel")
        .on_press(App::close_folder);
    let cancel = match app.phone {
        // Else the path takes the keyboard, which leaves the folders little room.
        true => cancel.autofocus(),
        false => cancel,
    };
    let take = button(ui, "Use this folder", true)
        .key("dialog-ok")
        .on_press(App::take_folder);
    let (heading, buttons) = match sound {
        true => ("Choose a sound", vec![cancel]),
        false => ("Choose a folder", vec![make, cancel, take]),
    };
    let content = content.into_iter().chain(new).chain(trouble);
    Some(dialog(ui, heading, content, buttons, App::close_folder))
}

pub fn page(app: &App, ui: &Ui, beside_sidebar: bool) -> El {
    let s = &app.start;
    let model = select(app, ui, Menu::NewModel, "Model", s.model_label(), "");
    let fields = [
        where_field(app, ui),
        Some(folder_field(app, ui)),
        Some(name_field(app, ui)),
        Some(field_pair(ui, [group_field(app, ui), model])),
        Some(options(ui, s)),
        trouble(ui, s),
        Some(end_buttons([create(app, ui)])),
        (!s.cwd.is_empty()).then(|| resume_here(app, ui)),
    ];
    main_panel(ui, beside_sidebar)
        .child(head(ui))
        .child(form_page(ui, "New session", fields.into_iter().flatten()))
}

fn head(ui: &Ui) -> El {
    if ui.narrow {
        let back = icon_button(ui, &BACK, "Back to sessions")
            .key("close-start")
            .on_press(|a: &mut App| {
                a.close_start();
                a.shown = Shown::List;
            });
        return header_bar(ui).child(back).child(spacer());
    }
    let close = icon_button(ui, &CLOSE, "Close")
        .key("close-start")
        .on_press(App::close_start);
    header_bar(ui).child(spacer()).child(close)
}

fn create(app: &App, ui: &Ui) -> El {
    let s = &app.start;
    let ready = !s.starting && app.can_write();
    let create = button(ui, if s.starting { "Creating" } else { "Create" }, true).key("create");
    if ready {
        create.on_press(|a: &mut App| a.start_session())
    } else {
        create
    }
}

pub fn earlier_dialog(app: &App, ui: &Ui) -> El {
    let s = &app.start;
    let filter = search_field(
        ui,
        EARLIER,
        "Filter by folder or message",
        &s.query,
        App::start_query,
    );
    let row = |e: &&Earlier| {
        let title = if e.name.is_empty() {
            folder_name(&e.cwd)
        } else {
            &e.name
        };
        earlier(app, ui, e, title, &short_path(&e.cwd), &e.preview)
    };
    let found = s.found(true);
    let rows = found.iter().take(LISTED).map(row);
    let rows = rows.chain(rest(ui, s, found.len(), "No sessions found"));
    let content = [
        where_field(app, ui),
        Some(filter),
        Some(dialog_list(ui, "earlier-sessions", rows)),
        trouble(ui, s),
    ];
    let content = content.into_iter().flatten();
    dialog(
        ui,
        "Resume a session",
        content,
        [cancel(ui)],
        App::close_start,
    )
}

fn cancel(ui: &Ui) -> El {
    button(ui, "Cancel", false)
        .key("dialog-cancel")
        .on_press(App::close_start)
}

fn trouble(ui: &Ui, s: &Start) -> Option<El> {
    (!s.trouble.is_empty()).then(|| event_line(ui, &s.trouble, true).key("trouble"))
}

/// A choice from the menu `which`.
fn select(app: &App, ui: &Ui, which: Menu, name: &str, value: &str, about: &str) -> El {
    let open = app.menu == Some(which);
    select_field(
        ui,
        which.key(),
        name,
        value,
        about,
        open,
        move |a: &mut App, _| a.menu = Some(which),
    )
}

fn place_name(section: Option<&Section>) -> &str {
    let heading = section.and_then(|s| s.heading.as_ref());
    heading.map_or("This computer", |h| &h.name)
}

/// The computer or profile, when there are several.
fn where_field(app: &App, ui: &Ui) -> Option<El> {
    let own = app.sections.iter().find(|x| x.place == app.start.place);
    let several = app.sections.len() > 1;
    several.then(|| select(app, ui, Menu::Place, "Where", place_name(own), ""))
}

fn folder_field(app: &App, ui: &Ui) -> El {
    let (name, path) = match app.start.cwd.as_str() {
        "" => ("Choose a folder", ""),
        cwd => (folder_name(cwd), cwd),
    };
    select(app, ui, Menu::Folder, "Directory", name, path)
}

fn group_field(app: &App, ui: &Ui) -> El {
    let group = app.start_list().and_then(|l| app.start.group_in(l));
    let name = group.map_or("Ungrouped", |g| &g.name);
    select(app, ui, Menu::Group, "Group", name, "")
}

fn name_field(app: &App, ui: &Ui) -> El {
    let s = &app.start;
    let group = app.start_list().and_then(|l| s.group_in(l));
    let prefix = group.and_then(|g| g.name_prefix.as_deref()).unwrap_or("");
    prefixed_field(
        ui,
        START_NAME,
        "Name",
        prefix,
        folder_name(&s.cwd),
        &s.name,
        App::start_name,
        |a: &mut App, _: &mut Tx| a.start_session(),
    )
}

/// The earlier sessions of the folder, any of which can be resumed instead.
fn resume_here(app: &App, ui: &Ui) -> El {
    let s = &app.start;
    let filter = s.here().next().map(|_| {
        field_end(search_field(
            ui,
            EARLIER,
            "Filter",
            &s.query,
            App::start_query,
        ))
    });
    let row = |e: &&Earlier| {
        let below = if e.cwd == s.cwd {
            String::new()
        } else {
            short_path(&e.cwd)
        };
        earlier(app, ui, e, e.title(), &below, e.about())
    };
    let found = s.found(false);
    let rows = found.iter().take(LISTED).map(row);
    let rows = rows.chain(rest(
        ui,
        s,
        found.len(),
        "No previous sessions in this folder",
    ));
    let list = framed_list(ui, "earlier-here", rows);
    listing(
        ui,
        "Or resume one here",
        filter.unwrap_or_else(spacer),
        [list],
    )
    .key("resume-here")
}

fn earlier(app: &App, ui: &Ui, e: &Earlier, title: &str, place: &str, about: &str) -> El {
    let id = e.id.clone();
    let age = age_text(Some(e.mtime * 1000), app.now_ms());
    let here = app.start_list().into_iter().flat_map(|l| &l.sessions);
    let listed = here.into_iter().any(|s| s.id == e.id);
    let end = if listed { "In the sidebar" } else { &age };
    earlier_row(ui, title, place, about, end)
        .key(format!("earlier-{}", e.id))
        .on_press(move |a: &mut App| a.continue_session(&id))
}

/// What follows the listed sessions: why there are none, or that there are more.
fn rest(ui: &Ui, s: &Start, found: usize, none: &str) -> Option<El> {
    let words = match &s.earlier {
        None => "Loading".into(),
        Some(_) if found > LISTED => format!("{} more: filter to find them", found - LISTED),
        Some(_) if found > 0 => return None,
        Some(_) if crate::typing::typed(&s.query).trim().is_empty() => none.into(),
        Some(_) => "No matches".into(),
    };
    Some(empty_line(ui, &words).key("rest"))
}

fn options(ui: &Ui, s: &Start) -> El {
    let worktree = check_row(
        ui,
        "Create a git worktree named after the session",
        "",
        s.worktree,
    )
    .key("option-worktree")
    .on_press(|a: &mut App| a.start.worktree = !a.start.worktree);
    let remote = check_row(ui, "Remote control", "Show it in the Claude app", s.remote)
        .key("option-remote")
        .on_press(|a: &mut App| a.start.remote = !a.start.remote);
    let yolo = check_row(
        ui,
        "Skip permission requests",
        "Claude does everything without asking",
        s.yolo,
    )
    .key("option-yolo")
    .on_press(|a: &mut App| a.start.yolo = !a.start.yolo);
    // It opens in a terminal that only its own computer shows.
    let incognito = s.place.machine.is_none().then(|| {
        check_row(
            ui,
            "Incognito",
            "In the terminal view, with nothing kept on disk",
            s.incognito,
        )
        .key("option-incognito")
        .on_press(|a: &mut App| a.start.set_incognito(!a.start.incognito))
    });
    stack([worktree, remote, yolo].into_iter().chain(incognito)).key("options")
}

/// The menu open over the page or the dialog.
pub fn open_menu(app: &App, ui: &Ui) -> Option<El> {
    let which = app.menu?;
    let new = app.start.page && app.settings.is_none() && app.dialog.is_none();
    if !new && !matches!(app.dialog, Some(Dialog::Earlier)) {
        return None;
    }
    let s = &app.start;
    let pick = |label: &str, about: &str, chosen: bool| {
        menu_item(ui, label, about, chosen).key(format!("item-{label}-{about}"))
    };
    let items: Vec<El> =
        match which {
            Menu::Place => {
                let one = |section: &Section| {
                    let place = section.place.clone();
                    pick(place_name(Some(section)), "", place == s.place).on_press(
                        move |a: &mut App, tx: &mut Tx| match new {
                            true => a.new_session(place.clone(), None, tx),
                            false => a.resume_session(place.clone(), tx),
                        },
                    )
                };
                app.sections.iter().map(one).collect()
            }
            Menu::Folder => {
                let one = |path: &String| {
                    let (to, gone) = (path.clone(), path.clone());
                    let choose = pick(folder_name(path), &short_path(path), *path == s.cwd)
                        .on_press(move |a: &mut App| {
                            a.menu = None;
                            a.set_start_folder(&to);
                        });
                    let forget = mini_button(ui, &CLOSE, "Take off this list")
                        .key(format!("forget-{path}"))
                        .on_press(move |a: &mut App| a.forget_recent(&gone));
                    row_actions(ui, choose, [forget])
                };
                let from = match s.cwd.as_str() {
                    "" => s.recent.first().cloned().unwrap_or_default(),
                    cwd => cwd.to_owned(),
                };
                let browse = menu_item(ui, "Browse", "", false).key("browse").on_press(
                    move |a: &mut App| {
                        a.pick_folder(PickFor::Start(a.start.visit), Some(&from));
                    },
                );
                let recent = s.recent.iter().map(one);
                let apart = (!s.recent.is_empty()).then(|| menu_divider(ui));
                recent.chain(apart).chain([browse]).collect()
            }
            Menu::Group => {
                let one = |id: &str, name: &str| {
                    let to = id.to_owned();
                    let chosen = s.group.as_deref().unwrap_or("") == id;
                    pick(name, "", chosen).on_press(move |a: &mut App| {
                        a.menu = None;
                        a.set_start_group(&to);
                    })
                };
                let groups = app.start_list().map_or(&[][..], |l| &l.groups);
                let named = groups.iter().map(|g| one(&g.id, &g.name));
                let place = s.place.clone();
                let new = menu_item(ui, "New group", "", false)
                    .key("start-new-group")
                    .on_press(move |a: &mut App, tx: &mut Tx| {
                        a.ask_new_group(place.clone(), Joins::Start, tx);
                    });
                [one("", "Ungrouped")]
                    .into_iter()
                    .chain(named)
                    .chain([menu_divider(ui), new])
                    .collect()
            }
            Menu::NewModel => {
                let one = |(value, label): &(&'static str, &'static str)| {
                    let value = *value;
                    pick(label, "", s.model == value).on_press(move |a: &mut App| {
                        a.menu = None;
                        value.clone_into(&mut a.start.model);
                    })
                };
                MODELS.iter().map(one).collect()
            }
            _ => return None,
        };
    let close = |a: &mut App| a.menu = None;
    Some(menu(ui, which.key(), Side::Bottom, "", items, close))
}
