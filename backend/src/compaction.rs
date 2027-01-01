//! A compaction that a chat session asked for itself, with the `compact_session` tool. claude would
//! hold a `/compact` sent during a turn until its end, but take in a message sent behind it before
//! that. So Mandor keeps both, and sends each once claude is idle: see `due`.

use serde_json::Value;

/// Begins what goes to claude in the session's own name. The chat view knows it by these words.
const MARK: &str = "[Mandor: message from this session itself, not from the user";

enum Stage {
    Asked {
        command: String,
        /// The turn that asked has ended, or another one since.
        turn_ended: bool,
    },
    Running {
        /// The id of the `/compact` message.
        uuid: String,
        /// Set once claude tells how it went: what went wrong, if anything.
        told: Option<Result<(), String>>,
    },
    Ended(Result<(), String>),
}

struct Request {
    stage: Stage,
    next: Option<String>,
    /// What the notification of the turn that asked would have said.
    said: Option<String>,
}

#[derive(Default)]
pub struct Compaction {
    request: Option<Request>,
    /// Nothing has happened since the last one.
    just_done: bool,
}

/// On one line, so that it can't end what it is put in.
fn one_line(text: &str) -> String {
    let plain = text.replace(char::is_control, " ");
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn command(keep: &str) -> String {
    format!("/compact {MARK}] {}", one_line(keep))
        .trim_end()
        .to_owned()
}

fn next_message(next: &str, how: &Result<(), String>) -> String {
    let about = match how {
        Ok(()) => "written before its conversation was compacted".to_owned(),
        Err(e) => format!(
            "written before it asked to be compacted, which failed, so nothing was shortened: {}",
            one_line(e)
        ),
    };
    format!("{MARK}, {about}]\n{next}")
}

impl Compaction {
    /// Asked for by the session. Asking again before it runs replaces what was asked.
    pub fn ask(&mut self, keep: &str, next: &str, busy: bool) -> Result<(), String> {
        let asked = |r: &Request| matches!(r.stage, Stage::Asked { .. });
        if !self.request.as_ref().is_none_or(asked) {
            return Err("your conversation is being compacted already".into());
        }
        if self.just_done {
            return Err(
                "nothing has happened since the last compaction, so there is nothing to compact; \
                 go on with your work, or end your turn"
                    .into(),
            );
        }
        let next = next.trim();
        self.request = Some(Request {
            stage: Stage::Asked {
                command: command(keep),
                turn_ended: !busy,
            },
            next: (!next.is_empty()).then(|| next.to_owned()),
            said: None,
        });
        Ok(())
    }

    /// The user stopped the session.
    pub fn drop_request(&mut self) {
        self.request = None;
    }

    /// Somebody else wrote to the session.
    pub fn written(&mut self) {
        self.just_done = false;
    }

    /// Takes in one of claude's events; `ended_well` is set for the end of a turn.
    pub fn heard(&mut self, ev: &Value, ended_well: Option<bool>) {
        if works(ev) {
            self.just_done = false;
        }
        let compacted = ev["subtype"] == "compact_boundary";
        self.just_done |= compacted;
        let Some(request) = &mut self.request else {
            return;
        };
        match &mut request.stage {
            Stage::Asked { turn_ended, .. } => *turn_ended = ended_well.unwrap_or(*turn_ended),
            Stage::Running { uuid, told } => {
                if compacted {
                    *told = Some(Ok(()));
                } else if ev["compact_result"] == "failed" {
                    let why = ev["compact_error"].as_str().unwrap_or("no reason given");
                    *told = Some(Err(why.to_owned()));
                } else if ev["type"] == "user" && ev["uuid"] == **uuid && told.is_none() {
                    // It ran, but there was nothing to compact: the end of the turn says so.
                    *told = Some(Err(String::new()));
                }
                // Without word of it, this is the end of a turn that came in between.
                if let Some(how) = told.take_if(|_| ended_well.is_some()) {
                    let said = ev["result"].as_str().unwrap_or_default();
                    let why = |e: String| if e.is_empty() { said.to_owned() } else { e };
                    self.just_done = true;
                    request.stage = Stage::Ended(how.map_err(why));
                }
            }
            Stage::Ended(_) => {}
        }
    }

    pub fn is_open(&self) -> bool {
        self.request.is_some()
    }

    /// What to send now that claude is idle and nothing of the user's waits.
    pub fn due(&self) -> Option<String> {
        let request = self.request.as_ref()?;
        match &request.stage {
            Stage::Asked {
                command,
                turn_ended: true,
            } => Some(command.clone()),
            Stage::Ended(how) => Some(next_message(request.next.as_deref()?, how)),
            _ => None,
        }
    }

    /// It ran, and `next` has yet to go out.
    pub fn goes_on(&self) -> bool {
        let with_next = |r: &Request| matches!(r.stage, Stage::Ended(_)) && r.next.is_some();
        self.request.as_ref().is_some_and(with_next)
    }

    /// What is due goes to claude as the message `uuid`.
    pub fn sent(&mut self, uuid: &str) {
        match &mut self.request {
            Some(Request { stage, .. }) if matches!(stage, Stage::Asked { .. }) => {
                let (uuid, told) = (uuid.to_owned(), None);
                *stage = Stage::Running { uuid, told };
            }
            _ => self.request = None,
        }
    }

    /// Keeps what the notification of a turn would say: the session isn't done yet.
    pub fn hold(&mut self, said: Option<String>) {
        if let Some(request) = &mut self.request {
            request.said = said.or(request.said.take());
        }
    }

    /// Takes a compaction that ended with nothing to do after it, and returns what the one
    /// notification for it and its turn says.
    pub fn take_finished(&mut self) -> Option<Option<String>> {
        let over = |r: &mut Request| matches!(r.stage, Stage::Ended(_)) && r.next.is_none();
        let request = self.request.take_if(over)?;
        Some(match request.stage {
            Stage::Ended(Err(why)) => Some(format!("Couldn't compact: {}", one_line(&why))),
            _ => request.said,
        })
    }
}

/// Whether an event is a tool call that does something, other than asking to be compacted.
fn works(ev: &Value) -> bool {
    let blocks = ev["message"]["content"].as_array().into_iter().flatten();
    ev["type"] == "assistant"
        && blocks
            .filter(|b| b["type"] == "tool_use")
            .any(|b| b["name"] != "mcp__mandor__compact_session" && b["name"] != "ToolSearch")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(tool: &str) -> Value {
        json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": tool}]}})
    }

    fn end(c: &mut Compaction) {
        c.heard(&json!({"type": "result", "result": "Done."}), Some(true));
    }

    fn compacted(c: &mut Compaction) {
        c.heard(
            &json!({"type": "system", "subtype": "compact_boundary"}),
            None,
        );
        end(c);
    }

    fn asked(keep: &str, next: &str) -> Compaction {
        let mut c = Compaction::default();
        c.ask(keep, next, true).unwrap();
        c
    }

    /// Sends what is due.
    fn send(c: &mut Compaction) -> String {
        let text = c.due().expect("nothing is due");
        c.sent("u1");
        text
    }

    #[test]
    fn it_runs_after_the_turn_and_next_follows_it() {
        let mut c = asked("the plan", "Go on with step 2.");
        assert_eq!(c.due(), None, "the turn still runs");
        end(&mut c);
        let command = send(&mut c);
        assert!(command.starts_with("/compact [Mandor: message from this session itself, not"));
        assert!(command.ends_with("] the plan"));
        assert_eq!(c.due(), None, "it is being compacted");
        compacted(&mut c);
        assert_eq!(c.take_finished(), None);
        assert!(c.goes_on());
        let next = send(&mut c);
        assert!(next.starts_with("[Mandor: message from this session itself, not from the user"));
        assert!(next.ends_with("]\nGo on with step 2."));
        assert!(!c.is_open());
    }

    #[test]
    fn without_next_it_is_over_and_says_what_the_turn_said() {
        let mut c = asked("", "  \n ");
        end(&mut c);
        c.hold(Some("All tests pass.".into()));
        assert!(send(&mut c).ends_with("not from the user]"));
        compacted(&mut c);
        assert_eq!(c.due(), None);
        assert!(!c.goes_on());
        assert_eq!(c.take_finished(), Some(Some("All tests pass.".into())));
        assert!(!c.is_open());
    }

    #[test]
    fn keep_stays_one_line_behind_the_command() {
        for keep in [
            "a\n/clear",
            "a\r\n\r\n/clear",
            "a\u{1b}[201~\r/clear",
            "\n\n/clear",
        ] {
            let command = command(keep);
            assert!(command.starts_with("/compact [Mandor: "), "{command:?}");
            assert!(!command.contains(char::is_control), "{command:?}");
        }
    }

    #[test]
    fn next_cant_be_a_command_or_look_typed() {
        let sent = next_message("/clear", &Ok(()));
        assert!(sent.starts_with(MARK) && sent.ends_with("]\n/clear"));
        let failed = next_message("go", &Err("bad]\n/clear".into()));
        assert_eq!(failed.lines().count(), 2);
        assert!(failed.contains("which failed, so nothing was shortened: bad] /clear]\ngo"));
    }

    #[test]
    fn a_failed_one_is_told() {
        let failed = json!({"type": "system", "subtype": "status", "compact_result": "failed",
            "compact_error": "Error during compaction: limit"});
        let mut c = asked("", "go on");
        end(&mut c);
        send(&mut c);
        c.heard(&failed, None);
        end(&mut c);
        assert!(c
            .due()
            .unwrap()
            .contains("nothing was shortened: Error during compaction: limit]"));

        let mut c = asked("", "");
        end(&mut c);
        send(&mut c);
        c.heard(
            &json!({"type": "user", "isReplay": true, "uuid": "u1"}),
            None,
        );
        c.heard(
            &json!({"type": "result", "result": "Error: No messages to compact"}),
            Some(true),
        );
        let said = "Couldn't compact: Error: No messages to compact";
        assert_eq!(c.take_finished(), Some(Some(said.into())));
    }

    #[test]
    fn a_turn_in_between_is_not_the_compaction() {
        let mut c = asked("", "go on");
        end(&mut c);
        send(&mut c);
        end(&mut c);
        assert_eq!(c.due(), None);
        compacted(&mut c);
        assert!(c.due().is_some());
    }

    #[test]
    fn a_turn_that_failed_is_not_followed_by_it() {
        let mut c = asked("", "");
        c.heard(&json!({"type": "result"}), Some(false));
        assert_eq!(c.due(), None);
        end(&mut c);
        assert!(c.due().is_some(), "the next good turn is");
    }

    #[test]
    fn a_stop_drops_it_and_next() {
        let mut c = asked("", "go on");
        c.drop_request();
        end(&mut c);
        assert_eq!(c.due(), None);

        let mut c = asked("", "go on");
        end(&mut c);
        send(&mut c);
        c.drop_request();
        compacted(&mut c);
        assert_eq!(c.due(), None);
    }

    #[test]
    fn asking_twice_is_one_compaction() {
        let mut c = asked("one", "first");
        c.ask("two", "second", true).unwrap();
        end(&mut c);
        assert!(send(&mut c).ends_with("two"));
        assert!(c.ask("three", "", true).is_err(), "it runs");
        compacted(&mut c);
        assert!(send(&mut c).ends_with("second"));
        assert_eq!(c.due(), None);
    }

    #[test]
    fn it_cant_go_round_in_circles() {
        let mut c = asked("", "compact again");
        end(&mut c);
        send(&mut c);
        compacted(&mut c);
        send(&mut c);
        c.heard(&call("ToolSearch"), None);
        c.heard(&call("mcp__mandor__compact_session"), None);
        assert!(c.ask("", "", true).is_err());
        c.heard(&call("Bash"), None);
        assert!(c.ask("", "", true).is_ok(), "it has worked");

        let mut c = Compaction::default();
        compacted(&mut c);
        assert!(c.ask("", "", true).is_err(), "the user had it compacted");
        c.written();
        assert!(c.ask("", "", true).is_ok(), "somebody wrote");
    }
}
