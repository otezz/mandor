//! Mandor's settings as its store keeps them, and what the settings page is editing.

use std::collections::HashMap;

use rune::Image;
use rune::edit::TextEdit;
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// The settings of the default profile, by the names in the store.
#[derive(Clone, Debug, Default)]
pub struct Prefs(Map<String, Value>);

/// Switches that are on until turned off.
const ON: [&str; 3] = ["notifications", "bellSound", "chatByDefault"];

impl Prefs {
    pub fn new(settings: &Value) -> Self {
        Self(settings.as_object().cloned().unwrap_or_default())
    }

    pub fn on(&self, key: &str) -> bool {
        let set = self.0.get(key).and_then(Value::as_bool);
        set.unwrap_or(ON.contains(&key))
    }

    pub fn string(&self, key: &str) -> &str {
        self.0.get(key).and_then(Value::as_str).unwrap_or("")
    }

    pub fn number(&self, key: &str, usual: f64) -> f64 {
        self.0.get(key).and_then(Value::as_f64).unwrap_or(usual)
    }

    pub fn themes(&self) -> Vec<Value> {
        let themes = self.0.get("customThemes").and_then(Value::as_array);
        themes.cloned().unwrap_or_default()
    }

    pub fn set(&mut self, key: &str, value: Value) {
        self.0.insert(key.to_owned(), value);
    }

    pub fn json(&self) -> Value {
        Value::Object(self.0.clone())
    }
}

/// An editor or terminal found on the computer.
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct Program {
    pub name: String,
    pub command: String,
    /// Its icon as a `data:` URL, where one was found.
    pub icon: Option<String>,
    #[serde(skip)]
    pub picture: Option<Image>,
}

impl Program {
    /// Whether `command` starts this program, whatever else it asks of it.
    pub fn is_started_by(&self, command: &str) -> bool {
        started(command).is_some_and(|p| started(&self.command) == Some(p))
    }
}

/// The program in a command line, without its folder. `open -na App` starts App.
fn started(command: &str) -> Option<&str> {
    let mut words = command.split_whitespace();
    let program = words.next()?.rsplit('/').next()?;
    match program {
        "open" => words.find(|w| !w.starts_with('-')),
        _ => Some(program),
    }
}

/// The programs a session's folder opens in.
#[derive(Default)]
pub struct Programs {
    pub editors: Vec<Program>,
    pub terminals: Vec<Program>,
}

/// How Mandor is reached from elsewhere.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Remote {
    pub enabled: bool,
    pub port: u16,
    pub bind_lan: bool,
    /// Where a phone reaches it, when the user named one.
    pub address: String,
    /// The same, or else this computer's in the local network. Empty when a phone can't reach it,
    /// `None` when this Mandor can't tell.
    pub phone_address: Option<String>,
    /// Whether there is one.
    pub token: bool,
}

/// Who gets notifications, and the services that take none now.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Notified {
    pub devices: Vec<Device>,
    pub paused: Vec<Paused>,
}

/// Times are in ms since 1970, and missing for what an older Mandor didn't keep.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Device {
    pub id: String,
    pub name: Option<String>,
    /// The host that brings them to it.
    pub service: String,
    pub added: Option<u64>,
    pub seen: Option<u64>,
    pub sent: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Paused {
    pub service: String,
    pub until: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    General,
    /// The first page on a phone, which has the others on it.
    Computers,
    Appearance,
    Sessions,
    Notifications,
    Groups,
    Profiles,
    Machines,
    Remote,
    About,
}

/// Those of the computer.
pub const SECTIONS: [(Section, &str); 9] = [
    (Section::General, "General"),
    (Section::Appearance, "Appearance"),
    (Section::Sessions, "Sessions"),
    (Section::Notifications, "Notifications"),
    (Section::Groups, "Groups"),
    (Section::Profiles, "Profiles"),
    (Section::Machines, "Machines"),
    (Section::Remote, "Remote access"),
    (Section::About, "About"),
];

/// A line of the page that is written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Editor,
    Terminal,
    Claude,
    ThemeName,
    ThemeText,
    ProfileName,
    MachineName,
    MachineUrl,
    MachineToken,
    Port,
    Token,
}

impl Line {
    /// The setting it is, for one that is a setting itself.
    pub fn setting(self) -> &'static str {
        match self {
            Self::Editor => "editorCommand",
            Self::Terminal => "terminalCommand",
            Self::Claude => "claudePath",
            _ => "",
        }
    }

    /// What Mandor calls the program that it names.
    pub fn with(self) -> &'static str {
        match self {
            Self::Editor => "editor",
            _ => "terminal",
        }
    }
}

/// The settings page while it is open.
#[derive(Default)]
pub struct Page {
    pub section: Section,
    pub editor: TextEdit,
    pub terminal: TextEdit,
    pub claude: TextEdit,
    pub theme_name: TextEdit,
    pub theme_text: TextEdit,
    pub profile_name: TextEdit,
    pub copy_login: bool,
    /// The profile being renamed, when it isn't a new one.
    pub profile: Option<String>,
    pub machine_name: TextEdit,
    pub machine_url: TextEdit,
    pub machine_token: TextEdit,
    /// The machine being changed, when it isn't a new one.
    pub machine: Option<String>,
    /// It is being reached before it is saved.
    pub saving: bool,
    /// What checking a machine found, by its id.
    pub checked: HashMap<String, String>,
    pub adding: bool,
    pub trouble: String,
    pub profiles: Vec<Profile>,
    /// As it is saved; `None` when this Mandor can't tell.
    pub remote: Option<Remote>,
    /// `None` when this Mandor can't tell.
    pub notified: Option<Notified>,
    pub port: TextEdit,
    pub token: TextEdit,
    /// It was changed, and Mandor has to restart for it.
    pub remote_changed: bool,
    /// The QR code for a phone is on screen. It has the token, so only when asked for.
    pub code_shown: bool,
    /// Whether the system starts this window at login, where it can.
    pub at_login: Option<bool>,
    /// Whether Mandor starts with its computer, where it can.
    pub on_boot: Option<bool>,
    pub version: String,
    pub host: String,
}

impl Page {
    pub fn new(prefs: &Prefs) -> Self {
        let line = |key| TextEdit::new(prefs.string(key));
        Self {
            editor: line("editorCommand"),
            terminal: line("terminalCommand"),
            claude: line("claudePath"),
            ..Self::default()
        }
    }

    pub fn line(&mut self, line: Line) -> &mut TextEdit {
        match line {
            Line::Editor => &mut self.editor,
            Line::Terminal => &mut self.terminal,
            Line::Claude => &mut self.claude,
            Line::ThemeName => &mut self.theme_name,
            Line::ThemeText => &mut self.theme_text,
            Line::ProfileName => &mut self.profile_name,
            Line::MachineName => &mut self.machine_name,
            Line::MachineUrl => &mut self.machine_url,
            Line::MachineToken => &mut self.machine_token,
            Line::Port => &mut self.port,
            Line::Token => &mut self.token,
        }
    }

    pub fn take_remote(&mut self, remote: Option<Remote>) {
        if let Some(remote) = &remote {
            self.port = TextEdit::new(remote.port.to_string());
        }
        self.token = TextEdit::new("");
        self.remote = remote;
    }

    /// Back to nothing being added.
    pub fn stop_adding(&mut self) {
        self.adding = false;
        self.copy_login = false;
        self.saving = false;
        self.machine = None;
        self.profile = None;
        self.trouble.clear();
        for line in [
            Line::ThemeName,
            Line::ThemeText,
            Line::ProfileName,
            Line::MachineName,
            Line::MachineUrl,
            Line::MachineToken,
        ] {
            *self.line(line) = TextEdit::new("");
        }
    }
}

fn colour(v: &str) -> Option<String> {
    let hex = v.strip_prefix('#').unwrap_or(v);
    let ok = hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit());
    ok.then(|| format!("#{}", hex.to_lowercase()))
}

/// The palette of a Ghostty theme file, as the store keeps a theme's `term`.
pub fn parse_palette(text: &str) -> Option<Value> {
    let mut ansi: [Option<String>; 16] = Default::default();
    let mut own = Map::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim().to_lowercase(), value.trim());
        if key == "palette" {
            let entry = value
                .split_once('=')
                .and_then(|(n, v)| Some((n.trim().parse::<usize>().ok()?, colour(v.trim())?)));
            if let Some((n, v)) = entry
                && n < 16
            {
                ansi[n] = Some(v);
            }
            continue;
        }
        if let Some(v) = colour(value) {
            own.insert(key, v.into());
        }
    }
    let ansi: Vec<String> = ansi.into_iter().collect::<Option<_>>()?;
    let get = |key: &str| own.get(key).cloned();
    let (background, foreground) = (get("background")?, get("foreground")?);
    let mut term = json!({
        "cursor": get("cursor-color").unwrap_or_else(|| foreground.clone()),
        "cursorAccent": get("cursor-text").unwrap_or_else(|| background.clone()),
        "selectionBackground": get("selection-background").unwrap_or_else(|| json!(ansi[8])),
        "background": background,
        "foreground": foreground,
        "ansi": ansi,
    });
    if let Some(v) = get("selection-foreground") {
        term["selectionForeground"] = v;
    }
    Some(term)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;

    fn palette() -> String {
        let colours: Vec<String> = (0..16)
            .map(|i| format!("palette = {i}=#0000{i:02X}"))
            .collect();
        colours.join("\n") + "\nbackground = 101010\nforeground = #eeeeee\n# a comment"
    }

    #[test]
    fn a_program_is_known_by_what_the_command_starts() {
        let known = |command: &str| Program {
            command: command.into(),
            ..Program::default()
        };
        let ghostty = known("ghostty --working-directory={path}");
        assert!(ghostty.is_started_by("/usr/bin/ghostty --initial-command=zsh"));
        assert!(!ghostty.is_started_by("kitty --directory {path}"));
        assert!(!ghostty.is_started_by(""));
        let mac = known("open -na Ghostty --args --working-directory={path}");
        assert!(mac.is_started_by("open -a Ghostty"));
        assert!(!mac.is_started_by("open -a iTerm {path}"));
    }

    #[test]
    fn unset_settings_have_their_usual_value() {
        let mut p = Prefs::new(&json!({"notifications": false}));
        assert!(!p.on("notifications") && p.on("chatByDefault") && !p.on("suspendIdle"));
        assert_eq!(p.number("suspendIdleHours", 3.0), 3.0);
        p.set("theme", json!("mocha"));
        assert_eq!(p.string("theme"), "mocha");
    }

    #[test]
    fn a_pasted_palette_makes_a_theme() {
        let term = parse_palette(&palette()).unwrap();
        assert_eq!(term["background"], "#101010");
        assert_eq!(term["cursor"], "#eeeeee");
        assert_eq!(term["selectionBackground"], "#000008");
        let theme = json!({ "label": "Mine", "term": term });
        assert!(serde_json::from_value::<Theme>(theme).is_ok());
    }

    #[test]
    fn half_a_palette_is_none() {
        let without = |what: &str| {
            let lines: Vec<_> = palette().lines().map(str::to_owned).collect();
            let kept: Vec<_> = lines.into_iter().filter(|l| !l.starts_with(what)).collect();
            parse_palette(&kept.join("\n"))
        };
        assert_eq!(without("background"), None);
        assert_eq!(without("palette = 7="), None);
        assert!(without("# a comment").is_some());
    }
}
