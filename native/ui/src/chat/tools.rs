//! Tool calls: what each did, and a line that sums up several.

use std::collections::BTreeSet;

use serde_json::Value;

use super::diff::{Diff, Op, diff, written};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CallState {
    #[default]
    Running,
    Done,
    Failed,
    /// The turn ended before it did.
    Stopped,
}

/// How a request to use a tool was answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    Denied,
    Cancelled,
}

impl Verdict {
    pub fn word(self) -> &'static str {
        match self {
            Self::Allowed => "Allowed",
            Self::Denied => "Denied",
            Self::Cancelled => "Cancelled",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    /// The one argument worth showing on its row.
    pub arg: String,
    pub detail: Detail,
    pub state: CallState,
    /// If the user was asked.
    pub verdict: Option<Verdict>,
    pub result: String,
    /// The result is, or has, a picture to fetch with `chat_image`.
    pub image: bool,
    /// What an agent started by this call has done so far.
    pub sub: Vec<String>,
}

/// What an opened row shows of the input.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Detail {
    #[default]
    None,
    Diff(Diff),
    Text(String),
    /// Each item, and whether it is done, under way or still to come.
    Todos(Vec<(TodoState, String)>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TodoState {
    Done,
    Now,
    Later,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Read,
    Search,
    Edit,
    Run,
    Web,
    Agent,
    Plan,
    Other,
}

pub fn sort(name: &str) -> Sort {
    match name {
        "Read" | "NotebookRead" | "LS" => Sort::Read,
        "Grep" | "Glob" | "WebSearch" | "ToolSearch" => Sort::Search,
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => Sort::Edit,
        "Bash" | "BashOutput" | "KillShell" | "Monitor" => Sort::Run,
        "WebFetch" => Sort::Web,
        "Task" | "Agent" => Sort::Agent,
        "TodoWrite" | "EnterPlanMode" | "ExitPlanMode" => Sort::Plan,
        _ => Sort::Other,
    }
}

const ARGS: [&str; 10] = [
    "command",
    "file_path",
    "notebook_path",
    "path",
    "pattern",
    "url",
    "query",
    "skill",
    "description",
    "prompt",
];

pub fn arg(input: &Value, cwd: &str) -> String {
    let v = ARGS.iter().find_map(|k| input[*k].as_str()).unwrap_or("");
    let v = match v.strip_prefix(cwd).and_then(|v| v.strip_prefix('/')) {
        Some(inside) if !cwd.is_empty() => inside,
        _ => v,
    };
    v.lines().next().unwrap_or("").to_owned()
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

pub fn detail(name: &str, input: &Value) -> Detail {
    let edits = |list: &[Value]| {
        let mut all = Diff::default();
        for e in list {
            all.append(diff(s(e, "old_string"), s(e, "new_string")));
        }
        Detail::Diff(all)
    };
    match name {
        "Edit" if input["old_string"].is_string() => edits(std::slice::from_ref(input)),
        "MultiEdit" => edits(input["edits"].as_array().map_or(&[], Vec::as_slice)),
        "Write" => Detail::Diff(written(s(input, "content"))),
        // The row shows only the first line of a command.
        "Bash" => match s(input, "command") {
            c if c.trim_end().contains('\n') => Detail::Text(c.to_owned()),
            _ => Detail::None,
        },
        "Read" | "Grep" | "Glob" | "LS" => Detail::None,
        "ExitPlanMode" if input["plan"].is_string() => Detail::Text(s(input, "plan").to_owned()),
        "TodoWrite" => {
            let todos = input["todos"].as_array().into_iter().flatten();
            let todo = |t: &Value| {
                let state = match s(t, "status") {
                    "completed" => TodoState::Done,
                    "in_progress" => TodoState::Now,
                    _ => TodoState::Later,
                };
                (state, s(t, "content").to_owned())
            };
            Detail::Todos(todos.map(todo).collect())
        }
        _ => {
            let fields = input.as_object().map_or(0, serde_json::Map::len);
            if fields == 0 || (fields == 1 && ARGS.iter().any(|k| input[*k].is_string())) {
                Detail::None
            } else {
                Detail::Text(serde_json::to_string_pretty(input).unwrap_or_default())
            }
        }
    }
}

/// `mcp__tracker__search_issues` as "tracker: search issues".
pub fn tool_label(name: &str) -> String {
    match name.strip_prefix("mcp__").and_then(|n| n.split_once("__")) {
        Some((server, tool)) => {
            format!("{}: {}", server.replace('_', " "), tool.replace('_', " "))
        }
        None if name == "Grep" || name == "Glob" => "Search".into(),
        None => name.to_owned(),
    }
}

impl Call {
    pub fn new(id: &str, name: &str, input: &Value, cwd: &str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            arg: arg(input, cwd),
            detail: detail(name, input),
            ..Self::default()
        }
    }

    /// Added and removed lines, for a file change.
    pub fn changes(&self) -> Option<(usize, usize)> {
        match &self.detail {
            Detail::Diff(d) => Some((d.count(Op::Add), d.count(Op::Del))),
            _ => None,
        }
    }

    pub fn opens(&self) -> bool {
        self.detail != Detail::None
            || !self.result.trim().is_empty()
            || !self.sub.is_empty()
            || self.image
    }

    /// What it is doing, while it does.
    pub fn activity(&self) -> String {
        let verb = match sort(&self.name) {
            Sort::Read => "Reading",
            Sort::Search => "Searching",
            Sort::Edit => "Editing",
            Sort::Run => "Running",
            Sort::Web => "Opening",
            Sort::Agent => "Agent:",
            Sort::Plan => return "Planning".into(),
            Sort::Other => return format!("Using {}", tool_label(&self.name)),
        };
        format!("{verb} {}", self.arg).trim_end().to_owned()
    }
}

fn times(n: usize) -> String {
    match n {
        1 => "once".into(),
        2 => "twice".into(),
        n => format!("{n} times"),
    }
}

/// "Explored 2 files, searched once, edited 1".
pub fn summary<'a>(calls: impl Iterator<Item = &'a Call> + Clone) -> String {
    let of = |want: Sort| calls.clone().filter(move |c| sort(&c.name) == want);
    let files = |want| of(want).map(|c| &c.arg).collect::<BTreeSet<_>>().len();
    let mut parts: Vec<String> = Vec::new();
    let mut last_noun = "";
    let mut count = |parts: &mut Vec<String>, verb: &str, n: usize, one: &'static str| {
        if n == 0 {
            return;
        }
        let many = if n == 1 { "" } else { "s" };
        parts.push(if one == last_noun {
            format!("{verb} {n}")
        } else {
            format!("{verb} {n} {one}{many}")
        });
        last_noun = one;
    };
    count(&mut parts, "explored", files(Sort::Read), "file");
    let searches = of(Sort::Search).count();
    if searches > 0 {
        parts.push(format!("searched {}", times(searches)));
    }
    count(&mut parts, "edited", files(Sort::Edit), "file");
    count(&mut parts, "ran", of(Sort::Run).count(), "command");
    count(&mut parts, "opened", of(Sort::Web).count(), "page");
    count(&mut parts, "ran", of(Sort::Agent).count(), "agent");
    if of(Sort::Plan).next().is_some() {
        parts.push("updated the plan".into());
    }
    let others: BTreeSet<_> = of(Sort::Other).map(|c| tool_label(&c.name)).collect();
    match others.len() {
        0 => {}
        1 => parts.push(format!("used {}", others.first().unwrap())),
        n => parts.push(format!("used {n} other tools")),
    }
    let denied = |c: &&Call| c.verdict == Some(Verdict::Denied);
    let refused = calls.clone().filter(denied).count();
    if refused > 0 {
        parts.push(format!("{refused} denied"));
    }
    let failed = calls.filter(|c| c.state == CallState::Failed && !denied(c));
    let failed = failed.count();
    if failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    let line = parts.join(", ");
    let mut chars = line.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(name: &str, input: Value) -> Call {
        Call::new("id", name, &input, "/w")
    }

    fn sum(calls: &[Call]) -> String {
        summary(calls.iter())
    }

    #[test]
    fn summaries_count_files_once_and_drop_a_repeated_noun() {
        let read = |p: &str| call("Read", json!({ "file_path": p }));
        let edit = |p: &str| {
            call(
                "Edit",
                json!({ "file_path": p, "old_string": "a", "new_string": "b" }),
            )
        };
        let bash = call("Bash", json!({ "command": "bun test" }));
        let grep = call("Grep", json!({ "pattern": "x" }));
        assert_eq!(
            sum(&[read("a"), read("b"), grep.clone()]),
            "Explored 2 files, searched once"
        );
        assert_eq!(
            sum(&[read("a"), read("a"), read("b"), edit("a")]),
            "Explored 2 files, edited 1"
        );
        assert_eq!(
            sum(&[edit("a"), bash.clone()]),
            "Edited 1 file, ran 1 command"
        );
        assert_eq!(
            sum(&[bash.clone(), bash.clone(), grep.clone(), grep]),
            "Searched twice, ran 2 commands"
        );
        let failed = Call {
            state: CallState::Failed,
            ..bash
        };
        assert_eq!(
            sum(std::slice::from_ref(&failed)),
            "Ran 1 command, 1 failed"
        );
        let denied = Call {
            verdict: Some(Verdict::Denied),
            ..failed.clone()
        };
        assert_eq!(sum(&[failed, denied]), "Ran 2 commands, 1 denied, 1 failed");
        let mcp = call("mcp__issue_tracker__get_issue", json!({}));
        assert_eq!(sum(&[mcp.clone(), mcp]), "Used issue tracker: get issue");
    }

    #[test]
    fn arguments_are_short_and_relative_to_the_folder() {
        assert_eq!(
            arg(&json!({ "file_path": "/w/src/a.rs" }), "/w"),
            "src/a.rs"
        );
        assert_eq!(arg(&json!({ "file_path": "/web/a.rs" }), "/w"), "/web/a.rs");
        assert_eq!(arg(&json!({ "file_path": "/a.rs" }), ""), "/a.rs");
        assert_eq!(arg(&json!({ "command": "ls\npwd" }), ""), "ls");
    }

    #[test]
    fn details_leave_out_what_the_row_already_says() {
        assert_eq!(
            call("Bash", json!({ "command": "ls" })).detail,
            Detail::None
        );
        assert!(matches!(
            call("Bash", json!({ "command": "ls\npwd" })).detail,
            Detail::Text(_)
        ));
        assert_eq!(
            call("Skill", json!({ "skill": "run" })).detail,
            Detail::None
        );
        let edit = call(
            "Edit",
            json!({ "file_path": "a", "old_string": "x\ny", "new_string": "x\nz\nw" }),
        );
        assert_eq!(edit.changes(), Some((2, 1)));
    }
}
