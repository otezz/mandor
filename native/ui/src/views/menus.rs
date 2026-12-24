//! The menus of sessions and groups, and the dialogs they open.

use rune::{El, PopupEntry, Tx};
use serde_json::json;

use crate::app::{
    App, Approval, Context, Dialog, From, Joins, NAME, Only, PickFor, Target, Worktree, short_path,
};
use crate::components::*;
use crate::sessions::{Place, Section, SessionRef};
use crate::style::Ui;
use crate::views::chat::servers_dialog;
use crate::views::settings::{confirm_dialog, group_dialog};
use crate::views::start;

pub fn overlays(app: &App, ui: &Ui) -> Option<El> {
    if let Some(asked) = app.approvals.first() {
        return Some(approval(app, ui, asked));
    }
    match &app.dialog {
        Some(dialog) => Some(open_dialog(app, ui, dialog)),
        None => open_menu(app, ui, app.context.as_ref()?),
    }
}

fn approval(app: &App, ui: &Ui, a: &Approval) -> El {
    let there = a.machine.as_ref().and_then(|m| {
        let own = |s: &&Section| s.place.machine.as_ref() == Some(m);
        app.sections.iter().find(own)?.heading.as_ref()
    });
    let there = there.map(|h| dialog_text(ui, &format!("On {}", h.name)));
    let rows = a.items.iter().map(|item| dialog_text(ui, item));
    let text = dialog_text(ui, &a.text);
    let content = there.into_iter().chain([text]).chain(rows);
    let number = a.number;
    let answer = |approved: bool| {
        move |a: &mut App, tx: &mut Tx| a.answer_approval(number, approved, tx.clock())
    };
    let buttons = [
        button(ui, &a.ok_label, false)
            .key("approval-ok")
            .on_press(answer(true)),
        button(ui, &a.deny_label, true)
            // So a stray Enter approves nothing.
            .autofocus()
            .key("approval-deny")
            .on_press(answer(false)),
    ];
    asking_dialog(ui, &a.title, content, buttons, answer(false))
        // A press that began on one request doesn't end on the next.
        .key(format!("approval-{number}"))
        .on_layout_tx(move |a: &mut App, _, tx: &mut Tx| a.approval_shown(number, tx.clock()))
}

/// An item that closes the menu, then does something.
fn item(
    ui: &Ui,
    label: &str,
    about: &str,
    chosen: bool,
    run: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    act(menu_item(ui, label, about, chosen), label, run)
}

fn act(item: El, label: &str, run: impl Fn(&mut App, &mut Tx) + 'static) -> El {
    item.key(format!("do-{label}"))
        .on_press(move |a: &mut App, tx: &mut Tx| {
            a.context = None;
            run(a, tx);
        })
}

fn open_menu(app: &App, ui: &Ui, open: &Context) -> Option<El> {
    let (heading, items) = match &open.target {
        Target::Session(at) if open.moving => ("Move to group", groups(app, ui, at)?),
        Target::Session(at) => ("", session(app, ui, at)?),
        Target::Group(place, id) => ("", group(app, ui, place, id.as_deref())?),
    };
    let close = |a: &mut App| a.context = None;
    Some(match open.from {
        From::Point(x, y) => menu_at(ui, (x, y), heading, items, move |a, _| close(a)),
        From::Key(key) => menu(ui, key, rune::Side::Bottom, heading, items, close),
    })
}

/// What Rune offers to do with a text or a text field.
pub fn text_menu(app: &App, ui: &Ui) -> Option<El> {
    let asked = app.text_menu.as_ref().filter(|m| m.is_open())?;
    let mut first = true;
    let items = asked
        .menu()
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            PopupEntry::Item(i) if i.is_enabled() => {
                let id = i.id().to_owned();
                let item = menu_item(ui, i.title(), "", i.is_checked())
                    .key(format!("text-{id}"))
                    .on_press(move |a: &mut App, tx: &mut Tx| a.close_text_menu(Some(&id), tx));
                Some(if std::mem::take(&mut first) {
                    item.autofocus()
                } else {
                    item
                })
            }
            PopupEntry::Item(i) => Some(menu_off(ui, i.title()).key(format!("text-{}", i.id()))),
            PopupEntry::Separator => Some(menu_divider(ui)),
            _ => None,
        });
    let items: Vec<El> = items.collect();
    let at = asked.point();
    let close = |a: &mut App, tx: &mut Tx| a.close_text_menu(None, tx);
    Some(menu_at(ui, (at.x, at.y), "", items, close).key("text-menu"))
}

fn session(app: &App, ui: &Ui, at: &SessionRef) -> Option<Vec<El>> {
    let (section, s) = app.session(at)?;
    let own = |run: fn(&mut App, &SessionRef, &mut Tx)| {
        let at = at.clone();
        move |a: &mut App, tx: &mut Tx| run(a, &at, tx)
    };
    let plain = |label: &str, run| item(ui, label, "", false, own(run));
    let toggle = |label: &str, field: &'static str, on: bool| {
        let at = at.clone();
        item(ui, label, "", on, move |a, _| {
            a.update_session(&at, json!({ field: !on }));
        })
    };
    let here = at.place.machine.is_none();
    let other = match s.kind.as_str() {
        "terminal" => "Switch to chat view",
        _ => "Switch to terminal view",
    };
    let split = if app.panes().len() > 1 && app.panes().contains(at) {
        Some(plain("Remove from split view", |a, at, tx| {
            a.remove_pane(at, tx)
        }))
    } else {
        let can = app.can_add_pane(at) && !ui.narrow;
        can.then(|| plain("Add to split view", |a, at, tx| a.add_pane(at, tx)))
    };
    let own_window = Only::Session(at.clone());
    let own_window = (!ui.narrow && !app.phone && !app.only_session()).then(|| {
        item(ui, "Open in a new window", "", false, move |a, _| {
            a.pop_out(&own_window);
        })
    });
    let again = if s.live {
        "Restart session"
    } else {
        "Start session"
    };
    let close = act(
        menu_danger(ui, "Close session"),
        "Close session",
        own(|a, at, _| a.ask_close(at)),
    );
    // Several windows can show a terminal, and it has one size.
    let fits = app.terminal_of(at).is_some_and(|t| t.running);
    let fit = fits.then(|| plain("Fit to this window", |a, at, _| a.take_over(at)));
    let rename = plain("Rename", |a, at, tx| {
        a.ask_name(Target::Session(at.clone()), tx);
    });
    let folder = (here && !app.phone).then(|| {
        [
            plain("Open in editor", |a, at, _| a.open_folder(at, "editor")),
            plain("Open in terminal", |a, at, _| a.open_folder(at, "terminal")),
        ]
    });
    let folder = folder.into_iter().flatten();
    let copy = plain("Copy session ID", |a, at, tx| a.copy_id(at, tx));
    let remote = s
        .live
        .then(|| plain("Enable remote control", |a, at, _| a.enable_remote(at)));
    if s.incognito {
        // Mandor saves nothing of it, so the rest can't be changed or started again.
        let items = [rename].into_iter().chain(split).chain(own_window);
        let items = items.chain([menu_divider(ui)]);
        let items = items.chain(folder).chain([copy]).chain(remote).chain(fit);
        return Some(items.chain([menu_divider(ui), close]).collect());
    }
    let mut items = vec![rename];
    let to = at.clone();
    let group = section.list.group_of(s).map_or("Ungrouped", |g| &g.name);
    items.push(
        menu_item(ui, "Move to group", group, false)
            .key("do-Move to group")
            .on_press(move |a: &mut App| {
                if let Some(open) = &mut a.context {
                    open.target = Target::Session(to.clone());
                    open.moving = true;
                }
            }),
    );
    items.extend(split);
    items.extend(own_window);
    items.push(menu_divider(ui));
    items.extend(folder);
    if let Some(pr) = s.pr.as_ref().filter(|pr| !pr.pr_url.is_empty()) {
        let url = pr.pr_url.clone();
        let label = format!("Open PR #{}", pr.pr_number);
        items.push(item(ui, &label, "", false, move |a, tx| {
            a.open_url(&url, tx);
        }));
    }
    items.push(copy);
    items.push(menu_divider(ui));
    items.push(toggle("Mute notifications", "muted", s.muted));
    items.push(toggle("Pin session", "noSuspend", s.no_suspend));
    items.push(toggle("Skip permissions", "wantYolo", s.want_yolo));
    items.push(menu_divider(ui));
    items.extend(remote);
    if s.live {
        items.push(plain("Suspend", |a, at, _| a.suspend(at)));
    }
    items.push(plain(again, |a, at, _| a.restart_session(at)));
    items.extend(fit);
    items.push(plain(other, |a, at, tx| a.switch_view(at, tx)));
    items.push(menu_divider(ui));
    items.push(close);
    Some(items)
}

fn groups(app: &App, ui: &Ui, at: &SessionRef) -> Option<Vec<El>> {
    let (section, s) = app.session(at)?;
    let in_group = section.list.group_of(s).map(|g| g.id.as_str());
    let one = |id: Option<&str>, name: &str| {
        let (at, id, chosen) = (at.clone(), id.map(str::to_owned), id == in_group);
        let key = format!("move-{}", id.as_deref().unwrap_or(""));
        item(ui, name, "", chosen, move |a, _| {
            a.move_to(&at, id.as_deref());
        })
        .key(key)
    };
    let (place, id) = (at.place.clone(), at.id.clone());
    let new = item(ui, "New group", "", false, move |a, tx| {
        a.ask_new_group(place.clone(), Joins::Session(id.clone()), tx);
    });
    let named = section
        .list
        .groups
        .iter()
        .map(|g| one(Some(&g.id), &g.name));
    let all = [one(None, "Ungrouped")].into_iter().chain(named);
    Some(all.chain([menu_divider(ui), new]).collect())
}

fn group(app: &App, ui: &Ui, place: &Place, id: Option<&str>) -> Option<Vec<El>> {
    let (to, group) = (place.clone(), id.map(str::to_owned));
    let new = item(ui, "New session here", "", false, move |a, tx| {
        a.new_session(to.clone(), group.as_deref(), tx);
    });
    let to = place.clone();
    let Some(id) = id else {
        let new_group = item(ui, "New group", "", false, move |a, tx| {
            a.ask_new_group(to.clone(), Joins::Nothing, tx);
        });
        let section = app.sections.iter().find(|s| s.place == *place)?;
        let heading = section
            .heading
            .as_ref()
            .filter(|_| !ui.narrow && app.only.is_none());
        let own_window = heading.map(|h| {
            let (what, label) = (
                Only::Place(place.clone()),
                format!("Open {} in a new window", h.name),
            );
            item(ui, &label, "", false, move |a, _| a.pop_out(&what)).key("do-own-window")
        });
        return Some([new, new_group].into_iter().chain(own_window).collect());
    };
    let g = app.group(place, id)?;
    let target = Target::Group(to.clone(), Some(id.to_owned()));
    let rename = item(ui, "Rename", "", false, move |a, tx| {
        a.ask_name(target.clone(), tx);
    });
    let (dir, group) = (g.dir.clone(), id.to_owned());
    let about = dir.as_deref().map_or("None".into(), short_path);
    let folder = item(ui, "Folder it collects", &about, false, move |a, _| {
        a.pick_folder(PickFor::Group(to.clone(), group.clone()), dir.as_deref());
    });
    let (to, group) = (place.clone(), id.to_owned());
    let no_folder = g.dir.as_ref().map(|_| {
        item(ui, "Stop collecting it", "", false, move |a, _| {
            a.set_group_folder(&to, &group, None);
        })
    });
    let (to, group) = (place.clone(), id.to_owned());
    let edit = item(ui, "Edit", "", false, move |a, _| a.edit_group(&to, &group));
    let (to, group) = (place.clone(), id.to_owned());
    let label = "Delete group";
    let delete = act(menu_danger(ui, label), label, move |a, _| {
        a.delete_group(&to, &group);
    });
    let panes = app.group_panes(place, id);
    let tile = (panes.len() > 1 && !ui.narrow).then(|| {
        item(ui, "Tile group", "", false, move |a, tx| {
            a.tile(panes.clone(), tx);
        })
    });
    let items = [new].into_iter().chain(tile);
    Some(
        items
            .chain([rename, edit, folder])
            .chain(no_folder)
            .chain([menu_divider(ui), delete])
            .collect(),
    )
}

fn cancel(ui: &Ui) -> El {
    button(ui, "Cancel", false)
        .key("dialog-cancel")
        .on_press(|a: &mut App| a.dialog = None)
}

fn open_dialog(app: &App, ui: &Ui, open: &Dialog) -> El {
    match open {
        Dialog::Rename(target, name) => {
            let heading = match target {
                Target::Session(_) => "Rename session",
                Target::Group(..) => "Rename group",
            };
            naming(ui, heading, "Rename", name)
        }
        Dialog::NewGroup(_, _, name) => naming(ui, "New group", "Create", name),
        Dialog::Close {
            at,
            worktree,
            remove,
        } => closing(app, ui, at, worktree.as_ref(), *remove),
        Dialog::Earlier => start::earlier_dialog(app, ui),
        Dialog::Confirm(what) => confirm_dialog(app, ui, what),
        Dialog::Group(g) => group_dialog(ui, g),
        Dialog::Servers(s) => servers_dialog(app, ui, s),
    }
}

fn naming(ui: &Ui, heading: &str, ok: &str, name: &rune::edit::TextEdit) -> El {
    let field = text_field(
        ui,
        NAME,
        "Name",
        "",
        name,
        App::dialog_name,
        |a: &mut App, _: &mut Tx| a.take_name(),
    );
    let ok = button(ui, ok, true)
        .key("dialog-ok")
        .on_press(App::take_name);
    let close = |a: &mut App| a.dialog = None;
    dialog(ui, heading, [field], [cancel(ui), ok], close)
}

fn closing(app: &App, ui: &Ui, at: &SessionRef, worktree: Option<&Worktree>, remove: bool) -> El {
    let session = app.session(at);
    let words = match session {
        Some((_, s)) if s.live => format!(
            "\u{201c}{}\u{201d} is running and will be stopped.",
            s.title()
        ),
        Some((_, s)) => format!("\u{201c}{}\u{201d} isn't running.", s.title()),
        None => "It is closed already.".into(),
    };
    let more = match session {
        Some((_, s)) if s.incognito => " Its conversation is saved nowhere, so it is gone then.",
        _ => " Its conversation stays on disk and can be resumed later.",
    };
    let mut content = vec![dialog_text(ui, &(words + more))];
    match worktree {
        Some(w) if w.dirty => content.push(dialog_text(
            ui,
            &format!(
                "Its worktree {} has uncommitted changes, so it stays.",
                short_path(&w.path)
            ),
        )),
        Some(w) => {
            let about = match &w.branch {
                Some(b) => format!("Keeps the branch {b}. {}", short_path(&w.path)),
                None => short_path(&w.path),
            };
            content.push(
                check_row(ui, "Remove its worktree too", &about, remove)
                    .key("close-worktree")
                    .on_press(|a: &mut App| {
                        if let Some(Dialog::Close { remove, .. }) = &mut a.dialog {
                            *remove = !*remove;
                        }
                    }),
            );
        }
        None => {}
    }
    let ok = button(ui, "Close session", true)
        .key("dialog-ok")
        .on_press(App::close_session);
    let close = |a: &mut App| a.dialog = None;
    dialog(ui, "Close session?", content, [cancel(ui), ok], close)
}
