//! The mockup's made-up sessions, for tests and for pictures to compare with it.

use crate::app::App;
use crate::sessions::{Group, Heading, Place, Section, Session, SessionList, SessionRef};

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
    }
}

fn groups(names: &[&str]) -> Vec<Group> {
    let group = |name: &&str| Group {
        id: (*name).into(),
        name: (*name).into(),
        collapsed: false,
    };
    names.iter().map(group).collect()
}

pub fn app() -> App {
    let mut app = App::new(None);
    app.clock_ms = Some(NOW);
    app.sections = vec![
        Section {
            list: SessionList {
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
        },
    ];
    app.current = Some(SessionRef {
        place: Place::default(),
        id: "stream".into(),
    });
    app
}
