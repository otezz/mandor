//! The page a new session starts from, or an earlier one continues.

use rune::{El, Tx};

use crate::app::{App, COMPOSER, Menu, short_path};
use crate::components::icons::{CLIP, FOLDER, quiet_icon};
use crate::components::*;
use crate::sessions::{Section, age_text, group_tile};
use crate::start::{Folder, MODELS, Start};
use crate::style::Ui;
use crate::views::chat;

/// The most earlier sessions listed; a search finds the rest.
const LISTED: usize = 30;

pub fn view(app: &App, ui: &Ui) -> Vec<El> {
    let s = &app.start;
    let detail = match s.cwd.as_str() {
        "" => "Choose the folder it works in".into(),
        cwd => format!("It starts in {}", short_path(cwd)),
    };
    let trouble = (!s.trouble.is_empty()).then(|| event_line(ui, &s.trouble, true));
    let more = trouble.into_iter().chain([earlier(app, ui)]);
    let page = start_page(ui, "What should Claude work on?", &detail, more);
    vec![page, message(app, ui)]
}

fn earlier(app: &App, ui: &Ui) -> El {
    let s = &app.start;
    let found = s.found();
    let now = app.now_ms();
    let rows = found.iter().take(LISTED).map(|e| {
        let id = e.id.clone();
        let age = age_text(Some(e.mtime * 1000), now);
        earlier_row(ui, e.title(), &short_path(&e.cwd), &age)
            .key(format!("earlier-{}", e.id))
            .on_press(move |a: &mut App| a.continue_session(&id))
    });
    let empty = match &s.earlier {
        None => Some("Reading the earlier sessions"),
        Some(_) if !found.is_empty() => None,
        Some(_) if s.query.text.trim().is_empty() => Some("No earlier sessions in this folder"),
        Some(_) => Some("No session matches"),
    };
    let rows: Vec<El> = rows
        .chain(empty.map(|words| empty_line(ui, words)))
        .collect();
    let search = search_field(
        ui,
        "search-earlier",
        "Search all folders",
        &s.query,
        App::start_query,
    );
    listing(ui, "Continue an earlier session", field_end(search), rows)
}

fn message(app: &App, ui: &Ui) -> El {
    let draft = &app.chats.draft;
    let field = message_field(
        ui,
        COMPOSER,
        "Message Claude",
        &draft.text,
        App::draft_text,
        |a: &mut App, _: &mut Tx| a.start_session(),
        |_, _, _| false,
        App::paste,
    );
    let inside = message_box(ui, "box", draft.text.focused, false)
        .children(chat::attached(ui, draft))
        .child(field)
        .children(foot(app, ui));
    dock(ui).child(inside)
}

fn place_name(section: Option<&Section>) -> &str {
    let heading = section.and_then(|s| s.heading.as_ref());
    heading.map_or("This computer", |h| &h.name)
}

fn foot(app: &App, ui: &Ui) -> Vec<El> {
    let s = &app.start;
    let pick = |menu: Menu, lead: Option<El>, what: &str, value: &str| {
        picker_with(ui, lead, what, value, app.menu == Some(menu))
            .key(menu.key())
            .on_press(move |a: &mut App| a.menu = Some(menu))
    };
    let mut pickers = Vec::new();
    if app.sections.len() > 1 {
        let own = app.sections.iter().find(|x| x.place == s.place);
        pickers.push(pick(Menu::Place, None, "Where", place_name(own)));
    }
    let folder = match s.cwd.rsplit('/').find(|p| !p.is_empty()) {
        Some(name) => name,
        None if s.cwd.is_empty() => "Choose a folder",
        None => "/",
    };
    let mark = Some(quiet_icon(ui, &FOLDER));
    pickers.push(pick(Menu::Folder, mark, "Folder", folder));
    let groups = app.start_list().filter(|l| !l.groups.is_empty());
    if let Some(list) = groups {
        let group = s.group_in(list);
        let mark = group.map(|g| tile(ui, group_tile(g, list)));
        let name = group.map_or("No group", |g| &g.name);
        pickers.push(pick(Menu::Group, mark, "Group", name));
    }
    pickers.push(pick(Menu::NewModel, None, "Model", s.model_label()));
    pickers.push(pick(Menu::Options, None, "Options", &options_label(s)));

    let add = icon_button(ui, &CLIP, "Add pictures or files")
        .key("add-files")
        .on_press(|a: &mut App, tx: &mut Tx| a.pick_files(tx));
    let ready = !s.cwd.is_empty() && !s.starting;
    let send = send_button(ui, false, ready).key("send");
    let send = if ready {
        send.on_press(|a: &mut App| a.start_session())
    } else {
        send
    };
    let pickers = picker_row(ui, pickers);
    let (above, beside) = if ui.narrow {
        (Some(pickers), None)
    } else {
        (None, Some(pickers))
    };
    let foot = box_foot(ui)
        .children(beside)
        .child(spacer())
        .child(add)
        .child(send);
    above.into_iter().chain([foot]).collect()
}

/// What is out of the ordinary about how the session starts.
fn options_label(s: &Start) -> String {
    let on = [
        (s.worktree, "Worktree"),
        (s.remote, "Remote control"),
        (s.yolo, "No permissions"),
        (s.incognito, "Incognito"),
    ];
    let on: Vec<_> = on.iter().filter(|(on, _)| *on).map(|(_, l)| *l).collect();
    match on[..] {
        [] => "Options".into(),
        _ => on.join(", "),
    }
}

/// The page's menus and the folder browser, over everything else.
pub fn overlays(app: &App, ui: &Ui) -> Option<El> {
    if app.current.is_some() || app.settings.is_some() {
        return None;
    }
    if let Some(folder) = &app.start.folder {
        let here = folder.path.clone();
        return Some(browser(
            ui,
            folder,
            App::browse,
            move |a| a.set_start_folder(&here),
            |a| a.start.folder = None,
        ));
    }
    let which = app.menu?;
    let s = &app.start;
    let pick = |label: &str, about: &str, chosen: bool| {
        menu_item(ui, label, about, chosen).key(format!("item-{label}-{about}"))
    };
    let (heading, items): (_, Vec<El>) = match which {
        Menu::Place => {
            let one = |section: &Section| {
                let place = section.place.clone();
                pick(place_name(Some(section)), "", place == s.place).on_press(
                    move |a: &mut App, tx: &mut Tx| a.new_session(place.clone(), None, tx),
                )
            };
            ("Where", app.sections.iter().map(one).collect())
        }
        Menu::Folder => {
            let one = |path: &String| {
                let to = path.clone();
                let name = path.rsplit('/').find(|p| !p.is_empty()).unwrap_or("/");
                pick(name, &short_path(path), *path == s.cwd).on_press(move |a: &mut App| {
                    a.menu = None;
                    a.set_start_folder(&to);
                })
            };
            let from = s.cwd.clone();
            let browse = menu_item(ui, "Another folder", "", false)
                .key("browse")
                .on_press(move |a: &mut App| {
                    a.menu = None;
                    a.browse(&from);
                });
            ("Folder", s.recent.iter().map(one).chain([browse]).collect())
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
            (
                "Group",
                [one("", "No group")].into_iter().chain(named).collect(),
            )
        }
        Menu::NewModel => {
            let one = |(value, label): &(&'static str, &'static str)| {
                let value = *value;
                pick(label, "", s.model == value).on_press(move |a: &mut App| {
                    a.menu = None;
                    value.clone_into(&mut a.start.model);
                })
            };
            ("Model", MODELS.iter().map(one).collect())
        }
        Menu::Options => ("", options(ui, s)),
        _ => return None,
    };
    let close = |a: &mut App| a.menu = None;
    Some(menu(
        ui,
        which.key(),
        rune::Side::Top,
        heading,
        items,
        close,
    ))
}

fn options(ui: &Ui, s: &Start) -> Vec<El> {
    let folder = s.cwd.rsplit('/').find(|p| !p.is_empty()).unwrap_or("");
    let name = text_field(
        ui,
        "start-name",
        "Name",
        folder,
        &s.name,
        App::start_name,
        |a: &mut App, _: &mut Tx| a.menu = None,
    );
    vec![
        menu_part(name),
        check_row(
            ui,
            "Worktree",
            "Work in a copy of the repository",
            s.worktree,
        )
        .key("option-worktree")
        .on_press(|a: &mut App| a.start.worktree = !a.start.worktree),
        check_row(ui, "Remote control", "Show it in the Claude app", s.remote)
            .key("option-remote")
            .on_press(|a: &mut App| a.start.remote = !a.start.remote),
        check_row(
            ui,
            "No permission requests",
            "Claude does everything without asking",
            s.yolo,
        )
        .key("option-yolo")
        .on_press(|a: &mut App| a.start.yolo = !a.start.yolo),
        check_row(
            ui,
            "Incognito",
            "In the terminal view, with nothing kept on disk",
            s.incognito,
        )
        .key("option-incognito")
        .on_press(|a: &mut App| a.start.incognito = !a.start.incognito),
    ]
}

/// Looks through folders to pick one: `go` into another, or `take` this one.
pub fn browser(
    ui: &Ui,
    folder: &Folder,
    go: impl Fn(&mut App, &str) + Clone + 'static,
    take: impl Fn(&mut App) + 'static,
    close: impl Fn(&mut App) + Clone + 'static,
) -> El {
    let row = |name: &str, path: &str| {
        let (to, go) = (path.to_owned(), go.clone());
        folder_row(ui, name)
            .key(format!("folder-{path}"))
            .on_press(move |a: &mut App| go(a, &to))
    };
    let up = folder.parent.as_ref().map(|p| row("Up one folder", p));
    let inside = folder.entries.iter().map(|e| row(&e.name, &e.path));
    dialog(
        ui,
        "Choose a folder",
        [
            dialog_text(ui, &short_path(&folder.path)),
            dialog_list(ui, "folders", up.into_iter().chain(inside)),
        ],
        [
            button(ui, "Cancel", false)
                .key("dialog-cancel")
                .on_press(close.clone()),
            button(ui, "Use this folder", true)
                .key("dialog-ok")
                .on_press(take),
        ],
        close,
    )
}
