//! The settings page: reading what it needs, and saving what is changed at once.

use anyhow::Context as _;
use rune::edit::TextEdit;
use serde_json::{Value, json};

use super::menus::Dialog;
use super::{App, Msg, Shown};
use crate::conversation::decode;
use crate::sessions::{Machine, Place};
use crate::settings::{
    Line, Notified, Page, Prefs, Profile, Program, Programs, Remote, Section, parse_palette,
};
use crate::theme::DEFAULT_THEME;
use crate::version::told;

pub enum SettingsMsg {
    Programs(Programs),
    Remote(Option<Remote>),
    /// The remote settings are saved so.
    RemoteSaved(Remote),
    Profiles(Vec<Profile>),
    Notified(Option<Notified>),
    About {
        version: String,
        host: String,
    },
    Failed(String),
    /// Whether the system starts this window at login; `None` where it can't.
    AtLogin(Option<bool>),
    /// The same for Mandor itself.
    OnBoot(Option<bool>),
    /// What was being added is there now.
    Added,
    /// What checking the machine with this id found.
    Checked(String, String),
}

/// What is asked before it is done.
#[derive(Clone, Debug, PartialEq)]
pub enum Confirm {
    DeleteProfile(Profile),
    RemoveMachine(Machine),
    Restart,
    Quit,
    /// A change of the remote settings that can cut off the phone it comes from.
    Remote(Value),
    /// The phone's Mandors and their tokens.
    Forget,
    /// The phone's own connection to this computer.
    ForgetComputer(String),
}

/// A group's settings while they are edited.
pub struct GroupEdit {
    pub place: Place,
    pub id: String,
    pub name: TextEdit,
    pub prefix: TextEdit,
    pub worktree: bool,
    /// `None` for the default setting.
    pub model: Option<String>,
}

fn read<T: serde::de::DeserializeOwned + Default>(value: anyhow::Result<Value>) -> T {
    let value = value.ok().and_then(|v| serde_json::from_value(v).ok());
    value.unwrap_or_default()
}

impl App {
    pub fn open_settings(&mut self) {
        if self.settings.is_some() {
            return;
        }
        self.menu = None;
        self.context = None;
        let mut page = Page::new(&self.prefs);
        if self.phone {
            page.section = Section::Computers;
        }
        self.settings = Some(page);
        self.shown = Shown::Session;
        self.look_for_update();
        if !self.phone {
            self.at_login(None);
        }
        self.read_settings();
    }

    /// Reads what the page needs, when it couldn't be read before too.
    pub(super) fn read_missing_settings(&self) {
        if self.settings.as_ref().is_some_and(|p| p.version.is_empty()) {
            self.read_settings();
        }
    }

    fn read_settings(&self) {
        self.link.work(async |link, api| {
            let post = |msg| link.post(Msg::Settings(msg));
            post(SettingsMsg::Profiles(read(
                api.invoke("get_profiles", json!({})).await,
            )));
            let info = api.invoke("app_info", json!({})).await.unwrap_or_default();
            post(SettingsMsg::About {
                version: told(&info),
                host: info["host"].as_str().unwrap_or("").to_owned(),
            });
            let on_boot = api.invoke("start_on_boot", json!({})).await.ok();
            post(SettingsMsg::OnBoot(on_boot.and_then(|on| on.as_bool())));
            let remote = api.invoke("remote_config", json!({})).await.ok();
            let remote = remote.and_then(|r| serde_json::from_value(r).ok());
            post(SettingsMsg::Remote(remote));
        });
        self.look_for_devices();
        self.look_for_programs();
    }

    /// Reads which devices get notifications, while the page is open.
    pub(super) fn look_for_devices(&self) {
        if self.settings.is_none() {
            return;
        }
        self.link.work(async |link, api| {
            let all = api.invoke("push_devices", json!({})).await.ok();
            let all = all.and_then(|all| serde_json::from_value(all).ok());
            link.post(Msg::Settings(SettingsMsg::Notified(all)));
        });
    }

    /// Mandor tells when it is done, and the list is read again.
    pub fn remove_device(&mut self, id: &str) {
        self.act_simply(&Place::default(), "push_remove", json!({ "id": id }));
    }

    pub(super) fn look_for_programs(&self) {
        self.link.work(async |link, api| {
            let programs = async |command| read(api.invoke(command, json!({})).await);
            link.post(Msg::Settings(SettingsMsg::Programs(Programs {
                editors: programs("detect_editors").await,
                terminals: programs("detect_terminals").await,
            })));
        });
    }

    fn take_programs(&mut self, mut found: Programs) {
        let cache = self.pictures.as_deref();
        for p in found.editors.iter_mut().chain(&mut found.terminals) {
            let icon = p.icon.take();
            p.picture = icon.and_then(|data| decode(cache?, &data));
        }
        self.programs = found;
    }

    /// The program a folder opens in when it is the editor's or the terminal's turn, also when
    /// the user's own command starts it. `None` for a program Mandor doesn't know.
    pub fn program(&self, line: Line) -> Option<&Program> {
        let (found, usual) = match line {
            Line::Editor => (&self.programs.editors, Some("code")),
            _ => (&self.programs.terminals, None),
        };
        let first = found.first().map(|p| p.command.as_str());
        let command = match self.prefs.string(line.setting()) {
            "" => usual.or(first)?,
            command => command,
        };
        let exact = found.iter().find(|p| p.command == command);
        exact.or_else(|| found.iter().find(|p| p.is_started_by(command)))
    }

    pub fn close_settings(&mut self) {
        self.settle_lines();
        self.settings = None;
        self.menu = None;
        if self.current.is_none() || self.is_narrow() {
            self.shown = Shown::List;
        }
    }

    /// From a section back to the first page of a phone, and from there to the sessions.
    pub fn leave_settings(&mut self) {
        let first = self
            .settings
            .as_ref()
            .is_none_or(|p| p.section == Section::Computers);
        match self.phone && !first {
            true => self.show_section(Section::Computers),
            false => self.close_settings(),
        }
    }

    pub fn show_section(&mut self, section: Section) {
        self.settle_lines();
        self.menu = None;
        if let Some(page) = &mut self.settings {
            page.stop_adding();
            page.code_shown = false;
            page.section = section;
        }
        if section == Section::Notifications {
            self.look_for_devices();
        }
    }

    pub(super) fn settings_msg(&mut self, msg: SettingsMsg) -> bool {
        if let SettingsMsg::Programs(found) = msg {
            self.take_programs(found);
            return true;
        }
        if let SettingsMsg::About { host, .. } = &msg
            && !host.is_empty()
        {
            self.host.clone_from(host);
        }
        let Some(page) = &mut self.settings else {
            return false;
        };
        match msg {
            SettingsMsg::Programs(_) => {}
            SettingsMsg::Remote(remote) => page.take_remote(remote),
            SettingsMsg::RemoteSaved(remote) => {
                page.saving = false;
                page.remote_changed = true;
                page.take_remote(Some(remote));
            }
            SettingsMsg::Profiles(profiles) => page.profiles = profiles,
            SettingsMsg::Notified(all) => page.notified = all,
            SettingsMsg::About { version, host } => (page.version, page.host) = (version, host),
            SettingsMsg::AtLogin(starts) => page.at_login = starts,
            SettingsMsg::OnBoot(starts) => page.on_boot = starts,
            SettingsMsg::Failed(why) => {
                page.trouble = why;
                page.saving = false;
            }
            SettingsMsg::Checked(id, found) => drop(page.checked.insert(id, found)),
            SettingsMsg::Added => page.stop_adding(),
        }
        true
    }

    /// Changes a setting here at once, and for every client.
    pub fn set_pref(&mut self, key: &str, value: Value) {
        if !self.can_write() && self.link.api.is_some() {
            self.say_trouble("This window only looks, it changes nothing".into());
            return;
        }
        self.prefs.set(key, value.clone());
        let settings = self.prefs.json();
        self.apply_settings(&settings);
        self.act_simply(
            &Place::default(),
            "settings_update",
            json!({ "patch": { key: value } }),
        );
    }

    pub fn settings_line(&mut self, line: Line) -> &mut TextEdit {
        match &mut self.settings {
            Some(page) => page.line(line),
            None => &mut self.query,
        }
    }

    /// Saves what is written in the lines that are settings themselves.
    pub fn settle_lines(&mut self) {
        for line in [Line::Editor, Line::Terminal, Line::Claude] {
            let key = line.setting();
            let Some(page) = &mut self.settings else {
                return;
            };
            let text = page.line(line).text.trim().to_owned();
            if text == self.prefs.string(key) {
                continue;
            }
            self.set_pref(key, json!(text));
            if line == Line::Claude {
                let path = Some(text).filter(|t| !t.is_empty());
                self.act_simply(
                    &Place::default(),
                    "set_claude_path",
                    json!({ "path": path }),
                );
            }
        }
    }

    pub fn choose_program(&mut self, line: Line, command: &str) {
        self.menu = None;
        if self.settings.is_none() {
            self.set_pref(line.setting(), json!(command));
            return;
        }
        *self.settings_line(line) = TextEdit::new(command);
        self.settle_lines();
    }

    /// The themes to choose from, by id, the built-in ones first.
    pub fn theme_choices(&self) -> Vec<(String, String)> {
        let own: Vec<String> = self
            .prefs
            .themes()
            .iter()
            .filter_map(|t| t["id"].as_str().map(str::to_owned))
            .collect();
        let named = |(id, t): (&String, &crate::theme::Theme)| (id.clone(), t.label.clone());
        let (mine, mut all): (Vec<_>, Vec<_>) = self
            .themes
            .iter()
            .map(named)
            .partition(|(id, _)| own.contains(id));
        all.sort_by_key(|(id, _)| !id.starts_with("neutral"));
        all.extend(mine);
        all
    }

    pub fn theme_id(&self) -> &str {
        match self.themes.contains_key(&self.theme) {
            true => &self.theme,
            false => DEFAULT_THEME,
        }
    }

    pub fn add_theme(&mut self) {
        let id = format!("custom-{:x}", self.now_ms());
        let Some(page) = &mut self.settings else {
            return;
        };
        let Some(term) = parse_palette(&page.theme_text.text) else {
            page.trouble = "It needs palette 0 to 15, background and foreground.".into();
            return;
        };
        let label = match page.theme_name.text.trim() {
            "" => "Custom theme".to_owned(),
            name => name.to_owned(),
        };
        page.stop_adding();
        let mut themes = self.prefs.themes();
        themes.push(json!({ "id": id, "label": label, "term": term }));
        self.set_pref("customThemes", json!(themes));
        self.set_pref("theme", json!(id));
    }

    pub fn remove_theme(&mut self, id: &str) {
        let mut themes = self.prefs.themes();
        themes.retain(|t| t["id"] != id);
        if self.theme == id {
            self.set_pref("theme", json!(DEFAULT_THEME));
        }
        self.set_pref("customThemes", json!(themes));
    }

    /// Opens the form for another name for `p`.
    pub fn edit_profile(&mut self, p: &Profile) {
        if let Some(page) = &mut self.settings {
            page.stop_adding();
            page.adding = true;
            page.profile = Some(p.id.clone());
            page.profile_name = TextEdit::new(&p.name);
        }
    }

    /// Adds the profile that is described, or gives the one being changed its new name.
    pub fn save_profile(&mut self) {
        let id = format!("p{:x}", self.now_ms());
        let Some(page) = &mut self.settings else {
            return;
        };
        let name = page.profile_name.text.trim().to_owned();
        if name.is_empty() {
            page.trouble = "Give the profile a name.".into();
            return;
        }
        let (copy, renamed) = (page.copy_login, page.profile.clone());
        self.act(&Place::default(), async move |api, _| {
            let post = |msg| Ok(Some(Msg::Settings(msg)));
            let save = async || -> anyhow::Result<Value> {
                if renamed.is_none() {
                    api.invoke("create_profile", json!({ "id": id, "copyLogin": copy }))
                        .await?;
                }
                let all = api.invoke("get_profiles", json!({})).await?;
                let mut all: Vec<Value> = serde_json::from_value(all)?;
                match renamed {
                    Some(id) => {
                        let mut own = all.iter_mut().filter(|p| p["id"] == id.as_str());
                        let p = own.next().context("it was deleted")?;
                        p["name"] = json!(name);
                    }
                    None => all.push(json!({ "id": id, "name": name })),
                }
                api.invoke("save_profiles", json!({ "profiles": all }))
                    .await
            };
            match save().await {
                Ok(_) => post(SettingsMsg::Added),
                Err(e) => post(SettingsMsg::Failed(format!("{e:#}"))),
            }
        });
    }

    fn delete_profile(&mut self, id: String) {
        self.act(&Place::default(), async move |api, _| {
            let all = api.invoke("get_profiles", json!({})).await?;
            let mut all: Vec<Value> = serde_json::from_value(all)?;
            all.retain(|p| p["id"] != id.as_str());
            api.invoke("save_profiles", json!({ "profiles": all }))
                .await?;
            api.invoke("delete_profile", json!({ "id": id })).await?;
            Ok(Some(Msg::Settings(SettingsMsg::Added)))
        });
    }

    /// Opens the form for a new machine, or to change `m`.
    pub fn edit_machine(&mut self, m: Option<&Machine>) {
        let Some(page) = &mut self.settings else {
            return;
        };
        page.stop_adding();
        page.adding = true;
        if let Some(m) = m {
            page.machine = Some(m.id.clone());
            page.machine_name = TextEdit::new(&m.name);
            page.machine_url = TextEdit::new(&m.url);
        }
    }

    pub fn save_machine(&mut self) {
        let Some(page) = &mut self.settings else {
            return;
        };
        let said = |line: &TextEdit| line.text.trim().to_owned();
        let (name, url) = (said(&page.machine_name), said(&page.machine_url));
        let token = Some(said(&page.machine_token)).filter(|t| !t.is_empty());
        if page.saving {
            return;
        }
        if name.is_empty() || url.is_empty() {
            page.trouble = "It needs a name and an address.".into();
            return;
        }
        page.trouble.clear();
        let machine = json!({ "id": page.machine, "name": name, "url": url, "token": token });
        page.saving = self.link.can_write();
        self.act(&Place::default(), async move |api, _| {
            let saved = api
                .invoke("machine_save", json!({ "machine": machine }))
                .await;
            Ok(Some(Msg::Settings(match saved {
                Ok(_) => SettingsMsg::Added,
                Err(e) => SettingsMsg::Failed(format!("{e:#}")),
            })))
        });
    }

    pub fn check_machine(&mut self, id: &str) {
        let id = id.to_owned();
        if let Some(page) = &mut self.settings {
            page.checked.insert(id.clone(), "Checking".into());
        }
        self.act(&Place::default(), async move |api, _| {
            let found = match api.invoke("machine_check", json!({ "id": id })).await {
                Ok(info) => {
                    let host = info["host"].as_str().unwrap_or("");
                    format!("Works: {host} with Mandor {}", told(&info))
                }
                Err(e) => format!("{e:#}"),
            };
            Ok(Some(Msg::Settings(SettingsMsg::Checked(id, found))))
        });
    }

    pub fn start_on_boot(&mut self, on: bool) {
        self.act(&Place::default(), async move |api, _| {
            let args = json!({ "on": on });
            let now = api.invoke("start_on_boot_update", args).await?;
            Ok(Some(Msg::Settings(SettingsMsg::OnBoot(now.as_bool()))))
        });
    }

    /// What lets others in, as far as this client knows it: in a browser a cookie holds it.
    pub fn own_token(&self) -> String {
        let api = self.link.api.as_ref();
        api.map(|api| api.token()).unwrap_or_default()
    }

    /// Such a change can cut off a phone, so that asks first.
    pub fn ask_remote(&mut self, patch: Value) {
        match self.phone {
            true => self.dialog = Some(Dialog::Confirm(Confirm::Remote(patch))),
            false => self.change_remote(patch),
        }
    }

    /// Changes how Mandor is reached, from its next start on.
    pub fn change_remote(&mut self, patch: Value) {
        let Some(page) = &mut self.settings else {
            return;
        };
        if page.saving {
            return;
        }
        page.trouble.clear();
        page.saving = self.link.can_write();
        self.act(&Place::default(), async move |api, _| {
            let saved = api
                .invoke("remote_config_update", json!({ "patch": patch }))
                .await;
            let saved = saved.and_then(|r| Ok(serde_json::from_value(r)?));
            Ok(Some(Msg::Settings(match saved {
                Ok(remote) => SettingsMsg::RemoteSaved(remote),
                Err(e) => SettingsMsg::Failed(format!("{e:#}")),
            })))
        });
    }

    /// Saves the port and the token that are written, as far as they are new.
    pub fn save_remote(&mut self) {
        let Some(page) = &mut self.settings else {
            return;
        };
        let mut patch = json!({});
        let port = page.port.text.trim();
        match port.parse::<u16>() {
            Ok(n) if page.remote.as_ref().is_some_and(|r| r.port == n) => {}
            Ok(n) => patch["port"] = json!(n),
            Err(_) => {
                page.trouble = "The port must be a number from 1024 to 65535.".into();
                return;
            }
        }
        let token = page.token.text.trim();
        if !token.is_empty() {
            patch["token"] = json!(token);
        }
        if patch != json!({}) {
            self.ask_remote(patch);
        }
    }

    /// Reads the profiles again, here and in the sidebar.
    pub(super) fn reload_profiles(&mut self) {
        self.load(None);
        self.link.call("get_profiles", json!({}), |all| {
            Some(Msg::Settings(SettingsMsg::Profiles(read(all))))
        });
    }

    pub fn confirm(&mut self) {
        let Some(Dialog::Confirm(what)) = self.dialog.take() else {
            return;
        };
        match what {
            Confirm::DeleteProfile(p) => self.delete_profile(p.id),
            Confirm::RemoveMachine(m) => {
                self.act_simply(&Place::default(), "machine_delete", json!({ "id": m.id }));
            }
            Confirm::Remote(patch) => self.change_remote(patch),
            Confirm::Forget => self.forget_access(),
            Confirm::ForgetComputer(id) => self.forget_computer(&id),
            Confirm::Restart => self.act_simply(&Place::default(), "restart_app", json!({})),
            Confirm::Quit => self.act_simply(&Place::default(), "quit_app", json!({})),
        }
    }

    pub fn edit_group(&mut self, place: &Place, id: &str) {
        let Some(g) = self.group(place, id) else {
            return;
        };
        self.dialog = Some(Dialog::Group(GroupEdit {
            place: place.clone(),
            id: id.to_owned(),
            name: TextEdit::new(&g.name),
            prefix: TextEdit::new(g.name_prefix.as_deref().unwrap_or("")),
            worktree: g.worktree,
            model: g.model.clone(),
        }));
    }

    pub fn save_group(&mut self) {
        let Some(Dialog::Group(g)) = self.dialog.take() else {
            return;
        };
        let mut patch = json!({
            "namePrefix": g.prefix.text.trim(),
            "worktree": g.worktree,
            "model": g.model,
        });
        let name = g.name.text.trim();
        if !name.is_empty() {
            patch["name"] = json!(name);
        }
        let args = json!({ "id": g.id, "patch": patch });
        self.act_simply(&g.place, "group_update", args);
    }

    pub fn group_name(&mut self) -> &mut TextEdit {
        match &mut self.dialog {
            Some(Dialog::Group(g)) => &mut g.name,
            _ => &mut self.query,
        }
    }

    pub fn group_prefix(&mut self) -> &mut TextEdit {
        match &mut self.dialog {
            Some(Dialog::Group(g)) => &mut g.prefix,
            _ => &mut self.query,
        }
    }

    pub(super) fn keep_prefs(&mut self, settings: &Value) {
        let before = std::mem::replace(&mut self.prefs, Prefs::new(settings));
        let Some(page) = &mut self.settings else {
            return;
        };
        // What isn't being changed here follows, or closing the page would put it back.
        for line in [Line::Editor, Line::Terminal, Line::Claude] {
            let (old, new) = (
                before.string(line.setting()),
                self.prefs.string(line.setting()),
            );
            if old != new && page.line(line).text.trim() == old {
                *page.line(line) = TextEdit::new(new);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    #[test]
    fn closing_the_page_keeps_what_was_changed_elsewhere() {
        let mut app = demo::app();
        app.open_settings();
        app.settings_line(Line::Editor).insert("vim");
        app.apply_settings(&json!({ "claudePath": "/opt/claude", "editorCommand": "zed" }));
        app.close_settings();
        assert_eq!(app.prefs.string("claudePath"), "/opt/claude");
        assert_eq!(app.prefs.string("editorCommand"), "vim");
    }
}
