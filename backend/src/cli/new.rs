//! `mandor new`: a session from a script, a git hook, an editor or a shell.

use std::io::{IsTerminal, Read};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{json, Value};

use super::{ask, ask_within, find, is_older, Found};

/// So that a script can tell it from a session that was refused.
const NOT_RUNNING: u8 = 3;
/// Claude has to come up, on a busy computer too.
const STARTS_WITHIN: Duration = Duration::from_secs(60);

#[derive(Debug, Default, PartialEq)]
pub(super) struct New {
    cwd: Option<String>,
    name: Option<String>,
    group: Option<String>,
    worktree: bool,
    model: Option<String>,
    prompt: Option<String>,
    json: bool,
}

impl New {
    pub fn read(args: &[&str]) -> Result<Self, String> {
        let mut new = Self::default();
        let mut args = args.iter();
        while let Some(option) = args.next() {
            let field = match *option {
                "--worktree" => {
                    new.worktree = true;
                    continue;
                }
                "--json" => {
                    new.json = true;
                    continue;
                }
                "--cwd" => &mut new.cwd,
                "--name" => &mut new.name,
                "--group" => &mut new.group,
                "--model" => &mut new.model,
                "--prompt" => &mut new.prompt,
                other => return Err(format!("mandor new doesn't know \"{other}\"")),
            };
            let value = args.next().ok_or(format!("{option} needs a value"))?;
            *field = Some((*value).to_owned());
        }
        Ok(new)
    }

    /// For `session_create`. What isn't given is left to the group and the settings.
    fn options(&self, cwd: &Path, groups: &Value) -> Result<Value, String> {
        let cwd = cwd.to_str().ok_or("the folder's name isn't UTF-8")?;
        let mut options = json!({ "cwd": cwd });
        if let Some(group) = &self.group {
            options["groupId"] = json!(group_id(groups, group)?);
        }
        if self.worktree {
            options["worktree"] = json!(true);
        }
        for (key, value) in [
            ("name", &self.name),
            ("model", &self.model),
            ("prompt", &self.prompt),
        ] {
            if let Some(value) = value {
                options[key] = json!(value);
            }
        }
        Ok(options)
    }
}

fn group_id(groups: &Value, asked: &str) -> Result<String, String> {
    let groups = groups.as_array().map_or(&[][..], Vec::as_slice);
    let name = |g: &Value| g["name"].as_str().unwrap_or_default().to_owned();
    let is = |g: &&Value| g["id"] == asked || name(g).to_lowercase() == asked.trim().to_lowercase();
    if let Some(id) = groups.iter().find(is).and_then(|g| g["id"].as_str()) {
        return Ok(id.to_owned());
    }
    let known: Vec<_> = groups.iter().map(name).collect();
    Err(match known.is_empty() {
        true => format!("no group \"{asked}\"; there are none"),
        false => format!("no group \"{asked}\"; there are: {}", known.join(", ")),
    })
}

/// Written as the groups' folders are: whole, and without a slash at the end.
fn folder(asked: Option<&str>) -> Result<PathBuf, String> {
    let asked = asked.unwrap_or(".");
    let path = std::path::absolute(asked).map_err(|e| format!("\"{asked}\": {e}"))?;
    if path.components().any(|c| c == Component::ParentDir) {
        return path.canonicalize().map_err(|e| format!("{asked}: {e}"));
    }
    Ok(path.components().collect())
}

pub(super) fn run(mut new: New) -> ExitCode {
    match start(&mut new) {
        Ok(Some(session)) => {
            match new.json {
                true => println!("{session}"),
                false => println!("{}", session["id"].as_str().unwrap_or_default()),
            }
            ExitCode::SUCCESS
        }
        Ok(None) => {
            eprintln!("mandor: it isn't running; `mandor start` starts it");
            ExitCode::from(NOT_RUNNING)
        }
        Err(e) => {
            eprintln!("mandor: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The new session's record, or `None` while no Mandor runs.
fn start(new: &mut New) -> Result<Option<Value>, String> {
    let config = match find()? {
        Found::Own(config, _) => config,
        Found::Older(_) => return Err(is_older()),
        Found::Nothing => return Ok(None),
    };
    let cwd = folder(new.cwd.as_deref())?;
    let mut stdin = std::io::stdin();
    if new.prompt.is_none() && !stdin.is_terminal() {
        let mut prompt = String::new();
        let read = stdin.read_to_string(&mut prompt);
        read.map_err(|e| format!("the message on standard input: {e}"))?;
        new.prompt = Some(prompt);
    }
    let groups = match new.group {
        Some(_) => ask(&config, "session_list")?.unwrap_or_default()["groups"].take(),
        None => Value::Null,
    };
    let options = json!({ "options": new.options(&cwd, &groups)? });
    ask_within(&config, "session_create", &options, STARTS_WITHIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(words: &str) -> Option<String> {
        Some(words.to_owned())
    }

    #[test]
    fn reads_its_options() {
        assert_eq!(New::read(&[]), Ok(New::default()));
        let all = [
            "--cwd",
            "/code",
            "--name",
            "Fix it",
            "--group",
            "Api",
            "--worktree",
            "--model",
            "opus",
            "--prompt",
            "--json",
            "--json",
        ];
        let read = New {
            cwd: some("/code"),
            name: some("Fix it"),
            group: some("Api"),
            worktree: true,
            model: some("opus"),
            prompt: some("--json"),
            json: true,
        };
        assert_eq!(New::read(&all), Ok(read));
        for wrong in [
            &["--name"][..],
            &["--yolo"],
            &["/code"],
            &["--json", "--cwd"],
        ] {
            assert!(New::read(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn only_what_is_given_is_asked_for() {
        let options = |new: New| new.options(Path::new("/code"), &Value::Null);
        assert_eq!(options(New::default()), Ok(json!({ "cwd": "/code" })));
        let new = New {
            worktree: true,
            prompt: some("Look"),
            ..New::default()
        };
        let asked = json!({ "cwd": "/code", "worktree": true, "prompt": "Look" });
        assert_eq!(options(new), Ok(asked));
    }

    #[test]
    fn a_group_goes_by_its_name_or_id() {
        let groups = json!([{ "id": "g1", "name": "Api" }, { "id": "g2", "name": "Web" }]);
        assert_eq!(group_id(&groups, "web"), Ok("g2".into()));
        assert_eq!(group_id(&groups, "g1"), Ok("g1".into()));
        let none = group_id(&groups, "app").unwrap_err();
        assert!(none.ends_with("there are: Api, Web"), "{none}");
        assert!(group_id(&Value::Null, "app").is_err());
    }

    #[test]
    fn folders_are_written_as_the_groups_have_them() {
        let here = std::env::current_dir().unwrap();
        assert_eq!(folder(None), Ok(here.clone()));
        assert_eq!(folder(Some("src/")), Ok(here.join("src")));
        assert_eq!(folder(Some("/code/api/")), Ok("/code/api".into()));
        let up = folder(Some("src/..")).unwrap();
        assert_eq!(up, here.canonicalize().unwrap());
        assert!(folder(Some("no-such/..")).is_err());
    }
}
