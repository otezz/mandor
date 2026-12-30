//! What claude says about a session besides the conversation: its models, commands, mode,
//! usage, background tasks and MCP servers.

use std::sync::LazyLock;

use serde_json::Value;

pub const MODES: [(&str, &str); 4] = [
    ("default", "Ask"),
    ("acceptEdits", "Accept edits"),
    ("plan", "Plan"),
    ("auto", "Auto"),
];
/// How a session runs that was started to skip permission requests: not a choice in the menu.
const SKIPS: (&str, &str) = ("bypassPermissions", "Skip requests");
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Model {
    pub value: String,
    pub label: String,
    pub description: String,
    /// An older one, not among those claude shows first.
    pub older: bool,
    resolved: String,
    efforts: Vec<String>,
    no_effort: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Command {
    pub name: String,
    pub hint: String,
    pub description: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Server {
    pub name: String,
    pub status: String,
    pub scope: String,
    pub error: String,
    pub tools: u64,
}

/// Commands the window answers itself, whether or not claude lists them.
static OWN: LazyLock<[Command; 4]> = LazyLock::new(|| {
    let own = |name: &str, description: &str| Command {
        name: name.into(),
        description: description.into(),
        ..Command::default()
    };
    [
        Command {
            hint: "<folder>".into(),
            ..own("add-dir", "Let Claude work in another folder too")
        },
        own(
            "btw",
            "Ask something on the side, without adding it to the conversation",
        ),
        own("mcp", "Manage the MCP servers"),
        own("usage", "What is used of the context and the limits"),
    ]
});

/// How much of a limit is used, and when it starts again (seconds since 1970).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Window {
    pub used: f64,
    pub resets_at: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct Info {
    pub mode: String,
    pub model: String,
    pub effort: String,
    /// Whether claude spreads big tasks over many agents, and whether this session can.
    pub ultracode: bool,
    pub has_ultracode: bool,
    pub models: Vec<Model>,
    pub commands: Vec<Command>,
    pub servers: Vec<Server>,
    pub servers_known: bool,
    pub tasks: Vec<String>,
    /// Of the context, from 0 to 100.
    pub context: Option<f64>,
    pub tokens: Option<u64>,
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_owned()
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

fn capital(word: &str) -> String {
    let mut chars = word.chars();
    let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
    first.unwrap_or_default() + chars.as_str()
}

pub fn effort_label(effort: &str) -> String {
    match effort {
        "xhigh" => "Extra high".into(),
        other => capital(other),
    }
}

/// `claude-opus-5-6` as "Opus 5.6", for a model the session hasn't described.
fn model_id_label(id: &str) -> String {
    let id = id.strip_prefix("claude-").unwrap_or(id);
    let id = id.split('[').next().unwrap_or(id);
    let mut parts = id.split('-');
    let name = capital(parts.next().unwrap_or(""));
    // A date can follow the version.
    let version: Vec<_> = parts
        .take_while(|p| p.len() < 4 && p.chars().all(|c| c.is_ascii_digit()))
        .collect();
    format!("{name} {}", version.join("."))
        .trim_end()
        .to_owned()
}

/// With its version, which some sessions leave out ("Opus").
fn model_name(m: &Value) -> String {
    let (value, name, resolved) = (s(&m["value"]), s(&m["displayName"]), s(&m["resolvedModel"]));
    let versioned = name.contains(|c: char| c.is_ascii_digit());
    match value.as_str() {
        "default" if !name.is_empty() => name,
        _ if versioned => name,
        _ if resolved.starts_with("claude-") => model_id_label(&resolved),
        _ if name.is_empty() => value,
        _ => name,
    }
}

impl Info {
    /// The reply to claude's initialize request, also the snapshot's `init`.
    pub fn init(&mut self, init: &Value) {
        if init["commands"].is_array() {
            let command = |c: &Value| Command {
                name: s(&c["name"]),
                hint: s(&c["argumentHint"]),
                description: s(&c["description"]),
            };
            self.commands = list(&init["commands"]).map(command).collect();
        }
        if let Some(mode) = init["current_permission_mode"].as_str() {
            mode.clone_into(&mut self.mode);
        }
        if init["models"].is_array() {
            let model = |m: &Value| Model {
                value: s(&m["value"]),
                label: model_name(m),
                older: m["overflow"] == true,
                description: s(&m["description"]),
                resolved: s(&m["resolvedModel"]),
                efforts: list(&m["supportedEffortLevels"]).map(s).collect(),
                no_effort: m["supportsEffort"] == false,
            };
            self.models = list(&init["models"]).map(model).collect();
        }
    }

    /// A turn's `system/init` event: less, and possibly newer.
    pub fn turn(&mut self, ev: &Value) {
        if let Some(model) = ev["model"].as_str() {
            self.set_model(model);
        }
        if let Some(mode) = ev["permissionMode"].as_str() {
            mode.clone_into(&mut self.mode);
        }
        if self.commands.is_empty() {
            let command = |c: &Value| Command {
                name: s(c),
                ..Command::default()
            };
            self.commands = list(&ev["slash_commands"]).map(command).collect();
        }
        for server in list(&ev["mcp_servers"]) {
            let (name, status) = (s(&server["name"]), s(&server["status"]));
            match self.servers.iter_mut().find(|x| x.name == name) {
                Some(known) => known.status = status,
                None if name.is_empty() => {}
                None => self.servers.push(Server {
                    name,
                    status,
                    ..Server::default()
                }),
            }
        }
    }

    pub fn set_servers(&mut self, servers: &Value) {
        self.servers_known = true;
        let server = |v: &Value| Server {
            name: s(&v["name"]),
            status: s(&v["status"]),
            scope: s(&v["scope"]),
            error: s(&v["error"]),
            tools: v["toolCount"].as_u64().unwrap_or(0),
        };
        self.servers = list(servers)
            .map(server)
            .filter(|s| !s.name.is_empty())
            .collect();
        self.servers.sort_by(|a, b| a.name.cmp(&b.name));
    }

    /// claude names the model it resolved, which several choices can share: the current one
    /// stays when it is among them.
    pub fn set_model(&mut self, id: &str) {
        let is = |m: &&Model| m.value == id || m.resolved == id;
        if self.model == id || self.models.iter().filter(is).any(|m| m.value == self.model) {
            return;
        }
        let exact = self.models.iter().find(|m| m.value == id);
        let named = |m: &&Model| m.resolved == id && m.value != "default";
        let found = exact.or_else(|| self.models.iter().find(named));
        self.model = found.map_or(id, |m| &m.value).to_owned();
    }

    fn current(&self) -> Option<&Model> {
        self.models.iter().find(|m| m.value == self.model)
    }

    pub fn mode_label(&self) -> &str {
        if self.mode.is_empty() {
            return MODES[0].1;
        }
        let known = MODES.iter().chain([&SKIPS]).find(|(v, _)| *v == self.mode);
        known.map_or(&self.mode, |(_, label)| label)
    }

    /// What else is worth knowing beside the model, without what is as usual.
    pub fn choices_label(&self) -> String {
        let effort = match self.effort.as_str() {
            _ if self.efforts().is_empty() => String::new(),
            effort => effort_label(effort),
        };
        let mode = Some(self.mode_label()).filter(|m| *m != MODES[0].1);
        let ultracode = self.ultracode.then_some("Ultracode");
        let all = [Some(effort.as_str()), ultracode, mode];
        let all: Vec<_> = all
            .into_iter()
            .flatten()
            .filter(|w| !w.is_empty())
            .collect();
        all.join(" · ")
    }

    /// The model in a word or two, or nothing when it isn't known.
    pub fn model_label(&self) -> String {
        match self.current() {
            // "Default" says less than the model behind it.
            Some(m) if m.value == "default" => {
                let same = |o: &&Model| o.value != m.value && o.resolved == m.resolved;
                let named = self.models.iter().find(same);
                named.map_or_else(|| m.label.clone(), |o| o.label.clone())
            }
            Some(m) => m.label.clone(),
            None => model_id_label(&self.model),
        }
    }

    pub fn efforts(&self) -> Vec<(String, String)> {
        let label = |v: &str| (v.to_owned(), effort_label(v));
        match self.current() {
            Some(m) if m.no_effort => Vec::new(),
            Some(m) if !m.efforts.is_empty() => m.efforts.iter().map(|v| label(v)).collect(),
            _ => EFFORTS.map(label).into(),
        }
    }

    pub fn set_limits(&mut self, windows: &Value) {
        let window = |v: &Value| {
            Some(Window {
                used: v["utilization"].as_f64()? * 100.0,
                resets_at: v["resetsAt"].as_u64(),
            })
        };
        self.five_hour = window(&windows["five_hour"]).or(self.five_hour);
        self.seven_day = window(&windows["seven_day"]).or(self.seven_day);
    }

    /// Watchers and the like aren't activity.
    pub fn set_tasks(&mut self, tasks: &Value) {
        let shown = list(tasks).filter(|t| t["ambient"] != true);
        let name = |t: &Value| match s(&t["description"]) {
            d if d.is_empty() => s(&t["task_type"]),
            d => d,
        };
        self.tasks = shown.map(name).collect();
    }

    /// Commands matching what is typed after a slash, the best first.
    pub fn matching_commands(&self, typed: &str) -> Vec<&Command> {
        let q = typed.to_lowercase();
        let rank = |name: &str| {
            let name = name.to_lowercase();
            match name.find(&q) {
                Some(0) => return Some(0),
                Some(at) => {
                    let word = name[..at].ends_with(['-', '_', ':', '/', ' ']);
                    return Some(if word { 1 } else { 2 });
                }
                None => {}
            }
            starts_words(&q, &name).then_some(3)
        };
        let ranked = self
            .commands
            .iter()
            .chain(
                OWN.iter()
                    .filter(|own| self.commands.iter().all(|c| c.name != own.name)),
            )
            .filter_map(|c| Some((rank(&c.name)?, c)));
        let mut found: Vec<_> = ranked.collect();
        found.sort_by_key(|(rank, _)| *rank);
        found.into_iter().map(|(_, c)| c).collect()
    }
}

/// Whether `typed` is made of the beginnings of words of `name`, in order: "cr" or "corev" for
/// "code-review".
fn starts_words(typed: &str, name: &str) -> bool {
    if typed.is_empty() {
        return true;
    }
    let mut left = name;
    loop {
        let (word, rest) = left
            .split_once(['-', '_', ':', '/', ' '])
            .unwrap_or((left, ""));
        let both = typed.chars().zip(word.chars());
        let shared = both.take_while(|(a, b)| a == b).map(|(a, _)| a);
        let mut upto = 0;
        for c in shared {
            upto += c.len_utf8();
            if starts_words(&typed[upto..], rest) {
                return true;
            }
        }
        if rest.is_empty() {
            return false;
        }
        left = rest;
    }
}

/// What is typed of a command at the caret, and where its slash is. A command can be named in
/// the middle of a message; "/etc/hosts" stops being one at its second slash.
pub fn slash_word(text: &str, caret: usize) -> Option<(usize, &str)> {
    let (before, after) = text.split_at_checked(caret)?;
    if after.starts_with(|c: char| !c.is_whitespace()) {
        return None;
    }
    let slash = before.rfind('/')?;
    let typed = &before[slash + 1..];
    let starts = before[..slash]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace);
    (starts && !typed.contains(char::is_whitespace)).then_some((slash, typed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn info() -> Info {
        let mut info = Info::default();
        info.init(&json!({
            "current_permission_mode": "plan",
            "commands": [{"name": "review"}, {"name": "code-review"}, {"name": "clear"}, {"name": "preview"}],
            "models": [
                {"value": "default", "displayName": "Default", "resolvedModel": "claude-opus-5-6"},
                {"value": "opus", "displayName": "Opus 5.6", "resolvedModel": "claude-opus-5-6",
                 "supportedEffortLevels": ["low", "xhigh"]},
                {"value": "haiku", "displayName": "Haiku 5.5", "resolvedModel": "claude-haiku-5-5", "supportsEffort": false},
            ],
        }));
        info
    }

    #[test]
    fn a_model_is_named_with_its_version() {
        let name = |name: &str, resolved: &str| {
            let model = json!({"value": "opus", "displayName": name, "resolvedModel": resolved});
            let mut i = Info::default();
            i.init(&json!({"models": [model]}));
            i.set_model("claude-opus-5-6");
            i.model_label()
        };
        assert_eq!(name("Opus", "claude-opus-5-6"), "Opus 5.6");
        assert_eq!(name("Opus 5.6", "claude-opus-5-6"), "Opus 5.6");
        assert_eq!(name("Opus", ""), "Opus 5.6", "from what the session runs");
        assert_eq!(name("Own model", "my-own"), "Opus 5.6");
    }

    #[test]
    fn a_mode_that_is_no_choice_is_not_called_ask() {
        let mut i = Info::default();
        assert_eq!(i.mode_label(), "Ask");
        i.turn(&json!({"permissionMode": "bypassPermissions"}));
        assert_eq!(i.mode_label(), "Skip requests");
        i.turn(&json!({"permissionMode": "dontAsk"}));
        assert_eq!(i.mode_label(), "dontAsk");
    }

    #[test]
    fn a_resolved_model_keeps_the_choice_that_leads_to_it() {
        let mut i = info();
        i.model = "default".into();
        i.set_model("claude-opus-5-6");
        assert_eq!(
            (i.model.as_str(), i.model_label().as_str()),
            ("default", "Opus 5.6")
        );
        i.set_model("claude-haiku-5-5");
        assert_eq!(i.model, "haiku");
        assert!(i.efforts().is_empty());
        i.set_model("claude-opus-5-6");
        assert_eq!(i.model, "opus");
        assert_eq!(i.efforts()[1], ("xhigh".into(), "Extra high".into()));
        i.set_model("claude-sonnet-5-6-20261101");
        assert_eq!(i.model_label(), "Sonnet 5.6");
        assert_eq!(i.mode_label(), "Plan");
    }

    #[test]
    fn a_slash_word_is_found_at_the_caret() {
        assert_eq!(slash_word("/rev", 4), Some((0, "rev")));
        assert_eq!(slash_word("use /rev now", 8), Some((4, "rev")));
        assert_eq!(slash_word("/", 1), Some((0, "")));
        for (text, caret) in [
            ("/review", 3),
            ("/etc/hosts", 10),
            ("/rev ", 5),
            ("a/b", 3),
            ("", 0),
        ] {
            assert_eq!(slash_word(text, caret), None, "{text}");
        }
    }

    #[test]
    fn commands_rank_by_where_they_match() {
        let i = info();
        let names = |q: &str| {
            i.matching_commands(q)
                .iter()
                .map(|c| c.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names("rev"), ["review", "code-review", "preview"]);
        assert_eq!(names("cr"), ["code-review"]);
        assert_eq!(names("corev"), ["code-review"]);
        assert!(names("cw").is_empty(), "letters from anywhere are no match");
        assert_eq!(names("").len(), 4 + OWN.len());
        assert_eq!(names("mcp"), ["mcp"]);
        assert!(names("zzz").is_empty());
    }

    #[test]
    fn a_turn_updates_servers_without_forgetting_what_was_known() {
        let mut i = info();
        i.set_servers(&json!([{"name": "b", "status": "failed", "error": "no"}, {"name": "a", "status": "connected", "toolCount": 3}]));
        i.turn(&json!({"mcp_servers": [{"name": "b", "status": "connected"}, {"name": "c", "status": "pending"}]}));
        let got: Vec<_> = i
            .servers
            .iter()
            .map(|s| (s.name.as_str(), s.status.as_str()))
            .collect();
        assert_eq!(
            got,
            [("a", "connected"), ("b", "connected"), ("c", "pending")]
        );
        assert_eq!(i.servers[0].tools, 3);
    }

    #[test]
    fn limits_keep_the_window_an_event_leaves_out() {
        let mut i = info();
        i.set_limits(&json!({"five_hour": {"utilization": 0.25, "resetsAt": 5}}));
        i.set_limits(&json!({"seven_day": {"utilization": 0.5}}));
        assert_eq!(
            i.five_hour,
            Some(Window {
                used: 25.0,
                resets_at: Some(5)
            })
        );
        assert_eq!(i.seven_day.unwrap().used, 50.0);
    }
}
