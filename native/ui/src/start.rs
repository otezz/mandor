//! What the new session page knows: where the session starts and how, and the earlier ones
//! that can be continued there. Nothing here knows about the toolkit, but for the text fields.

use rune::edit::TextEdit;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::sessions::{Group, Place, SessionList};

/// `""` is claude's own default.
pub const MODELS: [(&str, &str); 5] = [
    ("", "Default model"),
    ("fable", "Fable"),
    ("opus", "Opus"),
    ("sonnet", "Sonnet"),
    ("haiku", "Haiku"),
];

/// A session that isn't in the list, from its transcript.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Earlier {
    pub id: String,
    pub cwd: String,
    pub name: String,
    pub preview: String,
    /// In seconds since 1970.
    pub mtime: u64,
}

impl Earlier {
    pub fn title(&self) -> &str {
        match self.name.as_str() {
            "" if self.preview.is_empty() => &self.cwd,
            "" => &self.preview,
            name => name,
        }
    }

    fn matches(&self, query: &str) -> bool {
        [&self.name, &self.preview, &self.cwd]
            .iter()
            .any(|t| t.to_lowercase().contains(query))
    }
}

/// A folder being looked through to pick one.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Folder {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<FolderEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct FolderEntry {
    pub name: String,
    pub path: String,
}

#[derive(Default)]
pub struct Start {
    pub place: Place,
    pub cwd: String,
    pub group: Option<String>,
    pub model: String,
    pub worktree: bool,
    pub remote: bool,
    pub yolo: bool,
    pub incognito: bool,
    pub name: TextEdit,
    /// Folders used before, the last one first.
    pub recent: Vec<String>,
    /// `None` while they are being read.
    pub earlier: Option<Vec<Earlier>>,
    pub query: TextEdit,
    pub folder: Option<Folder>,
    pub starting: bool,
    pub trouble: String,
    default_model: String,
    /// Counts the times the page was set up, so late answers to an earlier one are recognised.
    pub visit: u64,
}

fn inside(cwd: &str, dir: &str) -> bool {
    let rest = cwd.strip_prefix(dir.trim_end_matches('/'));
    !dir.is_empty() && rest.is_some_and(|r| r.is_empty() || r.starts_with('/'))
}

impl Start {
    /// A fresh page for `place`, which can be about one of its groups.
    pub fn new(place: Place, group: Option<&Group>, visit: u64) -> Self {
        let mut start = Self {
            place,
            visit,
            ..Self::default()
        };
        if let Some(g) = group {
            start.cwd = g.dir.clone().unwrap_or_default();
            start.set_group(Some(g));
        }
        start
    }

    /// What was saved there: folders used before, and how sessions start by default.
    pub fn set_store(&mut self, store: &Value, list: &SessionList) {
        let settings = &store["settings"];
        let recent = store["recentDirs"].as_array().into_iter().flatten();
        self.recent = recent
            .filter_map(|d| d.as_str().map(str::to_owned))
            .collect();
        self.remote = settings["remoteByDefault"] == true;
        settings["defaultModel"]
            .as_str()
            .unwrap_or_default()
            .clone_into(&mut self.default_model);
        self.set_group(self.group_in(list).cloned().as_ref());
        if self.cwd.is_empty() {
            let default = settings["defaultCwd"].as_str().filter(|d| !d.is_empty());
            let first = default.or(self.recent.first().map(String::as_str));
            let cwd = first.unwrap_or_default().to_owned();
            self.set_cwd(cwd, list);
        }
    }

    pub fn group_in<'a>(&self, list: &'a SessionList) -> Option<&'a Group> {
        let id = self.group.as_ref()?;
        list.groups.iter().find(|g| g.id == *id)
    }

    pub fn set_group(&mut self, group: Option<&Group>) {
        self.group = group.map(|g| g.id.clone());
        self.worktree = group.is_some_and(|g| g.worktree);
        // A group can ask for claude's own default over the default setting.
        let own = group.and_then(|g| g.model.clone());
        self.model = own.unwrap_or_else(|| self.default_model.clone());
    }

    /// The folder's group comes with it, unless one was chosen.
    pub fn set_cwd(&mut self, cwd: String, list: &SessionList) {
        self.cwd = cwd;
        if self.group.is_none() {
            let own = |g: &&Group| g.dir.as_ref().is_some_and(|d| inside(&self.cwd, d));
            if let Some(group) = list.groups.iter().find(own) {
                self.set_group(Some(group));
            }
        }
    }

    pub fn model_label(&self) -> &str {
        let known = MODELS.iter().find(|(v, _)| *v == self.model);
        known.map_or(&self.model, |(_, label)| label)
    }

    /// The earlier sessions to show: those of the folder, or whatever the search finds
    /// anywhere.
    pub fn found(&self) -> Vec<&Earlier> {
        let query = self.query.text.trim().to_lowercase();
        let all = self.earlier.iter().flatten();
        let shown = all.filter(|e| match query.as_str() {
            "" => self.cwd.is_empty() || inside(&e.cwd, &self.cwd),
            query => e.matches(query),
        });
        shown.collect()
    }

    /// What `session_create` takes to start with `prompt`.
    pub fn options(&self, prompt: &str) -> Value {
        let folder = self.cwd.rsplit('/').find(|p| !p.is_empty()).unwrap_or("");
        let name = match self.name.text.trim() {
            "" => folder,
            name => name,
        };
        let mut options = json!({
            "cwd": self.cwd,
            "name": name,
            "model": self.model,
            "worktree": self.worktree,
            "remoteControl": self.remote,
            "yolo": self.yolo,
        });
        // An empty one asks for no group, whatever the folder is in.
        options["groupId"] = json!(self.group.as_deref().unwrap_or(""));
        if self.incognito {
            // An older Mandor refuses it, where it wouldn't mind an option it doesn't know.
            options["kind"] = json!("incognito");
        }
        if !prompt.is_empty() {
            options["prompt"] = json!(prompt);
        }
        options
    }

    /// What `session_create` takes to continue an earlier session.
    pub fn resume_options(&self, earlier: &Earlier) -> Value {
        let mut options = json!({
            "cwd": earlier.cwd,
            "resume": earlier.id,
            "remoteControl": self.remote,
        });
        if !earlier.name.is_empty() {
            options["name"] = json!(earlier.name);
        }
        options
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> SessionList {
        let group = |id: &str, dir: &str, model: Option<&str>| Group {
            id: id.into(),
            name: id.into(),
            dir: Some(dir.into()),
            model: model.map(str::to_owned),
            worktree: id == "lumen",
            ..Group::default()
        };
        SessionList {
            groups: vec![
                group("lumen", "/code/lumen", Some("opus")),
                group("quill", "/code/quill", None),
                group("own", "/code/own", Some("")),
            ],
            sessions: Vec::new(),
        }
    }

    fn store() -> Value {
        json!({
            "recentDirs": ["/code/lumen/web", "/tmp"],
            "settings": {"defaultModel": "sonnet", "remoteByDefault": true},
        })
    }

    #[test]
    fn starts_in_the_last_folder_with_its_groups_ways() {
        let mut s = Start::default();
        s.set_store(&store(), &list());
        assert_eq!(s.cwd, "/code/lumen/web");
        assert_eq!(
            (s.group.as_deref(), s.model.as_str()),
            (Some("lumen"), "opus")
        );
        assert!(s.worktree && s.remote);
        s.set_group(None);
        assert_eq!((s.model.as_str(), s.worktree), ("sonnet", false));
        s.set_cwd("/code/lumenous".into(), &list());
        assert_eq!(s.group, None);
    }

    #[test]
    fn a_group_can_want_claudes_own_default() {
        let mut s = Start::new(Place::default(), list().groups.get(2), 0);
        assert_eq!(s.cwd, "/code/own");
        s.set_store(&store(), &list());
        assert_eq!((s.cwd.as_str(), s.model.as_str()), ("/code/own", ""));
        assert_eq!(s.model_label(), "Default model");
    }

    #[test]
    fn earlier_sessions_are_the_folders_until_searched() {
        let earlier = |id: &str, cwd: &str, name: &str| Earlier {
            id: id.into(),
            cwd: cwd.into(),
            name: name.into(),
            ..Earlier::default()
        };
        let mut s = Start::new(Place::default(), None, 0);
        s.earlier = Some(vec![
            earlier("a", "/code/lumen", "Fix it"),
            earlier("b", "/code/lumen/web", ""),
            earlier("c", "/code/quill", "Fix that"),
        ]);
        let ids = |s: &Start| s.found().iter().map(|e| e.id.clone()).collect::<String>();
        assert_eq!(ids(&s), "abc");
        s.cwd = "/code/lumen".into();
        assert_eq!(ids(&s), "ab");
        s.query = TextEdit::new("fix");
        assert_eq!(ids(&s), "ac");
    }

    #[test]
    fn options_name_the_session_after_its_folder() {
        let mut s = Start {
            cwd: "/code/lumen/".into(),
            ..Start::default()
        };
        assert_eq!(s.options("hi")["name"], "lumen");
        assert_eq!(s.options("hi")["prompt"], "hi");
        assert!(s.options("").get("prompt").is_none());
        s.name = TextEdit::new(" Mine ");
        assert_eq!(s.options("")["name"], "Mine");
        assert_eq!(s.options("")["groupId"], "");
        assert!(s.options("").get("kind").is_none());
        s.incognito = true;
        assert_eq!(s.options("")["kind"], "incognito");
    }
}
