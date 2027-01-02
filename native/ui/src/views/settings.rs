//! The settings page.

mod phone;

use rune::{El, Image, Side, Tx};
use serde_json::{Value, json};

use crate::app::{
    App, BELL_FILE, Confirm, Dialog, GroupEdit, Joins, Menu, PickFor, Push, short_path,
};
use crate::components::icons::{BACK, CLOSE, CODE, TERMINAL};
use crate::components::*;
use crate::sessions::Place;
use crate::settings::{Line, Notified, Page, Program, Remote, SECTIONS, Section};
use crate::start::{MODELS, folder_name};
use crate::style::Ui;
use crate::when::clock_text;

const HOURS: (f64, f64) = (1.0, 168.0);
const POINTS: (f64, f64) = (6.0, 24.0);

pub fn view(app: &App, ui: &Ui, page: &Page, beside_sidebar: bool) -> El {
    if app.phone {
        return phone::view(app, ui, page, beside_sidebar);
    }
    let (icon, label) = if ui.narrow {
        (&BACK, "Back to sessions")
    } else {
        (&CLOSE, "Close settings")
    };
    let close = icon_button(ui, icon, label)
        .key("close-settings")
        .on_press(App::close_settings);
    let head = header_bar(ui);
    let head = if ui.narrow {
        head.child(close).child(title(ui, "", "Settings"))
    } else {
        head.child(title(ui, "", "Settings")).child(close)
    };
    let tabs = SECTIONS.map(|(section, label)| {
        let key = format!("section-{label}");
        tab(ui, label, None, section == page.section)
            .key(key.clone())
            .on_press(move |a: &mut App, tx: &mut Tx| {
                a.show_section(section);
                tx.scroll_into_view_in("settings-tabs", &*key);
            })
    });
    main_panel(ui, beside_sidebar)
        .child(head)
        .child(settings_tabs(ui, tabs))
        .child(settings_page(ui, rows(app, ui, page)))
}

fn rows(app: &App, ui: &Ui, page: &Page) -> Vec<El> {
    match page.section {
        Section::General | Section::Computers => general(app, ui, page),
        Section::Appearance => appearance(app, ui, page),
        Section::Sessions => sessions(app, ui),
        Section::Notifications => notifications(app, ui, page),
        Section::Groups => groups(app, ui),
        Section::Profiles => profiles(ui, page),
        Section::Machines => machines(app, ui, page),
        Section::Remote => remote(app, ui, page),
        Section::About => about(app, ui, page),
    }
}

/// What a phone says instead: it shows the settings of a computer elsewhere.
fn or_phone<'a>(app: &App, desktop: &'a str, phone: &'a str) -> &'a str {
    if app.phone { phone } else { desktop }
}

fn flag_copy(app: &App, ui: &Ui) -> El {
    let about = "What you select in a conversation is copied at once.";
    let desktop = format!("{about} For this window only.");
    setting_row(
        ui,
        "Copy on select",
        or_phone(app, &desktop, about),
        switch(ui, "Copy on select", app.copy_on_select)
            .key("set-copy-on-select")
            .on_press(|a: &mut App| a.copy_on_select = !a.copy_on_select),
    )
}

fn flag(app: &App, ui: &Ui, key: &'static str, name: &str, about: &str) -> El {
    let on = app.prefs.on(key);
    let control = switch(ui, name, on)
        .key(format!("set-{key}"))
        .on_press(move |a: &mut App| a.set_pref(key, json!(!on)));
    setting_row(ui, name, about, control)
}

fn act(ui: &Ui, key: &str, label: &str, run: impl Fn(&mut App) + 'static) -> El {
    button(ui, label, false).key(key.to_owned()).on_press(run)
}

fn pick(app: &App, ui: &Ui, menu: Menu, what: &str, value: &str) -> El {
    picker(ui, what, value, app.menu == Some(menu))
        .key(menu.key())
        .on_press(move |a: &mut App| a.menu = Some(menu))
}

fn number(ui: &Ui, key: &'static str, now: f64, (least, most): (f64, f64), words: &str) -> El {
    let step = |sign: &str, label: &str, by: f64| {
        let to = (now + by).clamp(least, most);
        step_button(ui, sign, label)
            .key(format!("{label}-{key}"))
            .on_press(move |a: &mut App| a.set_pref(key, json!(to as i64)))
    };
    let (less, more) = (step("\u{2212}", "Less", -1.0), step("+", "More", 1.0));
    stepper(ui, words, less, more)
}

fn program_label(found: &[Program], command: &str, none: &str) -> String {
    let known = found.iter().find(|p| p.command == command);
    match known {
        Some(p) => p.name.clone(),
        None if command.is_empty() => none.into(),
        None => "Own command".into(),
    }
}

fn first_terminal(app: &App) -> &str {
    app.programs
        .terminals
        .first()
        .map_or("Automatic", |p| &p.name)
}

fn general(app: &App, ui: &Ui, page: &Page) -> Vec<El> {
    let editor = app.prefs.string("editorCommand");
    let terminal = app.prefs.string("terminalCommand");
    let editor_name = program_label(&app.programs.editors, editor, "VS Code");
    let terminal_name = program_label(&app.programs.terminals, terminal, first_terminal(app));
    let command = |line: Line| {
        let (key, name, hint, value, field): (_, _, _, _, fn(&mut App) -> &mut _) = match line {
            Line::Editor => (
                "editor-command",
                "Editor command",
                "code --wait",
                &page.editor,
                |a| a.settings_line(Line::Editor),
            ),
            Line::Terminal => (
                "terminal-command",
                "Terminal command, {path} is the folder",
                "ghostty --working-directory={path}",
                &page.terminal,
                |a| a.settings_line(Line::Terminal),
            ),
            _ => (
                "claude-path",
                "Path to claude",
                "The one on PATH",
                &page.claude,
                |a| a.settings_line(Line::Claude),
            ),
        };
        text_field(
            ui,
            key,
            name,
            hint,
            value,
            field,
            |a: &mut App, _: &mut Tx| {
                a.settle_lines();
            },
        )
    };
    let resume = flag(
        app,
        ui,
        "resumeOnStart",
        "Resume sessions after a restart",
        "Starts every session again when Mandor starts, one at a time.",
    );
    // The rest is for somebody who sits at that computer.
    if app.phone {
        let claude = [
            dialog_text(ui, "Saved when you leave this page."),
            command(Line::Claude),
        ];
        return vec![resume, setting_part(ui, claude)];
    }
    let tray = app.tray;
    // A browser has no tray.
    let keep = app.push().is_none().then(|| {
        setting_row(
            ui,
            "Keep in the tray",
            "Closing this window leaves it running, and it still rings. The tray icon or starting it again brings it back.",
            switch(ui, "Keep in the tray", tray)
                .key("set-tray")
                .on_press(move |a: &mut App| a.keep_in_tray(!tray)),
        )
    });
    let mut own: Vec<El> = keep.into_iter().collect();
    own.extend(page.at_login.map(|on| {
        setting_row(
            ui,
            "Start at login",
            "This window only, in the tray when it is kept there.",
            switch(ui, "Start at login", on)
                .key("set-at-login")
                .on_press(move |a: &mut App| a.start_at_login(!on)),
        )
    }));
    own.extend(page.on_boot.map(|on| {
        setting_row(
            ui,
            "Start Mandor with the computer",
            "In the background, so that sessions, browsers and phones work before a window is open.",
            switch(ui, "Start Mandor with the computer", on)
                .key("set-on-boot")
                .on_press(move |a: &mut App| a.start_on_boot(!on)),
        )
    }));
    let mut rows = vec![
        resume,
        flag_copy(app, ui),
        setting_row(
            ui,
            "Editor",
            "For \u{201c}Open in editor\u{201d}.",
            pick(app, ui, Menu::Editor, "Editor", &editor_name),
        ),
        setting_row(
            ui,
            "Terminal",
            "For \u{201c}Open in terminal\u{201d}.",
            pick(app, ui, Menu::Terminal, "Terminal", &terminal_name),
        ),
        setting_part(
            ui,
            [
                dialog_text(ui, "Commands of your own. Enter saves."),
                command(Line::Editor),
                command(Line::Terminal),
                command(Line::Claude),
            ],
        ),
    ];
    rows.splice(1..1, own);
    rows
}

fn appearance(app: &App, ui: &Ui, page: &Page) -> Vec<El> {
    let choices = app.theme_choices();
    let id = app.theme_id();
    let name = choices.iter().find(|(i, _)| i == id).map_or("", |(_, l)| l);
    let points = app.prefs.number("terminalFontSize", 11.0);
    let add = act(ui, "add-theme", "Add", |a| {
        if let Some(page) = &mut a.settings {
            page.adding = true;
        }
    });
    let mut rows = vec![
        setting_row(
            ui,
            "Theme",
            or_phone(
                app,
                "For this window and Mandor's own.",
                "For this phone and for the window there.",
            ),
            pick(app, ui, Menu::Theme, "Theme", name),
        ),
        setting_row(
            ui,
            "Terminal text size",
            or_phone(
                app,
                "In points. Ctrl and + or \u{2212} makes all of this window larger or smaller.",
                "In points. For this phone and for the window there.",
            ),
            number(ui, "terminalFontSize", points, POINTS, &points.to_string()),
        ),
        setting_row(
            ui,
            "Your themes",
            "Paste the palette of a Ghostty theme file.",
            add,
        ),
    ];
    if page.adding {
        let name = text_field(
            ui,
            "theme-name",
            "Name",
            "Custom theme",
            &page.theme_name,
            |a: &mut App| a.settings_line(Line::ThemeName),
            |a: &mut App, _: &mut Tx| a.add_theme(),
        );
        let paste = text_area(
            ui,
            "theme-text",
            "Palette",
            "palette = 0=#1d1f21\nbackground = #282c34\nforeground = #ffffff",
            &page.theme_text,
            |a: &mut App| a.settings_line(Line::ThemeText),
        );
        rows.push(adding(ui, page, [name, paste], "Add theme", App::add_theme));
    }
    for t in app.prefs.themes() {
        let id = t["id"].as_str().unwrap_or("").to_owned();
        let label = t["label"].as_str().unwrap_or("Custom theme");
        let key = format!("remove-theme-{id}");
        let remove = act(ui, &key, "Remove", move |a| a.remove_theme(&id));
        rows.push(setting_row(ui, label, "", remove));
    }
    rows
}

fn adding(
    ui: &Ui,
    page: &Page,
    fields: impl IntoIterator<Item = El>,
    label: &str,
    add: fn(&mut App),
) -> El {
    let trouble =
        (!page.trouble.is_empty()).then(|| event_line(ui, &page.trouble, true).key("trouble"));
    let cancel = act(ui, "cancel-adding", "Cancel", |a| {
        if let Some(page) = &mut a.settings {
            page.stop_adding();
        }
    });
    let ok = button(ui, label, true).key("add-it").on_press(add);
    let buttons = ask_actions().child(ok).child(cancel);
    let fields = fields.into_iter().chain(trouble).chain([buttons]);
    setting_part(ui, fields).key("adding")
}

fn sessions(app: &App, ui: &Ui) -> Vec<El> {
    let folder = app.prefs.string("defaultCwd").to_owned();
    let shown = match folder.as_str() {
        "" => "None: you choose one for each session.".into(),
        folder => short_path(folder),
    };
    let from = Some(folder.clone()).filter(|f| !f.is_empty());
    let choose = act(ui, "choose-folder", "Choose", move |a| {
        a.pick_folder(PickFor::Default, from.as_deref());
    });
    let clear = (!folder.is_empty()).then(|| {
        act(ui, "clear-folder", "Clear", |a| {
            a.set_pref("defaultCwd", json!(""));
        })
    });
    let buttons = clear.into_iter().chain([choose]);
    let model = app.prefs.string("defaultModel");
    let model = MODELS.iter().find(|(v, _)| *v == model);
    let mut rows = vec![
        setting_row(ui, "Default folder", &shown, setting_buttons(buttons)),
        setting_row(
            ui,
            "Model for new sessions",
            "",
            pick(
                app,
                ui,
                Menu::DefaultModel,
                "Model",
                model.map_or("Default", |(_, l)| l),
            ),
        ),
        flag(
            app,
            ui,
            "chatByDefault",
            "Chat view for new sessions",
            "Off starts new and resumed sessions in the terminal view.",
        ),
        flag(
            app,
            ui,
            "remoteByDefault",
            "Remote control for new sessions",
            "Shows them in the Claude app.",
        ),
        flag(
            app,
            ui,
            "closeWithoutApproval",
            "Let sessions close sessions freely",
            "Without asking you first. Those that work, wait for you or are incognito stay.",
        ),
        flag(
            app,
            ui,
            "messageWithoutAsking",
            "Let sessions message each other without asking",
            "In the chat view only. Terminal sessions keep asking.",
        ),
        flag(
            app,
            ui,
            "continueAfterLimit",
            "Continue when the usage limit resets",
            "Sessions that stopped at the limit go on by themselves, at most three times in a row. In the chat view only.",
        ),
        flag(
            app,
            ui,
            "continueAfterRestart",
            "Continue after a restart",
            "Sessions that a restart or a crash cut off go on by themselves, at most three times in a row. In the chat view only.",
        ),
        flag(
            app,
            ui,
            "suspendIdle",
            "Suspend idle sessions",
            "Stops their claude to free memory. They stay in the list and continue when opened.",
        ),
    ];
    if app.prefs.on("suspendIdle") {
        let hours = app.prefs.number("suspendIdleHours", 3.0);
        let words = format!("{hours} h");
        let control = number(ui, "suspendIdleHours", hours, HOURS, &words);
        rows.push(setting_row(
            ui,
            "Suspend after",
            "Hours without anything happening.",
            control,
        ));
    }
    rows
}

/// Whether what this runs on gets notifications while it is closed.
fn notify(ui: &Ui, push: Push, set: fn(&mut App, bool)) -> El {
    let name = "Notify this device";
    let switch = push.switch().map_or_else(spacer, |on| {
        switch(ui, name, on)
            .key("set-push")
            .on_press(move |a: &mut App| set(a, !on))
    });
    setting_row(ui, name, push.about(), switch)
}

fn notifications(app: &App, ui: &Ui, page: &Page) -> Vec<El> {
    let sound = app.prefs.string(BELL_FILE);
    let file_name = |path: &str| match path {
        "" => "The one that comes with Mandor.".to_owned(),
        path => folder_name(path).to_owned(),
    };
    let from = sound.rsplit_once('/').map(|(folder, _)| folder.to_owned());
    let usual = (!sound.is_empty()).then(|| {
        act(ui, "usual-sound", "Default", |a| {
            a.set_pref(BELL_FILE, json!(""));
        })
    });
    let choose = act(ui, "choose-sound", "Choose", move |a| {
        a.pick_folder(PickFor::Sound, from.as_deref());
    });
    let hear = act(ui, "try-sound", "Play", App::try_bell);
    let buttons = usual.into_iter().chain([choose, hear]);
    let here = app.push().map(|push| notify(ui, push, App::set_push));
    let rows = vec![
        flag(
            app,
            ui,
            "notifications",
            "Desktop notifications",
            or_phone(
                app,
                "When a session needs you and you aren't in this window or Mandor's own.",
                "On that computer, when a session needs you and you aren't in Mandor there.",
            ),
        ),
        flag(
            app,
            ui,
            "notifyTurnDone",
            "Also when a turn finishes",
            "Not only when Claude asks something. Phones get it a minute later, unless the session goes on.",
        ),
        flag(
            app,
            ui,
            "pushWhileFocused",
            "Always push to phones",
            or_phone(
                app,
                "Even while you are at this computer. Phones are set up from the phone.",
                "Also to this one, even while somebody is at that computer.",
            ),
        ),
        flag(
            app,
            ui,
            "bellSound",
            "Bell sound",
            or_phone(
                app,
                "When a session needs you.",
                "On that computer, when a session needs you.",
            ),
        ),
        setting_row(ui, "Sound", &file_name(sound), setting_buttons(buttons)),
    ];
    let paused = page.notified.iter().flat_map(|n| &n.paused);
    let paused = paused.filter(|p| p.until > app.now_ms()).map(|p| {
        let name = format!("{} takes no more notifications", p.service);
        let about = format!(
            "Until {}. Questions that are still open then are sent after that.",
            clock_text(p.until, app.now_ms())
        );
        setting_row(ui, &name, &about, nothing()).key(format!("paused-{}", p.service))
    });
    let devices = page.notified.iter().flat_map(|n| devices(app, ui, n));
    let rows = here.into_iter().chain(rows);
    paused.chain(rows).chain(devices).collect()
}

/// The phones and browsers that are notified.
fn devices(app: &App, ui: &Ui, all: &Notified) -> Vec<El> {
    let about = match all.devices.is_empty() {
        true => "None yet. A phone is added when you turn notifications on in its own app.",
        false => "One that you remove comes back when its app connects, unless it is off there.",
    };
    let mut rows = vec![
        setting_head(ui, "Notified devices"),
        dialog_text(ui, about).key("about-devices"),
    ];
    rows.extend(all.devices.iter().map(|d| {
        let at = |what: &str, at: Option<u64>| {
            at.map(|at| format!("{what} {}", clock_text(at, app.now_ms())))
        };
        let lines = [
            Some(d.service.clone()),
            at("Added", d.added),
            at("Last connected", d.seen),
            at("Last notified", d.sent),
        ];
        let lines: Vec<_> = lines.into_iter().flatten().collect();
        let id = d.id.clone();
        let remove = act(ui, &format!("remove-device-{id}"), "Remove", move |a| {
            a.remove_device(&id);
        });
        let name = d.name.as_deref().unwrap_or("Unknown device");
        setting_row(ui, name, &lines.join("\n"), setting_buttons([remove]))
            .key(format!("device-{}", d.id))
    }));
    rows
}

fn groups(app: &App, ui: &Ui) -> Vec<El> {
    let place = Place::default();
    let new = button(ui, "New group", false).key("new-group").on_press({
        let place = place.clone();
        move |a: &mut App, tx: &mut Tx| a.ask_new_group(place.clone(), Joins::Nothing, tx)
    });
    let mut rows = vec![setting_row(
        ui,
        "Groups",
        "Sessions started in a group's folder join it.",
        new,
    )];
    let section = app.sections.iter().find(|s| s.place == place);
    for g in section.iter().flat_map(|s| &s.list.groups) {
        let own = || (g.id.clone(), place.clone());
        let (edited, picked, cleared, deleted) = (own(), own(), own(), own());
        let about = match &g.dir {
            Some(dir) => short_path(dir),
            None => "Collects no folder".into(),
        };
        let from = g.dir.clone();
        let key = |what: &str| format!("{what}-group-{}", g.id);
        let choose = act(ui, &key("folder"), "Folder", move |a| {
            let (id, to) = picked.clone();
            a.pick_folder(PickFor::Group(to, id), from.as_deref());
        });
        let clear = g.dir.is_some().then(|| {
            act(ui, &key("clear"), "Clear folder", move |a| {
                a.set_group_folder(&cleared.1, &cleared.0, None);
            })
        });
        let edit = act(ui, &key("edit"), "Edit", move |a| {
            a.edit_group(&edited.1, &edited.0);
        });
        let delete = act(ui, &key("delete"), "Delete", move |a| {
            a.delete_group(&deleted.1, &deleted.0);
        });
        let buttons = [choose].into_iter().chain(clear).chain([edit, delete]);
        rows.push(setting_row(ui, &g.name, &about, setting_buttons(buttons)));
    }
    rows
}

fn profiles(ui: &Ui, page: &Page) -> Vec<El> {
    let add = act(ui, "add-profile", "Add", |a| {
        if let Some(page) = &mut a.settings {
            page.adding = true;
        }
    });
    let mut rows = vec![setting_row(
        ui,
        "Profiles",
        "Each is a Claude login and history of its own. Your own ~/.claude stays as it is.",
        add,
    )];
    if page.adding {
        let name = text_field(
            ui,
            "profile-name",
            "Name",
            "Personal",
            &page.profile_name,
            |a: &mut App| a.settings_line(Line::ProfileName),
            |a: &mut App, _: &mut Tx| a.save_profile(),
        );
        let new = page.profile.is_none();
        let copy = check_row(
            ui,
            "Copy my login",
            "Off starts logged out, to log in with another account",
            page.copy_login,
        )
        .key("copy-login")
        .on_press(|a: &mut App| {
            if let Some(page) = &mut a.settings {
                page.copy_login = !page.copy_login;
            }
        });
        rows.push(adding(
            ui,
            page,
            [name].into_iter().chain(new.then_some(copy)),
            if new { "Add profile" } else { "Rename" },
            App::save_profile,
        ));
    }
    for p in &page.profiles {
        let (what, named) = (p.clone(), p.clone());
        let place = Place {
            profile: Some(p.id.clone()),
            ..Place::default()
        };
        let key = |what: &str| format!("{what}-profile-{}", p.id);
        let new = button(ui, "New session", false)
            .key(key("start"))
            .on_press(move |a: &mut App, tx: &mut Tx| a.new_session(place.clone(), None, tx));
        let rename = act(ui, &key("rename"), "Rename", move |a| {
            a.edit_profile(&named)
        });
        let delete = act(ui, &key("delete"), "Delete", move |a| {
            a.dialog = Some(Dialog::Confirm(Confirm::DeleteProfile(what.clone())));
        });
        let buttons = setting_buttons([new, rename, delete]);
        rows.push(setting_row(ui, &p.name, "", buttons));
    }
    rows
}

fn machines(app: &App, ui: &Ui, page: &Page) -> Vec<El> {
    let about = or_phone(
        app,
        "Other computers running Mandor with remote access on. Their sessions show in the \
         sidebar, and sessions here can work with sessions there.",
        "Other computers running Mandor that this one connects to. Their sessions show in its \
         sidebar, and can work with those here. For this phone they are added under Computers.",
    );
    let Some(all) = &app.machines else {
        let (why, restart) = if app.update {
            let restart = act(ui, "restart-for-machines", "Restart Mandor", |a| {
                a.dialog = Some(Dialog::Confirm(Confirm::Restart));
            });
            let why = "A newer Mandor is installed, but the old one is still running. Restart it \
                       to set up machines here.";
            (why, restart)
        } else {
            let why = "The Mandor that is running is too old for this. Update it first.";
            (why, nothing())
        };
        return vec![setting_row(ui, "Machines", why, restart)];
    };
    let add = act(ui, "add-machine", "Add", |a| a.edit_machine(None));
    let mut rows = vec![setting_row(ui, "Machines", about, add)];
    if page.adding {
        rows.push(machine_form(ui, page));
    }
    for m in all {
        let (edited, removed, id) = (m.clone(), m.clone(), m.id.clone());
        let buttons = [
            act(ui, &format!("check-machine-{id}"), "Check", move |a| {
                a.check_machine(&id);
            }),
            act(ui, &format!("edit-machine-{}", m.id), "Edit", move |a| {
                a.edit_machine(Some(&edited));
            }),
            act(
                ui,
                &format!("remove-machine-{}", m.id),
                "Remove",
                move |a| {
                    let what = Confirm::RemoveMachine(removed.clone());
                    a.dialog = Some(Dialog::Confirm(what));
                },
            ),
        ];
        let about = page.checked.get(&m.id).unwrap_or(&m.url);
        rows.push(setting_row(ui, &m.name, about, setting_buttons(buttons)));
    }
    let own = format!(
        "{} {}. Give it that name on the others, so their sessions can answer.",
        or_phone(app, "This one calls itself", "It calls itself"),
        page.host
    );
    let whose = or_phone(app, "This computer", "Its own name");
    rows.push(setting_row(ui, whose, &own, nothing()));
    rows
}

fn machine_form(ui: &Ui, page: &Page) -> El {
    let save = |a: &mut App, _: &mut Tx| a.save_machine();
    let fields = [
        text_field(
            ui,
            "machine-name",
            "Name",
            "Studio",
            &page.machine_name,
            |a: &mut App| a.settings_line(Line::MachineName),
            save,
        ),
        text_field(
            ui,
            "machine-url",
            "Address",
            "https://studio.your-tailnet.ts.net",
            &page.machine_url,
            |a: &mut App| a.settings_line(Line::MachineUrl),
            save,
        ),
        secret_field(
            ui,
            "machine-token",
            "Access token",
            "From Remote access in its settings",
            page.machine.is_some(),
            &page.machine_token,
            |a: &mut App| a.settings_line(Line::MachineToken),
            save,
        ),
        dialog_text(
            ui,
            "Use an address only you can reach. The token gives full control of that computer.",
        ),
    ];
    let label = match (page.saving, page.machine.is_some()) {
        (true, _) => "Checking",
        (_, true) => "Save",
        (_, false) => "Add machine",
    };
    adding(ui, page, fields, label, App::save_machine)
}

fn about(app: &App, ui: &Ui, page: &Page) -> Vec<El> {
    let ask = |key: &str, label: &str, what: Confirm| {
        act(ui, key, label, move |a| {
            a.dialog = Some(Dialog::Confirm(what.clone()));
        })
    };
    let newer = match app.update {
        true => ". A newer one is installed: restart to use it.",
        false => "",
    };
    let version = match page.version.is_empty() {
        true => "Not known yet".to_owned(),
        false => format!("{}, on {}{newer}", page.version, page.host),
    };
    let restart = match app.waits_to_restart() {
        true => "Waits until no session is busy.",
        false => "Its sessions stop, and start again when resuming after a restart is on.",
    };
    vec![
        setting_row(ui, "Version", &version, nothing()),
        this_app(app, ui),
        setting_row(
            ui,
            "Restart Mandor",
            restart,
            ask("restart", "Restart", Confirm::Restart),
        ),
        flag(
            app,
            ui,
            "updateWhenIdle",
            "Restart for updates by itself",
            "Once a newer Mandor is installed and no session is busy.",
        ),
        setting_row(
            ui,
            "Quit Mandor",
            "Stops every running session.",
            ask("quit", "Quit", Confirm::Quit),
        ),
    ]
}

/// It can be another build than the Mandor it talks to.
fn this_app(app: &App, ui: &Ui) -> El {
    setting_row(ui, "This app", &app.built.to_string(), nothing())
}

/// How Mandor is reached, by this window too.
fn remote(app: &App, ui: &Ui, page: &Page) -> Vec<El> {
    let Some(r) = &page.remote else {
        let about = "This Mandor can't change it from here.";
        return vec![setting_row(ui, "Remote access", about, nothing())];
    };
    let lan = r.enabled && r.bind_lan;
    let said = |words: &str, error| event_line(ui, words, error).key("remote-said");
    let changed = page.remote_changed.then(|| {
        let restart = act(ui, "restart", "Restart", |a| {
            a.dialog = Some(Dialog::Confirm(Confirm::Restart));
        });
        setting_row(ui, "Saved", "It counts once Mandor has restarted.", restart)
    });
    let trouble = (!page.trouble.is_empty()).then(|| said(&page.trouble, true));
    let mut rows = vec![setting_row(
        ui,
        "Allow the local network",
        "Without it only this computer connects, and what a tunnel you trust, such as Tailscale, brings here.",
        switch(ui, "Allow the local network", lan)
            .key("set-lan")
            .on_press(move |a: &mut App| match lan {
                true => a.ask_remote(json!({ "bindLan": false })),
                false => a.change_remote(json!({ "enabled": true, "bindLan": true })),
            }),
    )];
    let host = if lan { &page.host } else { "127.0.0.1" };
    let address = match r.address.is_empty() {
        true => format!("http://{host}:{}", r.port),
        false => r.address.clone(),
    };
    let token = app.own_token();
    let copy = |key: &str, label: &str, words: String| {
        button(ui, label, false)
            .key(key)
            .on_press(move |a: &mut App, tx: &mut Tx| a.copy(&words, tx))
    };
    let link = copy(
        "copy-address",
        "Copy link",
        match token.is_empty() {
            true => address.clone(),
            false => format!("{address}/?token={token}"),
        },
    );
    rows.push(setting_row(ui, "Address", &address, link));
    rows.extend((!token.is_empty()).then(|| {
        setting_row(
            ui,
            "Token",
            "A phone or another Mandor asks for it, and the link has it. Whoever has it can run anything on that computer.",
            copy("copy-token", "Copy token", token),
        )
    }));
    rows.extend(phone_code(app, ui, page, r));
    let port = text_field(
        ui,
        "remote-port",
        "Port",
        "7420",
        &page.port,
        |a: &mut App| a.settings_line(Line::Port),
        |a: &mut App, _: &mut Tx| a.save_remote(),
    );
    let token = secret_field(
        ui,
        "remote-token",
        "Token",
        "Letters and digits",
        r.token,
        &page.token,
        |a: &mut App| a.settings_line(Line::Token),
        |a: &mut App, _: &mut Tx| a.save_remote(),
    );
    let label = if page.saving { "Saving" } else { "Save" };
    let save = button(ui, label, true)
        .key("save-remote")
        .on_press(App::save_remote);
    let buttons = ask_actions().child(save);
    let parts = [port, token].into_iter().chain(trouble).chain([buttons]);
    rows.push(setting_part(ui, parts).key("remote-lines"));
    rows.extend(changed);
    rows
}

/// What a phone scans to connect.
fn phone_code(app: &App, ui: &Ui, page: &Page, r: &Remote) -> Vec<El> {
    let (Some(address), token) = (&r.phone_address, app.own_token()) else {
        return Vec::new();
    };
    if token.is_empty() {
        return Vec::new();
    }
    let not_yet = match (page.remote_changed, address.is_empty()) {
        (true, _) => "Restart Mandor first: what was changed here counts after that.",
        (_, true) => {
            "It can't reach this computer yet. Allow the local network, or name the address of your tunnel with: mandor address <url>"
        }
        _ => "",
    };
    let name = "Connect a phone";
    if !not_yet.is_empty() {
        return vec![setting_row(ui, name, not_yet, nothing())];
    }
    let shown = page.code_shown;
    let label = if shown {
        "Hide QR code"
    } else {
        "Show QR code"
    };
    let flip = act(ui, "show-code", label, |a| {
        if let Some(page) = &mut a.settings {
            page.code_shown = !page.code_shown;
        }
    });
    let about =
        "Scan it with Mandor on the phone. The token is in it: don't share a picture of it.";
    let row = setting_row(ui, name, about, flip);
    let code = shown.then(|| qr_code(&format!("{address}/?token={token}")));
    let code = code.flatten().map(|code| {
        let at = event_line(ui, &format!("For a phone, at {address}"), false);
        setting_part(ui, [code, at]).key("phone-code")
    });
    [row].into_iter().chain(code).collect()
}

/// The menus of the page.
pub fn open_menu(app: &App, ui: &Ui) -> Option<El> {
    let which = app.menu?;
    if app.phone && app.settings.is_some() && app.main_state().is_err() {
        return None;
    }
    let set = |item: El, value: &str, key: &'static str| {
        let to: Value = json!(value);
        item.key(format!("item-{value}"))
            .on_press(move |a: &mut App| {
                a.menu = None;
                a.set_pref(key, to.clone());
            })
    };
    let choose = |value: &str, label: &str, now: &str, key| {
        set(menu_item(ui, label, "", value == now), value, key)
    };
    let program = |line: Line, name: &str, command: &str, now: &str, picture: Option<&Image>| {
        let other = if line == Line::Editor {
            &CODE
        } else {
            &TERMINAL
        };
        let to = command.to_owned();
        let picture = picture.map(|i| i.pixels());
        menu_item_with(ui, program_icon(ui, picture, other), name, command == now)
            .key(format!("item-{command}"))
            .on_press(move |a: &mut App| a.choose_program(line, &to))
    };
    let programs = |line, found: &[Program], key| -> Vec<El> {
        let now = app.prefs.string(key);
        let auto = program(line, "Automatic", "", now, None);
        let found = found
            .iter()
            .map(|p| program(line, &p.name, &p.command, now, p.picture.as_ref()));
        [auto].into_iter().chain(found).collect()
    };
    let items: Vec<El> = match which {
        Menu::Theme => {
            let now = app.theme_id();
            let all = app.theme_choices();
            all.iter()
                .map(|(id, l)| {
                    let sample = theme_sample(ui, &app.ui_in(id, ui));
                    let item = menu_item_with(ui, sample, l, id == now);
                    set(item, id, "theme")
                })
                .collect()
        }
        Menu::DefaultModel => {
            let now = app.prefs.string("defaultModel");
            let one = |(v, l): &(&str, &str)| choose(v, l, now, "defaultModel");
            MODELS.iter().map(one).collect()
        }
        Menu::Editor => programs(Line::Editor, &app.programs.editors, "editorCommand"),
        Menu::Terminal => programs(Line::Terminal, &app.programs.terminals, "terminalCommand"),
        _ => return None,
    };
    let close = |a: &mut App| a.menu = None;
    Some(menu(ui, which.key(), Side::Bottom, "", items, close))
}

/// What a group's new sessions can start with: its value and its name.
fn group_models() -> impl Iterator<Item = (Option<&'static str>, &'static str)> {
    let models = MODELS[1..]
        .iter()
        .map(|(value, name)| (Some(*value), *name));
    [(None, "Default setting"), (Some(""), "Claude's own")]
        .into_iter()
        .chain(models)
}

/// The menu of a group's dialog.
pub fn group_menu(app: &App, ui: &Ui) -> Option<El> {
    let which = app.menu.filter(|m| *m == Menu::GroupModel)?;
    let Some(Dialog::Group(g)) = &app.dialog else {
        return None;
    };
    let items = group_models().map(|(value, name)| {
        menu_item(ui, name, "", g.model.as_deref() == value)
            .key(format!("group-model-{name}"))
            .on_press(move |a: &mut App| {
                a.menu = None;
                if let Some(Dialog::Group(g)) = &mut a.dialog {
                    g.model = value.map(str::to_owned);
                }
            })
    });
    let close = |a: &mut App| a.menu = None;
    Some(menu(ui, which.key(), Side::Bottom, "", items, close))
}

pub fn group_dialog(app: &App, ui: &Ui, g: &GroupEdit) -> El {
    let close = |a: &mut App| a.dialog = None;
    let save = |a: &mut App, _: &mut Tx| a.save_group();
    let now = g.model.as_deref();
    let shown = group_models().find(|(value, _)| *value == now);
    let model = select_field(
        ui,
        Menu::GroupModel.key(),
        "Model for new sessions",
        shown.map_or(now.unwrap_or_default(), |(_, name)| name),
        "",
        app.menu == Some(Menu::GroupModel),
        |a: &mut App, _| a.menu = Some(Menu::GroupModel),
    );
    let worktree = check_row(
        ui,
        "Worktree",
        "New sessions work in a copy of the repository",
        g.worktree,
    )
    .key("group-worktree")
    .on_press(|a: &mut App| {
        if let Some(Dialog::Group(g)) = &mut a.dialog {
            g.worktree = !g.worktree;
        }
    });
    let content = [
        text_field(ui, "group-name", "Name", "", &g.name, App::group_name, save),
        text_field(
            ui,
            "group-prefix",
            "New sessions' names start with",
            "Nothing",
            &g.prefix,
            App::group_prefix,
            save,
        ),
        model,
        worktree,
    ];
    let buttons = [
        button(ui, "Cancel", false)
            .key("dialog-cancel")
            .on_press(close),
        button(ui, "Save", true)
            .key("dialog-ok")
            .on_press(App::save_group),
    ];
    dialog(ui, "Edit group", content, buttons, close)
}

/// What stopping Mandor stops.
fn stops(app: &App) -> String {
    let own = app.sections.iter().filter(|s| s.place.machine.is_none());
    let live = own.flat_map(|s| &s.list.sessions).filter(|s| s.live);
    let working: Vec<bool> = live.map(|s| s.status == "working").collect();
    let sessions = match working.len() {
        0 => return "No session is running.".into(),
        1 => "1 running session stops".to_owned(),
        n => format!("{n} running sessions stop"),
    };
    match working.iter().filter(|w| **w).count() {
        0 => format!("{sessions}."),
        n => format!("{sessions}, {n} in the middle of work."),
    }
}

/// What comes of those in the middle of work; nothing where none goes on by itself.
fn goes_on(app: &App) -> Option<&'static str> {
    let own = app.sections.iter().filter(|s| s.place.machine.is_none());
    let live = own.flat_map(|s| &s.list.sessions).filter(|s| s.live);
    let cut_off = live.filter(|s| s.status == "working" || s.waiting);
    let on: Vec<bool> = cut_off
        .map(|s| s.continue_after_restart == Some(true))
        .collect();
    match (on.contains(&true), on.contains(&false)) {
        (false, _) => None,
        (true, false) => Some("What is cut off continues by itself."),
        (true, true) => Some("Some of what is cut off continues by itself."),
    }
}

/// The sessions that a restart would cost something, the way Mandor sees it.
fn busy(app: &App) -> Vec<&str> {
    let own = app.sections.iter().filter(|s| s.place.machine.is_none());
    let live = own.flat_map(|s| &s.list.sessions).filter(|s| s.live);
    live.filter(|s| s.status == "working" || s.waiting || s.background_tasks > 0 || s.incognito)
        .map(|s| s.title())
        .collect()
}

fn restart_dialog(app: &App, ui: &Ui) -> El {
    const NAMED: usize = 3;
    let close = |a: &mut App| a.dialog = None;
    let busy = busy(app);
    let named = busy[..busy.len().min(NAMED)].join(", ");
    let names = match busy.len().saturating_sub(NAMED) {
        0 => named,
        more => format!("{named} and {more} more"),
    };
    let waits = app.waits_to_restart();
    let again = or_phone(app, "This window", "This phone");
    let mut words = vec![dialog_text(
        ui,
        &format!("{} {again} connects again by itself.", stops(app)),
    )];
    words.extend(goes_on(app).map(|on| dialog_text(ui, on)));
    if waits || (app.can_wait_to_restart() && !busy.is_empty()) {
        let what = match (waits, busy.is_empty()) {
            (true, true) => "It restarts in a few seconds.".to_owned(),
            (true, false) => format!("It waits until these are done: {names}."),
            (false, _) => format!("It can wait until these are done: {names}."),
        };
        words.push(dialog_text(ui, &what));
    }
    let wait = (app.can_wait_to_restart() && !busy.is_empty() && !waits).then(|| {
        button(ui, "Restart when idle", true)
            .key("dialog-wait")
            .on_press(|a: &mut App| a.restart_when_idle(true))
    });
    let cancel = match waits {
        true => button(ui, "Don't restart", false)
            .key("dialog-no-wait")
            .on_press(|a: &mut App| a.restart_when_idle(false)),
        false => button(ui, "Cancel", wait.is_none())
            .autofocus()
            .key("dialog-cancel")
            .on_press(close),
    };
    let now = button(
        ui,
        if busy.is_empty() {
            "Restart"
        } else {
            "Restart now"
        },
        false,
    )
    .key("dialog-ok")
    .on_press(App::confirm);
    let keep = waits.then(|| {
        button(ui, "Keep waiting", true)
            .autofocus()
            .key("dialog-cancel")
            .on_press(close)
    });
    let buttons = [cancel, now].into_iter().chain(wait).chain(keep);
    let heading = match waits {
        true => "Mandor restarts when idle",
        false => "Restart Mandor?",
    };
    dialog(ui, heading, words, buttons, close)
}

pub fn confirm_dialog(app: &App, ui: &Ui, what: &Confirm) -> El {
    let (heading, words, ok) = match what {
        Confirm::DeleteProfile(p) => (
            format!("Delete {}?", p.name),
            "Its login, settings and conversations are deleted for good.".into(),
            "Delete",
        ),
        Confirm::RemoveMachine(m) => (
            format!("Remove {}?", m.name),
            "Its sessions go from the sidebar. They keep running there.".into(),
            "Remove",
        ),
        Confirm::Restart => return restart_dialog(app, ui),
        Confirm::Forget => (
            "Forget this Mandor?".into(),
            match app.computers.iter().next() {
                Some(_) => "Its address and token are removed from this phone, and those of the other computers too. All sessions keep running.",
                None => "Its address and token are removed from this phone. Its sessions keep running.",
            }
            .into(),
            "Forget",
        ),
        Confirm::ForgetComputer(id) => {
            let c = app.computers.iter().find(|c| c.id() == id);
            (
                format!("Remove {}?", c.map_or("this computer", |c| c.name())),
                "Its address and token are removed from this phone, and its sessions from the list. They keep running there.".into(),
                "Remove",
            )
        }
        Confirm::Remote(_) => (
            "Change how Mandor is reached?".into(),
            "This phone can lose its connection once Mandor has restarted. You then set the new address or token under Computers, Change.".into(),
            "Change it",
        ),
        Confirm::Quit => (
            "Quit Mandor?".into(),
            format!(
                "{} {} has nothing to show until Mandor runs again.",
                stops(app),
                or_phone(app, "This window", "This phone")
            ),
            "Quit",
        ),
    };
    let close = |a: &mut App| a.dialog = None;
    let buttons = [
        button(ui, "Cancel", true)
            .autofocus()
            .key("dialog-cancel")
            .on_press(close),
        button(ui, ok, false)
            .key("dialog-ok")
            .on_press(App::confirm),
    ];
    dialog(ui, &heading, [dialog_text(ui, &words)], buttons, close)
}
