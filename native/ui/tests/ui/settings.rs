//! Drives the settings page without a window.

use mandor_ui::api::Api;
use mandor_ui::app::{App, Confirm, Dialog, Menu};
use mandor_ui::settings::{Remote, Section};
use mandor_ui::{demo, views};
use rune::{Env, Key, Runtime, WheelEvent};

fn window(app: App, size: (f32, f32)) -> Runtime<App> {
    let mut rt = Runtime::new(app, views::root, size, Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(0.02);
    rt
}

fn at(section: Section) -> Runtime<App> {
    window(demo::settings(section), (1240.0, 900.0))
}

fn click(rt: &mut Runtime<App>, key: &str) {
    assert!(rt.find(key).is_some(), "no {key} on screen");
    rt.click(key);
    rt.frame(0.02);
    rt.frame(0.02);
}

fn write(rt: &mut Runtime<App>, key: &str, words: &str) {
    click(rt, key);
    rt.key(Key::Text(words.into()).into());
    rt.frame(0.02);
}

#[test]
fn the_page_opens_and_closes_around_a_session() {
    let mut rt = window(demo::app(), (1240.0, 900.0));
    let before = rt.state.current.clone();
    click(&mut rt, "settings");
    assert!(rt.state.settings.is_some());
    click(&mut rt, "section-About");
    assert!(rt.find("restart").is_some());
    click(&mut rt, "close-settings");
    assert!(rt.state.settings.is_none());
    assert_eq!(rt.state.current, before);
}

#[test]
fn opening_a_session_leaves_the_page() {
    let mut rt = at(Section::General);
    rt.state.open(demo::here("titles"));
    rt.frame(0.02);
    assert!(rt.state.settings.is_none());
}

#[test]
fn switches_and_numbers_change_their_setting() {
    let mut rt = at(Section::Sessions);
    assert!(rt.find("More-suspendIdleHours").is_none());
    click(&mut rt, "set-suspendIdle");
    assert!(rt.state.prefs.on("suspendIdle"));
    click(&mut rt, "More-suspendIdleHours");
    assert_eq!(rt.state.prefs.number("suspendIdleHours", 3.0), 4.0);
    click(&mut rt, "set-chatByDefault");
    assert!(!rt.state.prefs.on("chatByDefault"));
}

#[test]
fn a_theme_is_chosen_from_its_menu() {
    let mut rt = at(Section::Appearance);
    click(&mut rt, "pick-theme");
    assert_eq!(rt.state.menu, Some(Menu::Theme));
    click(&mut rt, "item-mocha");
    assert_eq!(rt.state.menu, None);
    assert_eq!(rt.state.theme_id(), "mocha");
}

#[test]
fn a_pasted_theme_is_used_and_can_go_again() {
    let mut rt = at(Section::Appearance);
    click(&mut rt, "add-theme");
    click(&mut rt, "add-it");
    assert!(!rt.state.settings.as_ref().unwrap().trouble.is_empty());
    let mut palette = String::from("background = #101010\nforeground = #eeeeee\n");
    for i in 0..16 {
        palette += &format!("palette = {i}=#0000{i:02x}\n");
    }
    write(&mut rt, "theme-name", "Mine");
    write(&mut rt, "theme-text", &palette);
    click(&mut rt, "add-it");
    let id = rt.state.theme_id().to_owned();
    assert!(id.starts_with("custom-"), "{id}");
    click(&mut rt, &format!("remove-theme-{id}"));
    assert!(!rt.state.theme_id().starts_with("custom-"));
    assert!(rt.state.prefs.themes().is_empty());
}

#[test]
fn a_command_of_your_own_is_saved_when_the_page_closes() {
    let mut rt = at(Section::General);
    write(&mut rt, "editor-command", "vim");
    click(&mut rt, "close-settings");
    assert_eq!(rt.state.prefs.string("editorCommand"), "vim");
}

#[test]
fn deleting_quitting_and_restarting_ask_first() {
    let mut rt = at(Section::Profiles);
    click(&mut rt, "delete-profile-p1");
    let asks = |rt: &Runtime<App>, what: fn(&Confirm) -> bool| matches!(&rt.state.dialog, Some(Dialog::Confirm(c)) if what(c));
    assert!(asks(&rt, |c| matches!(c, Confirm::DeleteProfile(_))));
    click(&mut rt, "dialog-cancel");
    assert!(rt.state.dialog.is_none());
    click(&mut rt, "section-About");
    click(&mut rt, "quit");
    assert!(asks(&rt, |c| *c == Confirm::Quit));
}

#[test]
fn a_group_can_be_edited() {
    let mut rt = at(Section::Groups);
    let group = rt.state.sections[0].list.groups[0].id.clone();
    click(&mut rt, &format!("edit-group-{group}"));
    let was = |rt: &Runtime<App>| match &rt.state.dialog {
        Some(Dialog::Group(g)) => (g.worktree, g.model.clone()),
        _ => panic!("no group dialog"),
    };
    let (before, _) = was(&rt);
    click(&mut rt, "group-worktree");
    click(&mut rt, "pick-group-model");
    click(&mut rt, "group-model-Claude's own");
    assert!(rt.state.menu.is_none());
    assert_eq!(was(&rt), (!before, Some(String::new())));
}

#[test]
fn every_section_fits_a_small_window() {
    use mandor_ui::settings::SECTIONS;
    for (section, label) in SECTIONS {
        let mut rt = window(demo::settings(section), (390.0, 800.0));
        rt.frame(0.02);
        assert!(rt.find("close-settings").is_some(), "{label}");
    }
}

#[test]
fn the_devices_that_get_notifications_are_listed() {
    let listed = || demo::settings(Section::Notifications);
    for size in [(1240.0, 1600.0), (400.0, 3000.0)] {
        let rt = window(listed(), size);
        assert_eq!(keys(&rt, "device-"), ["phone", "old"]);
        assert_eq!(keys(&rt, "remove-device-"), ["phone", "old"]);
        assert_eq!(keys(&rt, "paused-"), ["push.example.com"]);

        let mut app = listed();
        let all = app.settings.as_mut().unwrap().notified.as_mut().unwrap();
        all.paused[0].until = 1;
        all.devices.clear();
        let rt = window(app, size);
        assert!(keys(&rt, "paused-").is_empty(), "it is over");
        assert!(rt.find("about-devices").is_some());

        let mut older = listed();
        older.settings.as_mut().unwrap().notified = None;
        let rt = window(older, size);
        assert!(rt.find("about-devices").is_none(), "it can't tell");
        assert!(rt.find("set-notifications").is_some());
    }
}

#[test]
fn a_machine_is_added_and_changed_in_the_same_form() {
    let mut rt = at(Section::Machines);
    click(&mut rt, "add-machine");
    click(&mut rt, "add-it");
    assert!(!rt.state.settings.as_ref().unwrap().trouble.is_empty());
    write(&mut rt, "machine-token", "secret");
    click(&mut rt, "edit-machine-attic");
    let page = rt.state.settings.as_ref().unwrap();
    assert_eq!(page.machine.as_deref(), Some("attic"));
    assert_eq!(page.machine_url.text, "http://attic:7420");
    assert_eq!(
        page.machine_token.text, "",
        "what was typed for another is gone"
    );
    assert!(page.trouble.is_empty());
    click(&mut rt, "cancel-adding");
    assert!(rt.find("machine-name").is_none());
    click(&mut rt, "remove-machine-attic");
    let dialog = &rt.state.dialog;
    assert!(matches!(dialog, Some(Dialog::Confirm(Confirm::RemoveMachine(m))) if m.id == "attic"));
}

#[test]
fn an_older_mandor_has_no_machines_to_set_up() {
    let old = |update| {
        let mut app = demo::settings(Section::Machines);
        app.machines = None;
        app.update = update;
        window(app, (1240.0, 900.0))
    };
    let rt = old(false);
    assert!(rt.find("add-machine").is_none() && rt.find("restart-for-machines").is_none());
    let mut rt = old(true);
    click(&mut rt, "restart-for-machines");
    let dialog = &rt.state.dialog;
    assert!(matches!(dialog, Some(Dialog::Confirm(Confirm::Restart))));
}

#[test]
fn the_window_stays_in_the_tray_when_asked_to() {
    let mut rt = at(Section::General);
    let shown = std::rc::Rc::new(std::cell::Cell::new(None));
    let icon = shown.clone();
    rt.state.watch_tray(move |on| icon.set(Some(on)));
    assert_eq!(shown.get(), Some(false));
    click(&mut rt, "set-tray");
    assert!(rt.state.tray);
    assert_eq!(shown.get(), Some(true));
    assert!(rt.find("set-at-login").is_some());
}

#[test]
fn remote_access_is_changed_here() {
    let mut rt = at(Section::Remote);
    for key in ["set-lan", "copy-address", "remote-port", "remote-token"] {
        assert!(rt.find(key).is_some(), "{key}");
    }
    assert!(rt.find("copy-token").is_none(), "it isn't known here");
    write(&mut rt, "remote-port", "x");
    click(&mut rt, "save-remote");
    let page = rt.state.settings.as_ref().unwrap();
    assert!(page.trouble.contains("port"));
}

#[test]
fn the_code_for_a_phone_shows_only_when_asked_for() {
    let remote = |phone_address: Option<&str>| Remote {
        phone_address: phone_address.map(Into::into),
        token: true,
        ..Remote::default()
    };
    let shown = |remote: Remote, changed: bool| {
        let api = Api::new("http://127.0.0.1:9".into(), "t".into(), false);
        let mut app = App::new(Some(api));
        app.open_settings();
        app.show_section(Section::Remote);
        let page = app.settings.as_mut().unwrap();
        page.take_remote(Some(remote));
        page.remote_changed = changed;
        window(app, (1240.0, 1200.0))
    };
    let mut rt = shown(remote(Some("http://192.168.1.5:7420")), false);
    assert!(rt.find("phone-code").is_none());
    click(&mut rt, "show-code");
    assert!(rt.find("phone-code").is_some());
    click(&mut rt, "section-General");
    click(&mut rt, "section-Remote access");
    assert!(rt.find("phone-code").is_none(), "it stayed on screen");
    for (address, changed) in [
        (None, false),
        (Some(""), false),
        (Some("http://192.168.1.5:7420"), true),
    ] {
        let rt = shown(remote(address), changed);
        assert!(rt.find("copy-token").is_some());
        assert!(rt.find("show-code").is_none(), "{address:?} {changed}");
    }
}

#[test]
fn a_mandor_that_cannot_start_by_itself_offers_nothing() {
    assert!(at(Section::General).find("set-on-boot").is_some());
    let mut app = demo::settings(Section::General);
    app.settings.as_mut().unwrap().on_boot = None;
    assert!(window(app, (1240.0, 1400.0)).find("set-on-boot").is_none());
}

#[test]
fn an_older_mandor_keeps_remote_access_to_itself() {
    let mut app = demo::settings(Section::Remote);
    app.settings.as_mut().unwrap().take_remote(None);
    let rt = window(app, (1240.0, 900.0));
    assert!(rt.find("set-lan").is_none());
}

#[test]
fn a_mouse_wheel_reaches_the_last_section_in_a_narrow_window() {
    let mut rt = window(demo::settings(Section::General), (400.0, 800.0));
    let about = |rt: &Runtime<App>| rt.find("section-About").unwrap().0;
    assert!(about(&rt) > 400.0);
    let tabs = rt.find("section-General").unwrap();
    let turn = WheelEvent::new(0.0, -2000.0).at(tabs.0, tabs.1);
    rt.wheel_event(turn.notch(true));
    for _ in 0..60 {
        rt.frame(0.02);
    }
    assert!(about(&rt) < 400.0, "{}", about(&rt));
}

#[test]
fn a_section_chosen_at_the_edge_comes_whole_into_view() {
    let mut rt = window(demo::settings(Section::General), (400.0, 800.0));
    let elements = rt.elements();
    let end = |e: &rune::ElementInfo| e.rect[0] + e.rect[2];
    let tabs = elements.iter().filter(|e| {
        let key = e.key.as_deref().unwrap_or_default();
        key.starts_with("section-")
    });
    let cut = tabs
        .clone()
        .find(|e| end(e) > 400.0)
        .expect("a tab over the edge");
    let key = cut.key.clone().unwrap();
    rt.click(&key);
    for _ in 0..60 {
        rt.frame(0.02);
    }
    let elements = rt.elements();
    let now = elements.iter().find(|e| e.key.as_deref() == Some(&*key));
    assert!(end(now.unwrap()) <= 400.0, "{key}");
}

fn phone(section: Section) -> Runtime<App> {
    let mut app = demo::settings(section);
    app.on_phone();
    window(app, (400.0, 3000.0))
}

/// The keys of what is on the page.
fn keys(rt: &Runtime<App>, start: &str) -> Vec<String> {
    let elements = rt.elements();
    let keys = elements.iter().filter_map(|e| e.key.as_deref());
    let keys = keys.filter_map(|k| k.strip_prefix(start));
    keys.map(str::to_owned).collect()
}

#[test]
fn a_phone_opens_at_its_computers_and_a_desktop_does_not() {
    for (is_phone, first) in [(true, Section::Computers), (false, Section::General)] {
        let mut app = demo::app();
        if is_phone {
            app.on_phone();
        }
        app.open_settings();
        let rt = window(app, (400.0, 3000.0));
        assert_eq!(rt.state.settings.as_ref().unwrap().section, first);
        assert_eq!(rt.find("computer-main").is_some(), is_phone);
    }
}

#[test]
fn a_desktop_has_its_sections_and_rows() {
    use mandor_ui::settings::SECTIONS;
    let rt = window(demo::settings(Section::General), (1240.0, 3000.0));
    let labels = SECTIONS.map(|(_, label)| label.to_owned());
    assert_eq!(keys(&rt, "section-"), labels);
    let rows = [
        "Resume sessions after a restart",
        "Keep in the tray",
        "Start at login",
        "Start Mandor with the computer",
        "Copy on select",
        "Editor",
        "Terminal",
    ];
    assert_eq!(keys(&rt, "setting-"), rows);
}

#[test]
fn a_phone_goes_into_a_section_and_back() {
    let mut rt = phone(Section::Computers);
    assert!(rt.find("set-copy-on-select").is_some());
    click(&mut rt, "section-General");
    assert!(rt.find("set-resumeOnStart").is_some() && rt.find("claude-path").is_some());
    for key in ["set-copy-on-select", "editor-command"] {
        assert!(rt.find(key).is_none(), "{key}");
    }
    click(&mut rt, "close-settings");
    assert!(rt.find("computer-main").is_some());
    click(&mut rt, "section-About");
    rt.state.go_back();
    rt.invalidate();
    rt.frame(0.02);
    assert!(rt.find("computer-main").is_some());
    click(&mut rt, "close-settings");
    assert!(rt.state.settings.is_none());
}

#[test]
fn without_a_connection_a_phone_shows_only_what_is_its_own() {
    let mut rt = phone(Section::Computers);
    rt.state.trouble = Some("It is off.".into());
    rt.invalidate();
    rt.frame(0.02);
    for key in [
        "change-access",
        "forget-access",
        "add-computer",
        "add-attic",
    ] {
        assert!(rt.find(key).is_some(), "{key}");
    }
    assert!(rt.find("settings-away").is_some() && rt.find("section-General").is_none());
    let mut rt = phone(Section::Remote);
    assert!(rt.find("set-lan").is_some());
    rt.state.trouble = Some("It is off.".into());
    rt.invalidate();
    rt.frame(0.02);
    assert!(rt.find("settings-away").is_some() && rt.find("set-lan").is_none());
}

#[test]
fn a_phone_asks_before_it_can_cut_itself_off() {
    let mut rt = phone(Section::Remote);
    let asked =
        |rt: &Runtime<App>| matches!(rt.state.dialog, Some(Dialog::Confirm(Confirm::Remote(_))));
    write(&mut rt, "remote-token", "new");
    click(&mut rt, "save-remote");
    assert!(asked(&rt));
}

#[test]
fn a_known_computer_is_added_with_its_address() {
    let mut rt = phone(Section::Computers);
    click(&mut rt, "add-attic");
    let page = rt.state.connecting.as_ref().unwrap();
    assert_eq!(page.url.text, "http://attic:7420");
    click(&mut rt, "close-connect");
    assert!(rt.find("computer-main").is_some());
}

#[test]
fn going_back_from_the_connect_page_ends_at_the_computers() {
    let mut rt = phone(Section::Computers);
    rt.hooks.on_key_capture = Some(App::shortcut);
    let go_back = |rt: &mut Runtime<App>| {
        rt.key(Key::Escape.into());
        rt.frame(0.02);
    };
    click(&mut rt, "add-computer");
    go_back(&mut rt);
    assert!(rt.state.connecting.is_none());
    assert!(rt.find("computer-main").is_some());
    // The first of all has nothing behind it.
    rt.state.connecting = Some(Default::default());
    go_back(&mut rt);
    assert!(rt.state.connecting.is_some() && rt.state.settings.is_some());
}

#[test]
fn nothing_covers_the_words_with_the_largest_text() {
    let mut app = demo::settings(Section::Computers);
    app.on_phone();
    // An iPhone's width, with text 1.6 times as large.
    let rt = window(app, (251.0, 3000.0));
    let elements = rt.elements();
    let rect = |key: &str| {
        let found = elements.iter().find(|e| e.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("no {key}")).rect
    };
    for key in ["change-access", "forget-access", "add-attic"] {
        let [x, _, w, _] = rect(key);
        assert!(x >= 0.0 && x + w <= 251.0, "{key}");
    }
    let ([x, y, w, h], button) = (rect("words-Mandor"), rect("forget-access"));
    assert!(w >= 150.0 && (x + w <= button[0] || y + h <= button[1]));
}

#[test]
fn the_app_tells_its_own_build_even_without_a_connection() {
    let about = window(demo::settings(Section::About), (1240.0, 900.0));
    assert_eq!(keys(&about, "setting-")[..2], ["Version", "This app"]);
    let mut rt = phone(Section::Computers);
    rt.state.trouble = Some("It is off.".into());
    rt.invalidate();
    rt.frame(0.02);
    assert!(rt.find("setting-This app").is_some());
}
