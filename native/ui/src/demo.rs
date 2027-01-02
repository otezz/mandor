//! The mockup's made-up sessions, for tests and for pictures to compare with it.

use rune::edit::TextEdit;
use serde_json::{Value, json};

use crate::app::{App, Approval, Dialog, PickFor, Picking, Shown, Worktree};
use crate::chat::ChatModel;
use crate::conversation::{Conversation, Location};
use crate::limits::{Limits, Window};
use crate::sessions::{
    CutOff, Group, Heading, LimitStop, Machine, Place, PullRequest, Section, Session, SessionList,
    SessionRef,
};
use crate::settings::{self, Device, Notified, Paused, Profile, Program, Programs, Remote};
use crate::start::{Earlier, Folder};
use crate::terminal::Terminal;
use crate::version::Built;

const NOW: u64 = 1_800_000_000_000;
const MINUTE: u64 = 60_000;

fn session(id: &str, group: &str, name: &str, state: &str, minutes: u64) -> Session {
    Session {
        id: id.into(),
        name: name.into(),
        cwd: format!("/home/me/code/{group}"),
        kind: "chat".into(),
        group_id: Some(group.into()),
        status: match state {
            "asks" => "idle",
            "unread" => "needs-attention",
            "asleep" => "suspended",
            other => other,
        }
        .into(),
        live: state != "asleep",
        waiting: state == "asks",
        last_active_at: Some(NOW - minutes * MINUTE),
        ..Session::default()
    }
}

fn groups(names: &[&str]) -> Vec<Group> {
    let group = |name: &&str| Group {
        id: (*name).into(),
        name: (*name).into(),
        collapsed: false,
        ..Group::default()
    };
    names.iter().map(group).collect()
}

/// The first session with its limits, tasks and MCP servers known.
pub fn servers() -> App {
    let mut app = with_limits(app(), 91.0);
    let info = &mut app.conversation_mut().expect("it is open").model.info;
    info.set_tasks(&json!([{ "description": "bun run dev" }]));
    info.set_servers(&json!([
        { "name": "browser", "status": "connected", "scope": "user", "toolCount": 24 },
        { "name": "calendar", "status": "needs-auth", "scope": "claude.ai" },
        { "name": "database", "status": "failed", "scope": "project",
          "error": "Connection refused on port 5433" },
        { "name": "design", "status": "disabled", "scope": "user" },
    ]));
    app
}

/// The open session and another one stopped at a usage limit; only the first goes on by itself.
pub fn limited() -> App {
    let mut app = app();
    for s in &mut app.sections[0].list.sessions {
        let continues = s.id == "stream";
        s.limit_stop = (continues || s.id == "keys").then_some(LimitStop {
            resets_at: NOW + 47 * MINUTE,
            continues,
        });
    }
    app
}

/// The open session and another one cut off by a restart; only the second goes on by itself.
pub fn cut_off() -> App {
    let mut app = app();
    for s in &mut app.sections[0].list.sessions {
        let continues = s.id == "keys";
        s.cut_off = (continues || s.id == "stream").then_some(CutOff { continues });
    }
    app
}

/// The same, with messages that waited when Mandor restarted.
pub fn unsent() -> App {
    let mut app = cut_off();
    let sessions = &mut app.sections[0].list.sessions;
    let open = sessions.iter_mut().find(|s| s.id == "stream").unwrap();
    (open.live, open.status) = (false, "not-running".into());
    let c = app.conversation_mut().unwrap();
    c.running = false;
    let peer = "[Mandor: message from session \"api-server\" (id a1); reply with send_message]\nThe new schema is live.";
    c.model.ended(&json!([
        { "uuid": "u1", "at": NOW - 9, "images": [],
          "text": "Also check what happens when the laptop wakes from sleep." },
        { "uuid": "u2", "at": NOW - 8, "images": [null], "text": "It looked like this." },
        { "uuid": "u3", "at": NOW - 7, "images": [], "text": peer },
    ]));
    app
}

/// How much of the usage limits is used is known, `week` percent of the weekly one.
pub fn with_limits(mut app: App, week: f64) -> App {
    let window = |percent, minutes| {
        Some(Window {
            percent,
            resets_at: Some(NOW + minutes * MINUTE),
            read_at: Some(NOW - MINUTE),
        })
    };
    app.sections[0].list.limits = Some(Limits {
        five_hour: window(51.0, 130),
        seven_day: window(week, 27 * 60),
    });
    app
}

/// The same for sessions of two claude accounts side by side. The 5-hour limit of the second one
/// was reset since anybody looked.
pub fn two_accounts() -> App {
    let mut app = with_limits(app(), 80.0);
    let other = with_limits(self::app(), 34.0).sections[0].list.limits;
    let other = other.map(|l| Limits {
        five_hour: l.five_hour.map(|w| Window {
            resets_at: Some(NOW - MINUTE),
            ..w
        }),
        seven_day: l.seven_day.map(|w| Window {
            resets_at: w.resets_at.map(|at| at + 60 * MINUTE),
            ..w
        }),
    });
    let studio = Place {
        machine: Some("studio".into()),
        profile: None,
    };
    let section = app.sections.iter_mut().find(|s| s.place == studio);
    section.expect("it is there").list.limits = other;
    let at = SessionRef {
        place: studio,
        id: "tiles".into(),
    };
    app.put_conversation(at.clone(), conversation("tiles", &stream()));
    app.split = vec![here("stream"), at];
    app
}

/// Two questions on the side, the second one just asked.
pub fn aside() -> App {
    let mut app = app();
    let answer = "Because a **half-open socket** reports nothing. The browser only notices once it \
        writes, and `EventSource` never writes.\n\n- 25 seconds is just over two heartbeats\n\
        - a shorter limit would drop slow phones";
    app.put_aside("why 25 seconds and not 10?", Some(answer));
    app.put_aside("where is the heartbeat sent from?", None);
    app
}

/// Closing a session that has a worktree.
pub fn close() -> Dialog {
    Dialog::Close {
        at: here("stream"),
        worktree: Some(Worktree {
            path: "/home/me/code/lumen/.claude/worktrees/reconnect".into(),
            branch: Some("reconnect".into()),
            dirty: false,
        }),
        remove: true,
    }
}

pub fn app() -> App {
    let mut app = App::new(None);
    app.clock_ms = Some(NOW);
    let program = |name: &str, command: &str| Program {
        name: name.into(),
        command: command.into(),
        ..Program::default()
    };
    app.programs = Programs {
        editors: vec![program("VS Code", "code"), program("Zed", "zed")],
        terminals: vec![program("Ghostty", "ghostty --working-directory={path}")],
    };
    app.sections = vec![
        Section {
            list: SessionList {
                limits: None,
                groups: groups(&["lumen", "harbor", "quill"]),
                sessions: vec![
                    session(
                        "stream",
                        "lumen",
                        "Fix flaky reconnect in the event stream",
                        "idle",
                        2,
                    ),
                    session(
                        "titles",
                        "lumen",
                        "Sidebar shows stale session titles",
                        "asks",
                        0,
                    ),
                    session(
                        "keys",
                        "lumen",
                        "Add keyboard shortcuts to the command menu",
                        "unread",
                        0,
                    ),
                    session(
                        "config",
                        "harbor",
                        "Migrate config loader to the new schema",
                        "working",
                        0,
                    ),
                    session(
                        "upload",
                        "harbor",
                        "Retry uploads after a dropped connection",
                        "unread",
                        0,
                    ),
                    session(
                        "foot",
                        "quill",
                        "Fix footnote numbering in exported pages",
                        "asleep",
                        3 * 24 * 60,
                    ),
                    session(
                        "menu",
                        "quill",
                        "Rename the export menu items",
                        "asleep",
                        7 * 60,
                    ),
                ],
            },
            ..Section::default()
        },
        Section {
            place: Place {
                machine: Some("studio".into()),
                profile: None,
            },
            heading: Some(Heading {
                name: "Studio Mac".into(),
                note: "Connected".into(),
                machine: true,
                ..Heading::default()
            }),
            list: SessionList {
                limits: None,
                groups: groups(&["tilekit"]),
                sessions: vec![
                    session(
                        "tiles",
                        "tilekit",
                        "Explain the tile cache eviction policy",
                        "asks",
                        0,
                    ),
                    session(
                        "jank",
                        "tilekit",
                        "Profile scroll jank in long transcripts",
                        "asleep",
                        5 * 60,
                    ),
                ],
            },
            left_out: false,
        },
    ];
    for (id, events) in [
        ("stream", stream()),
        ("titles", titles()),
        ("config", config()),
    ] {
        app.put_conversation(here(id), conversation(id, &events));
    }
    app.current = Some(here("stream"));
    app.own_mandor = true;
    for s in &app.sections[0].list.sessions {
        let branch = if s.id == "stream" {
            "reconnect"
        } else {
            "main"
        };
        let location = Location {
            cwd: s.cwd.clone(),
            branch: branch.into(),
        };
        app.locations.insert(here(&s.id), location);
    }
    for s in &mut app.sections[0].list.sessions {
        s.no_suspend = matches!(s.id.as_str(), "stream" | "foot");
        s.background_tasks = usize::from(s.id == "stream");
        s.pr = (s.id == "stream").then(|| PullRequest {
            pr_number: 153,
            pr_url: "https://example.com/pull/153".into(),
        });
    }
    app
}

pub fn here(id: &str) -> SessionRef {
    SessionRef {
        place: Place::default(),
        id: id.into(),
    }
}

/// One conversation repeated `times` times.
pub fn long(times: usize) -> App {
    let mut app = app();
    let events: Vec<Value> = std::iter::repeat_with(stream)
        .take(times)
        .flatten()
        .collect();
    app.put_conversation(here("stream"), conversation("stream", &events));
    app
}

/// Sessions side by side: `n` of a conversation, a question, a terminal and one at work.
pub fn split(n: usize) -> App {
    let mut app = terminal();
    let sessions = &mut app.sections[0].list.sessions;
    let mut like = |id: &str, of: &str| {
        let mut s = sessions.iter().find(|s| s.id == of).unwrap().clone();
        (s.id, s.name, s.kind) = (id.into(), "Watch the proxy".into(), "terminal".into());
        sessions.push(s);
    };
    like("proxy", "stream");
    let t = app.terminals.take(&here("stream")).unwrap();
    app.put_terminal(here("proxy"), t);
    let own = app.sections[0].list.sessions.iter_mut();
    own.filter(|s| s.id == "stream")
        .for_each(|s| s.kind = "chat".into());
    app.split = ["stream", "titles", "proxy", "config"].map(here)[..n].to_vec();
    app.open(here("stream"));
    app
}

/// A session in the terminal view, with a screen like claude's.
pub fn terminal() -> App {
    let mut app = app();
    let sessions = &mut app.sections[0].list.sessions;
    let own = sessions.iter_mut().find(|s| s.id == "stream").unwrap();
    own.kind = "terminal".into();
    app.open(here("stream"));
    let mut t = Terminal::new(app.terminal_colors());
    t.write(SCREEN.replace('\n', "\r\n").as_bytes());
    app.put_terminal(here("stream"), t);
    app
}

const SCREEN: &str = "\x1b[38;5;174m \u{2590}\u{259b}\u{2588}\u{2588}\u{2588}\u{259c}\u{258c}\x1b[0m   \x1b[1mClaude Code\x1b[0m
\x1b[38;5;174m\u{259d}\u{259c}\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{259b}\u{2598}\x1b[0m  \x1b[2m~/code/lumen\x1b[0m

\x1b[48;5;237m> Why does the stream drop after a minute?          \x1b[0m

\x1b[32m\u{25cf}\x1b[0m \x1b[1mRead\x1b[0m(src/stream.ts)
  \u{23bf}  \x1b[2mRead 84 lines\x1b[0m

\x1b[32m\u{25cf}\x1b[0m \x1b[1mUpdate\x1b[0m(src/stream.ts)
  \u{23bf}  \x1b[31m- stream.onerror = reconnect\x1b[0m
     \x1b[32m+ const alive = watchdog(stream, reconnect)\x1b[0m

\u{25cf} The proxy closes \x1b[3midle\x1b[0m connections, see \x1b[4mhttps://example.com\x1b[0m.
  \u{65e5}\u{672c}\u{8a9e} and \u{1f44d} keep to their columns \u{2502}

\x1b[2m\u{256d}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{256e}
\u{2502}\x1b[0m > add tests\x1b[7m \x1b[27m\x1b[2m
\u{2570}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{256f}\x1b[0m";

pub fn picking() -> Picking {
    let entry = |name: &str| json!({ "name": name, "path": format!("/home/me/code/{name}") });
    let entries = ["harbor", "lumen", "quill"].map(entry);
    let folder = json!({ "path": "/home/me/code", "parent": "/home/me", "entries": entries });
    let mut folder: Folder = serde_json::from_value(folder).unwrap();
    folder.typed = TextEdit::new(&folder.path);
    Picking {
        what: PickFor::Start(0),
        folder,
    }
}

/// The page a new session starts from.
pub fn new_session() -> App {
    let mut app = app();
    app.start.page = true;
    app.shown = Shown::Session;
    let earlier = |id: &str, folder: &str, name: &str, preview: &str, hours: u64| Earlier {
        id: id.into(),
        cwd: format!("/home/me/code/{folder}"),
        name: name.into(),
        preview: preview.into(),
        mtime: NOW / 1000 - hours * 3600,
    };
    let list = app.sections[0].list.clone();
    let start = &mut app.start;
    let recent = ["/home/me/code/lumen", "/home/me/code/harbor"];
    let settings = json!({ "defaultCwd": recent[0] });
    start.set_store(
        &json!({ "recentDirs": recent, "settings": settings }),
        &list,
    );
    start.set_group(list.groups.first());
    let (sidebar, paint) = (
        "The sidebar asks for each list by itself",
        "Why is the first paint slow?",
    );
    start.earlier = Some(vec![
        earlier(
            "e1",
            "lumen",
            "Load the sidebar in one request",
            sidebar,
            26,
        ),
        earlier("e2", "lumen/web", "", paint, 75),
        earlier(
            "e3",
            "lumen",
            "Write the release notes",
            "Go through the log",
            200,
        ),
        earlier(
            "e4",
            "harbor",
            "Queue the uploads",
            "Uploads fail offline",
            210,
        ),
    ]);
    app
}

/// The dialog to resume an earlier session.
pub fn resume() -> App {
    let mut app = new_session();
    app.start.page = false;
    app.dialog = Some(Dialog::Earlier);
    app
}

/// No session is open.
pub fn nothing_open() -> App {
    let mut app = app();
    app.current = None;
    app.shown = Shown::Session;
    app
}

pub fn question() -> App {
    let option =
        |label: &str, description: &str| json!({ "label": label, "description": description });
    let input = json!({ "questions": [
        {"question": "Where should the rename event go?", "options": [
            option("Every client", "Simple, and the sidebar is always right"),
            option("Only clients showing the session", "Less traffic, but lists can go stale"),
        ]},
        {"question": "Which clients should be tested?", "multiSelect": true, "options": [
            option("Desktop", ""), option("Phone", ""),
        ]},
    ]});
    asking("AskUserQuestion", &input)
}

pub fn plan() -> App {
    let plan = "\
# Send the rename

**Branch:** `send-rename` off `main`

## Context

A session that is renamed on one client keeps its old title on the others until they connect again. \
The server knows the new name, but tells nobody.

## Changes

1. Add `session.renamed` to the server's events, with the session's id and its new title
2. Update the title in the sidebar and the header when it arrives
3. Leave a title alone while the user is writing one

```rust
events.send(Event::SessionRenamed { id, title });
```

## Tests

- Two clients: a rename on one shows on the other
- A rename while the other client is away shows when it is back
- A name that is being written isn't overwritten

## Not part of this

Renaming groups, which goes another way.";
    asking("ExitPlanMode", &json!({ "plan": plan }))
}

/// The session claude asks something in.
fn asking(tool: &str, input: &Value) -> App {
    let mut app = app();
    let mut events = titles();
    events.truncate(events.len() - 2);
    events.push(ask("ask", tool, input));
    app.put_conversation(here("titles"), conversation("titles", &events));
    app.current = Some(here("titles"));
    app.shown = Shown::Session;
    app
}

fn conversation(id: &str, events: &[Value]) -> Conversation {
    let mut model = ChatModel::new("/home/me/code/demo", NOW);
    let models = json!([
        {"value": "opus", "displayName": "Opus 5.6", "description": "For complex work"},
        {"value": "sonnet", "displayName": "Sonnet 5.6", "description": "For everyday work"},
        {"value": "haiku", "displayName": "Haiku 5.5", "description": "The fastest"},
        {"value": "claude-opus-5-5", "displayName": "Opus 5.5", "description": "For complex work", "overflow": true},
        {"value": "claude-sonnet-5", "displayName": "Sonnet 5", "description": "For everyday work", "overflow": true},
    ]);
    model.load_snapshot(&json!({
        "init": {"current_permission_mode": "default", "models": models, "commands": [
            {"name": "review", "description": "Review the current changes"},
            {"name": "compact", "description": "Shorten the conversation"},
        ]},
        "events": events,
        "busy": id == "config",
    }));
    model.now_ms = NOW;
    let (used, tokens) = match id {
        "stream" => (32.0, 64_600),
        "titles" => (18.0, 36_100),
        _ => (57.0, 114_000),
    };
    let info = &mut model.info;
    info.model = "opus".into();
    info.effort = "high".into();
    info.has_ultracode = true;
    (info.context, info.tokens) = (Some(used), Some(tokens));
    Conversation::ready(model)
}

fn says(text: &str) -> Value {
    json!({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}})
}

fn thinks(text: &str) -> Value {
    json!({"type": "assistant", "message": {"content": [{"type": "thinking", "thinking": text}]}})
}

fn user(text: &str) -> Value {
    json!({"type": "mandor_user", "text": text})
}

/// A tool call that has finished.
fn did(id: &str, name: &str, input: &Value) -> [Value; 2] {
    let call = json!({"type": "tool_use", "id": id, "name": name, "input": input});
    let result = json!({"type": "tool_result", "tool_use_id": id, "content": "Done"});
    [
        json!({"type": "assistant", "message": {"content": [call]}}),
        json!({"type": "user", "message": {"content": [result]}}),
    ]
}

fn file(path: &str) -> Value {
    json!({ "file_path": path })
}

fn ask(id: &str, tool: &str, input: &Value) -> Value {
    json!({"type": "control_request", "request_id": id, "request": {
        "subtype": "can_use_tool",
        "tool_name": tool,
        "input": input,
        "description": match tool {
            "Bash" => "Claude wants to delete and rebuild the local test database.",
            _ => "",
        },
        "permission_suggestions": [{"type": "addRules"}],
    }})
}

fn stream() -> Vec<Value> {
    let mut all = vec![
        user(
            "The event stream drops after the laptop sleeps, and the sidebar stops updating until I reload. Can you find out why and fix it?",
        ),
        thinks(
            "The sidebar depends on the stream, so start where the client opens it and see what happens when nothing arrives.",
        ),
        says(
            "I'll start with how the client opens the stream and what it does when it goes quiet.",
        ),
    ];
    all.extend(did("r1", "Read", &file("src/stream.ts")));
    all.extend(did("r2", "Read", &file("src/backoff.ts")));
    all.extend(did("s1", "Grep", &json!({ "pattern": "heartbeat" })));
    all.push(says(include_str!("demo/stream.md")));
    all.extend(did(
        "e1",
        "Edit",
        &json!({
            "file_path": "src/stream.ts",
            "old_string": "stream.onerror = reconnect",
            "new_string": "const alive = watchdog(stream, reconnect)\nstream.onmessage = (e) => { alive(); handle(e) }\nstream.onerror = () => reconnect()",
        }),
    ));
    all.extend(did("b1", "Bash", &json!({ "command": "bun test stream" })));
    all.push(says("The stream now reconnects about 25 seconds after waking, and all 14 stream tests pass. I didn't change the backoff or the sidebar. Want me to fix those too?"));
    all
}

fn titles() -> Vec<Value> {
    let mut all = vec![
        user("Session titles in the sidebar don't change after I rename them on another device."),
        thinks("A rename changes the store on the other device. Check whether an event is sent."),
        says(
            "The rename is saved, but the server never announces it. I've added the missing event, and next I need to rebuild the local database to test it.",
        ),
    ];
    all.extend(did("s1", "Grep", &json!({ "pattern": "session.rename" })));
    all.extend(did("r1", "Read", &file("server/sessions.ts")));
    let lines = |n: usize| (0..n).map(|i| format!("line {i}\n")).collect::<String>();
    all.extend(did(
        "e1",
        "Edit",
        &json!({"file_path": "server/sessions.ts", "old_string": "", "new_string": lines(6)}),
    ));
    all.extend(did("r2", "Read", &file("package.json")));
    all.push(ask(
        "one",
        "Bash",
        &json!({ "command": "bun run db:reset && bun test sessions" }),
    ));
    all.push(ask("two", "Bash", &json!({ "command": "bun run lint" })));
    all
}

fn config() -> Vec<Value> {
    let mut all = vec![
        user("Move the config loader to the new schema. Keep reading old files."),
        json!({"type": "mandor_peer", "from": "api-server, Studio Mac", "text": "The new schema is merged, version 3 is live.\n\nOld files still load, but they log a warning. Please drop the warning once the loader converts them."}),
        says(
            "Good timing: the server side is merged. I'll convert old files as they're read and write them back in the new format.",
        ),
    ];
    all.extend(did("r1", "Read", &file("loader/config.rs")));
    all.extend(did("r2", "Read", &file("loader/schema.rs")));
    all.extend(did(
        "w1",
        "Write",
        &json!({"file_path": "loader/convert.rs", "content": "fn convert() {}\n"}),
    ));
    all.push(json!({"type": "assistant", "message": {"content": [
        {"type": "tool_use", "id": "b1", "name": "Bash", "input": {"command": "cargo test loader"}}]}}));
    all.push(json!({"type": "mandor_user", "queued": 1, "uuid": "u1",
        "text": "Also add a test for a config file with no version field."}));
    all
}

/// The settings page, with some things found on the computer.
pub fn settings(section: settings::Section) -> App {
    let mut app = app();
    app.built = Built {
        manifest: "version = \"0.13.0\"",
        number: Some("519"),
    };
    app.open_settings();
    let now = app.now_ms();
    let page = app.settings.as_mut().unwrap();
    page.section = section;
    page.take_remote(Some(Remote {
        enabled: true,
        port: 7420,
        bind_lan: false,
        address: String::new(),
        phone_address: Some("http://192.168.1.5:7420".into()),
        token: true,
    }));
    page.profiles = vec![Profile {
        id: "p1".into(),
        name: "Personal".into(),
    }];
    let ago = |minutes: u64| Some(now - minutes * 60_000);
    page.notified = Some(Notified {
        devices: vec![
            Device {
                id: "phone".into(),
                name: Some("Pixel 9".into()),
                service: "push.example.com".into(),
                added: ago(9 * 24 * 60),
                seen: ago(12),
                sent: ago(95),
            },
            Device {
                id: "old".into(),
                service: "push.example.com".into(),
                sent: ago(3 * 24 * 60),
                ..Device::default()
            },
        ],
        paused: vec![Paused {
            service: "push.example.com".into(),
            until: now + 150 * 60_000,
        }],
    });
    page.at_login = Some(false);
    page.on_boot = Some(true);
    page.version = "0.13.0, build 524".into();
    page.host = "desk".into();
    page.checked = [(
        "studio".into(),
        "Works: studio-mac with Mandor 0.13.0, build 524".into(),
    )]
    .into();
    app.machines = Some(vec![
        Machine {
            id: "studio".into(),
            name: "Studio Mac".into(),
            url: "https://studio.example.ts.net".into(),
        },
        Machine {
            id: "attic".into(),
            name: "Attic".into(),
            url: "http://attic:7420".into(),
        },
    ]);
    app
}

/// Another session wants to close two of them.
pub fn approval() -> App {
    let mut app = app();
    app.approvals = vec![Approval {
        machine: None,
        number: 1,
        id: 1,
        title: "Close 2 sessions?".into(),
        text: "\u{201c}Migrate config loader\u{201d} wants to close:".into(),
        items: vec![
            "Fix footnote numbering in exports".into(),
            "Rename the export menu items".into(),
        ],
        ok_label: "Close sessions".into(),
        deny_label: "Keep them".into(),
    }];
    app
}
