use rune::{El, PointerPress, Side, Tx};

use crate::app::{App, Confirm, Dialog, Dragged, From, Menu, NAME_HERE, Shown, Target, short_path};
use crate::components::icons::{CLOCK, CLOSE, GEAR, LAPTOP, MOON, PEN, PERSON, PLUS, RESTART};
use crate::components::{
    attention_line, chosen_row, empty_line, footer_bar, footer_text, group_header, icon_button,
    kept_mark, label_header, landing_mark, menu, menu_off, menu_session, mini_button, name_field,
    nav_button, nav_list, notice_button, page_head, place_header, pr_mark, row_actions, row_list,
    search_field, session_row, shared_line, sidebar_panel, tab, tab_bar, wide_menu,
};
use crate::sessions::{
    Attention, Filter, Item, Place, SessionRef, SessionRow, active_count, attention, needs_you,
};
use crate::style::Ui;
use crate::views::sidebar_button;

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

/// Stands out while its menu is open.
fn chosen(app: &App, ui: &Ui, row: El, target: &Target) -> El {
    match app.menu_is_at(target) {
        true => chosen_row(ui, row),
        false => row,
    }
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
            .on_payload_drag_start(|a: &mut App, _, _| a.carried = false)
    } else {
        row
    }
}

fn nav(app: &App, ui: &Ui) -> El {
    let search = search_field(
        ui,
        "search",
        "Search sessions",
        &app.query,
        |a: &mut App| &mut a.query,
    );
    if app.phone {
        let resume = icon_button(ui, &CLOCK, "Resume a session")
            .key("resume-session")
            .on_press(|a: &mut App, tx: &mut Tx| a.resume_session(Place::default(), tx));
        let new = icon_button(ui, &PEN, "New session")
            .key("new-session")
            .on_press(|a: &mut App, tx: &mut Tx| a.new_session(Place::default(), None, tx));
        let hide = (!ui.narrow).then(|| sidebar_button(app, ui));
        let buttons = hide.into_iter().chain([resume, new]);
        let head = match app.sharing() {
            Some(shared) => {
                let stop = icon_button(ui, &CLOSE, "Don't share")
                    .key("stop-sharing")
                    .on_press(App::stop_sharing);
                let head = page_head(ui, "Share with", buttons.chain([stop]));
                nav_list().child(head).child(shared_line(
                    ui,
                    shared.files.is_empty(),
                    &shared.words(),
                ))
            }
            None => nav_list().child(page_head(ui, "Mandor", buttons)),
        };
        return head.child(search);
    }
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
        .child(search)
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
    let own = match item {
        Item::Session(s) => Some(Target::Session(s.at.clone())),
        Item::Group(g) => Some(Target::Group(g.place.clone(), g.id.clone())),
        _ => None,
    };
    match &app.renaming {
        Some((target, name)) if own.as_ref() == Some(target) => {
            return name_field(ui, NAME_HERE, name, App::name_here, App::end_naming);
        }
        _ => {}
    }
    match item {
        Item::Place(p) => {
            let icon = if p.heading.machine { &LAPTOP } else { &PERSON };
            let key = p.key.clone();
            let header = place_header(ui, icon, p)
                .key(format!("place-{}", p.key))
                .on_press(move |a: &mut App| a.toggle_place(&key));
            let header = match &p.heading.trouble {
                Some(trouble) => header.help(trouble.as_str()),
                None => header,
            };
            let header = with_new(ui, header, &p.place, None);
            with_menu(header, Target::Group(p.place.clone(), None))
        }
        Item::Label { place, name, count } => {
            label_header(ui, name, *count).key(format!("label-{place}-{name}"))
        }
        Item::Empty(text) => empty_line(ui, text).key("empty"),
        Item::Group(g) => {
            let group = g.clone();
            let header = group_header(ui, g)
                .key(format!("group-{}", g.key))
                .on_press(move |a: &mut App| a.toggle_group(&group));
            let header = match &g.dir {
                Some(dir) => header.help(short_path(dir)),
                None => header,
            };
            let header = with_new(ui, header, &g.place, g.id.as_deref());
            let target = Target::Group(g.place.clone(), g.id.clone());
            let header = movable(app, ui, header, &target, g.id.is_some());
            // Without a group it is the menu of the whole list.
            let header = match g.id {
                Some(_) => chosen(app, ui, header, &target),
                None => header,
            };
            with_menu(nameable(ui, header, &target), target)
        }
        Item::Session(s) => {
            let target = Target::Session(s.at.clone());
            let ui = &match app.menu_is_at(&target) {
                true => ui.on_control(),
                false => *ui,
            };
            let (at, narrow) = (s.at.clone(), ui.narrow);
            let pr = if ui.narrow {
                pr_button(ui, s)
            } else {
                s.pr.as_ref().map(|pr| pr_mark(ui, pr.pr_number))
            };
            let row = session_row(ui, s, pr)
                .key(row_key(&s.at))
                .help(format!("{}\n{}\n{}", s.title, short_path(&s.cwd), s.at.id))
                .on_press(move |a: &mut App, tx: &mut Tx| {
                    tx.instant();
                    a.open_chosen(at.clone());
                    if !narrow {
                        a.focus_main(tx);
                    }
                });
            let row = with_actions(ui, row, s);
            let row = chosen(app, ui, nameable(ui, row, &target), &target);
            with_menu(movable(app, ui, row, &target, true), target)
        }
    }
}

/// A double press gives it another name, and so does F2 while the pointer is on it.
fn nameable(ui: &Ui, row: El, target: &Target) -> El {
    if ui.narrow {
        return row;
    }
    let (named, pointed) = (target.clone(), target.clone());
    row.on_double_press(move |a: &mut App, tx: &mut Tx| a.ask_name(named.clone(), tx))
        .on_hover_change(move |a: &mut App, over, tx| a.point_at(&pointed, over, tx))
}

fn pr_button(ui: &Ui, s: &SessionRow) -> Option<El> {
    let pr = s.pr.as_ref()?;
    let url = pr.pr_url.clone();
    let mark = pr_mark(ui, pr.pr_number)
        .key(format!("pr-{}", s.at.id))
        .on_press(move |a: &mut App, tx: &mut Tx| a.open_url(&url, tx));
    Some(mark)
}

fn with_actions(ui: &Ui, row: El, s: &SessionRow) -> El {
    if ui.narrow {
        return row;
    }
    let suspend = s.live.then(|| {
        let at = s.at.clone();
        mini_button(ui, &MOON, "Suspend")
            .key(format!("suspend-{}", s.at.id))
            .on_press(move |a: &mut App| a.suspend(&at))
    });
    let at = s.at.clone();
    let close = mini_button(ui, &CLOSE, "Close session")
        .key(format!("close-{}", s.at.id))
        .on_press(move |a: &mut App| a.ask_close(&at));
    let pr = pr_button(ui, s).map(kept_mark);
    row_actions(ui, row, pr.into_iter().chain(suspend).chain([close]))
}

/// Offers a new session in what `header` is over.
fn with_new(ui: &Ui, header: El, place: &Place, group: Option<&str>) -> El {
    if ui.narrow {
        return header;
    }
    let (to, id) = (place.clone(), group.map(str::to_owned));
    let new = mini_button(ui, &PLUS, "New session here")
        .key(format!("new-in-{}", id.as_deref().unwrap_or_default()))
        .on_press(move |a: &mut App, tx: &mut Tx| a.new_session(to.clone(), id.as_deref(), tx));
    row_actions(ui, header, [new])
}

pub fn row_key(at: &SessionRef) -> String {
    let place = |p: &Option<String>| p.clone().unwrap_or_default();
    let (machine, profile) = (place(&at.place.machine), place(&at.place.profile));
    format!("session-{machine}-{profile}-{}", at.id)
}

fn footer(app: &App, ui: &Ui) -> El {
    let found = attention(&app.sections, app.current.as_ref());
    let words = needs_you(&found);
    let status = match () {
        _ if app.trouble.is_some() => footer_text(ui, "Not connected"),
        _ if found.is_empty() && app.menu != Some(Menu::Attention) => footer_text(ui, &words),
        _ => opens_attention(attention_line(ui, found.iter().any(|a| a.asks), &words)),
    };
    let waits = app.waits_to_restart();
    let update = ((app.update || waits) && !app.phone).then(|| {
        match waits {
            true => icon_button(ui, &RESTART, "Mandor restarts when no session is busy"),
            false => notice_button(ui, &RESTART, "Restart Mandor to update it"),
        }
        .key("update")
        .on_press(|a: &mut App| a.dialog = Some(Dialog::Confirm(Confirm::Restart)))
    });
    footer_bar(status).children(update).child(
        icon_button(ui, &GEAR, "Settings")
            .key("settings")
            .on_press(App::open_settings),
    )
}

/// Makes `button` list the sessions that want a look.
pub fn opens_attention(button: El) -> El {
    button
        .key(Menu::Attention.key())
        .on_press(|a: &mut App| a.menu = Some(Menu::Attention))
}

pub fn attention_menu(app: &App, ui: &Ui) -> Option<El> {
    app.menu.filter(|m| *m == Menu::Attention)?;
    let found = attention(&app.sections, app.current.as_ref());
    let mut items: Vec<El> = found.into_iter().map(|a| attention_item(ui, a)).collect();
    if items.is_empty() {
        items.push(menu_off(ui, "Nothing needs you any more"));
    }
    let side = if sidebar_shown(app, ui) {
        Side::Top
    } else {
        Side::Bottom
    };
    let close = |a: &mut App| a.menu = None;
    let list = menu(ui, Menu::Attention.key(), side, "", items, close);
    Some(wide_menu(list))
}

fn attention_item(ui: &Ui, a: Attention) -> El {
    let state = if a.asks {
        "Waiting for you"
    } else {
        "Finished"
    };
    let narrow = ui.narrow;
    menu_session(ui, &a.title, state, a.asks, &a.place)
        .key(format!("attention-{}", row_key(&a.at)))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            app.menu = None;
            app.open_chosen(a.at.clone());
            if !narrow {
                app.focus_main(tx);
            }
        })
}

pub fn sidebar_shown(app: &App, ui: &Ui) -> bool {
    if app.only_session() {
        return false;
    }
    if ui.narrow {
        app.shown == Shown::List
    } else {
        app.sidebar_open
    }
}
