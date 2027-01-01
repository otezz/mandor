//! The settings on a phone: its computers and what is its own first, then those of the computer
//! it is connected to, each section on a page of its own.

use rune::El;

use super::{act, event_line, flag_copy, notify, rows, this_app};
use crate::app::{App, Confirm, Dialog, Way};
use crate::components::icons::BACK;
use crate::components::*;
use crate::settings::{Page, SECTIONS, Section};
use crate::style::Ui;

pub fn view(app: &App, ui: &Ui, page: &Page, beside_sidebar: bool) -> El {
    let home = page.section == Section::Computers;
    let named = SECTIONS.iter().find(|(s, _)| *s == page.section);
    let heading = named.map_or("Settings", |(_, label)| label);
    let label = if home {
        "Back to sessions"
    } else {
        "Back to settings"
    };
    let back = icon_button(ui, &BACK, label)
        .key("close-settings")
        .on_press(App::leave_settings);
    let shown = match (home, app.main_state()) {
        (true, state) => first_page(app, ui, &state),
        (false, Ok(())) => {
            let whose = format!("On {}", app.main_name());
            let whose = dialog_text(ui, &whose).key("whose-settings");
            [whose].into_iter().chain(rows(app, ui, page)).collect()
        }
        (false, Err(why)) => vec![away(app, ui, &why)],
    };
    main_panel(ui, beside_sidebar)
        .child(header_bar(ui).child(back).child(title(ui, "", heading)))
        .child(settings_page(ui, shown).key(format!("settings-{heading}")))
}

/// Old values would look as if they could be changed.
fn away(app: &App, ui: &Ui, why: &str) -> El {
    let name = app.main_name();
    let words = format!("{name} can't be reached now, so its settings don't show. {why}");
    event_line(ui, words.trim_end(), false).key("settings-away")
}

fn first_page(app: &App, ui: &Ui, state: &Result<(), String>) -> Vec<El> {
    let mut all = computers(app, ui, state);
    all.push(setting_head(ui, "This phone"));
    all.extend(
        app.phone_push()
            .map(|push| notify(ui, push, App::set_phone_push)),
    );
    all.push(flag_copy(app, ui));
    all.push(setting_row(
        ui,
        "Text size",
        "Follows the text size in the phone's own settings.",
        nothing(),
    ));
    all.push(this_app(app, ui));
    let name = app.main_name();
    all.push(setting_head(ui, &format!("Settings of {name}")).key("main-settings"));
    if state.is_err() {
        all.push(away(app, ui, ""));
        return all;
    }
    all.extend(SECTIONS.map(|(section, label)| {
        let about = match section {
            Section::Machines => format!("The computers that {name} connects to"),
            Section::Remote => format!("How phones and browsers get in to {name}"),
            _ => String::new(),
        };
        setting_link(ui, label, &about)
            .key(format!("section-{label}"))
            .on_press(move |a: &mut App| a.show_section(section))
    }));
    all
}

fn computers(app: &App, ui: &Ui, state: &Result<(), String>) -> Vec<El> {
    let name = app.main_name();
    let forget = act(ui, "forget-access", "Forget", |a| {
        a.dialog = Some(Dialog::Confirm(Confirm::Forget));
    });
    let change = act(ui, "change-access", "Change", App::change_access);
    let doing = match state {
        Ok(()) => "Connected",
        Err(why) => why,
    };
    let address = app.address().filter(|a| *a != name);
    let main = [address.as_deref(), Some(doing)];
    let main: Vec<_> = main.into_iter().flatten().collect();
    let mut all = vec![
        setting_head(ui, "Computers"),
        setting_row(
            ui,
            &name,
            &format!("Main computer\n{}", main.join("\n")),
            setting_buttons([forget, change]),
        )
        .key("computer-main"),
    ];
    let doing = |way: Way| match way {
        Way::There => "Connected".to_owned(),
        Way::Away(why) => why,
        Way::Trying => "Connecting".to_owned(),
    };
    all.extend(app.computers.iter().map(|c| {
        let (removed, changed) = (c.id().to_owned(), c.id().to_owned());
        let buttons = setting_buttons([
            act(ui, &format!("forget-{}", c.id()), "Remove", move |a| {
                let what = Confirm::ForgetComputer(removed.clone());
                a.dialog = Some(Dialog::Confirm(what));
            }),
            act(ui, &format!("change-{}", c.id()), "Change", move |a| {
                a.change_computer(&changed);
            }),
        ]);
        let about = format!("{}\n{}", c.address(), doing(app.way_to(c)));
        setting_row(ui, c.name(), &about, buttons).key(format!("computer-{}", c.id()))
    }));
    let about = "The phone connects to each by itself, so one can be off without the others.";
    let add = act(ui, "add-computer", "Add", App::add_computer);
    all.push(setting_row(
        ui,
        "Another computer",
        about,
        setting_buttons([add]),
    ));
    all.extend(app.not_added().map(|m| {
        let url = m.url.clone();
        let add = act(ui, &format!("add-{}", m.id), "Add", move |a| {
            a.add_known(&url);
        });
        let about = format!("{}\nNot on this phone. {name} knows it.", m.url);
        setting_row(ui, &m.name, &about, setting_buttons([add])).key(format!("computer-{}", m.id))
    }));
    all
}
