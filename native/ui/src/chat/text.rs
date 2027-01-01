//! What a user-role text from claude is.

use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq)]
pub enum UserText {
    /// Typed by someone, or a command they ran.
    Typed(String),
    /// From another session, or this one itself: who, and what.
    Peer(String, String),
    /// What a local command printed.
    Output(String),
    Note(String),
    Hidden,
}

fn tag<'a>(t: &'a str, name: &str) -> Option<&'a str> {
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    let start = t.find(&open)? + open.len();
    let end = t[start..].find(&close)? + start;
    Some(&t[start..end])
}

/// The first web address in `t`.
pub fn web_address(t: &str) -> Option<&str> {
    let start = t.find("https://").or_else(|| t.find("http://"))?;
    t[start..].split_whitespace().next()
}

/// Without blank lines around it; leading spaces of the first line often mean something.
pub fn trim_blank_lines(s: &str) -> &str {
    let s = s.trim_end();
    let blank = s.len() - s.trim_start().len();
    let start = s[..blank].rfind('\n').map_or(0, |i| i + 1);
    &s[start..]
}

/// What a command printed, both streams, without blank lines around either.
pub fn printed(out: &str, err: &str) -> String {
    let parts = [out, err].map(trim_blank_lines);
    let parts: Vec<_> = parts.into_iter().filter(|s| !s.is_empty()).collect();
    parts.join("\n")
}

fn output(text: String) -> UserText {
    if text.is_empty() {
        UserText::Hidden
    } else {
        UserText::Output(text)
    }
}

/// What was pasted into claude's own terminal box, without the tags claude puts around it.
/// Mandor pastes messages from other sessions there too.
fn unpasted(t: &str) -> Cow<'_, str> {
    const TAG: &str = "pasted_content id=\"";
    if !t.contains(TAG) {
        return t.into();
    }
    let mut plain = String::new();
    let mut rest = t;
    while let Some(at) = rest.find(TAG) {
        let (before, tag) = rest.split_at(at);
        let Some(end) = tag.find("\">") else { break };
        let after = &tag[end + 2..];
        if let Some(before) = before.strip_suffix("</") {
            plain.push_str(before.strip_suffix('\n').unwrap_or(before));
            rest = after;
        } else if let Some(before) = before.strip_suffix('<') {
            plain.push_str(before);
            rest = after.strip_prefix('\n').unwrap_or(after);
        } else {
            plain.push_str(&rest[..at + TAG.len()]);
            rest = &rest[at + TAG.len()..];
        }
    }
    plain.push_str(rest);
    plain.trim_matches('\n').to_owned().into()
}

/// How a shell command shows among the messages.
pub fn shell_words(command: &str) -> String {
    format!("! {command}")
}

pub fn classify(t: &str) -> UserText {
    let t = &*unpasted(t);
    if t.contains("<local-command-caveat>") {
        return UserText::Hidden;
    }
    if let Some(cmd) = tag(t, "command-name") {
        let args = tag(t, "command-args").unwrap_or_default().trim();
        return said(format!("{cmd} {args}").trim_end());
    }
    if let Some(out) = tag(t, "local-command-stdout") {
        return output(out.trim().to_owned());
    }
    if let Some(bash) = tag(t, "bash-input") {
        return UserText::Typed(shell_words(bash));
    }
    if let Some(out) = tag(t, "bash-stdout") {
        return output(printed(out, tag(t, "bash-stderr").unwrap_or_default()));
    }
    let trimmed = t.trim();
    if trimmed.starts_with("<task-notification>") {
        let summary = tag(t, "summary").map(str::trim).filter(|s| !s.is_empty());
        return UserText::Note(summary.unwrap_or("Background task ended").to_owned());
    }
    if trimmed.starts_with("[Request interrupted by user") && trimmed.ends_with(']') {
        return UserText::Note("Interrupted".into());
    }
    said(t)
}

fn said(t: &str) -> UserText {
    match peer(t).or_else(|| own(t)) {
        Some((from, body)) => UserText::Peer(from, body),
        None => UserText::Typed(t.to_owned()),
    }
}

/// What the session told itself with Mandor's `compact_session` tool: the command, or the message
/// for afterwards.
fn own(t: &str) -> Option<(String, String)> {
    const MARK: &str = "[Mandor: message from this session itself, not from the user";
    let (command, rest) = match t.strip_prefix("/compact ") {
        Some(rest) => ("/compact", rest),
        None => ("", t),
    };
    let (_, body) = rest.strip_prefix(MARK)?.split_once(']')?;
    let body = format!("{command} {}", body.trim_start());
    Some(("this session".into(), body.trim().to_owned()))
}

/// A message another session sent with Mandor's `send_message` tool, or the brief it
/// started this session with.
fn peer(t: &str) -> Option<(String, String)> {
    let rest = t.strip_prefix("[Mandor: ")?;
    let sent = rest.strip_prefix("message from session \"");
    let made = || rest.strip_prefix("this session was created by session \"");
    let (rest, mark) = match sent {
        Some(rest) => (rest, "; reply with send_message"),
        None => (made()?, ". To report back "),
    };
    let (head, body) = rest.split_once("]\n")?;
    let (name, about) = head.split_once("\" (id ")?;
    if !about.contains(mark) {
        return None;
    }
    let machine = about
        .split_once(" on machine \"")
        .and_then(|(_, m)| m.split_once('"'))
        .map(|(m, _)| m);
    let from = match machine {
        Some(m) => format!("{name}, {m}"),
        None => name.to_owned(),
    };
    Some((from, body.trim_start_matches('\n').to_owned()))
}

pub fn first_line(s: &str) -> &str {
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_background_task_that_ended_is_told_by_its_summary() {
        let told = |inside: &str| {
            let t =
                format!("<task-notification>\n<task-id>b1</task-id>\n{inside}</task-notification>");
            match classify(&t) {
                UserText::Note(note) => note,
                _ => panic!("not a note"),
            }
        };
        let summary = "Background command \"Build\" completed (exit code 0)";
        assert_eq!(told(&format!("<summary>{summary}</summary>\n")), summary);
        assert_eq!(told(""), "Background task ended");
        assert!(matches!(
            classify("what is <task-notification>?"),
            UserText::Typed(_)
        ));
    }

    #[test]
    fn bookkeeping_and_commands() {
        use UserText::*;
        assert_eq!(classify("<local-command-caveat>x"), Hidden);
        assert_eq!(
            classify("<command-name>/model</command-name><command-args>opus</command-args>"),
            Typed("/model opus".into())
        );
        assert_eq!(
            classify("<command-name>/cost</command-name>"),
            Typed("/cost".into())
        );
        assert_eq!(
            classify("<bash-input>ls</bash-input>"),
            Typed("! ls".into())
        );
        assert_eq!(
            classify("[Request interrupted by user for tool use]"),
            Note("Interrupted".into())
        );
        assert_eq!(
            classify("<bash-stdout>\n  a\n</bash-stdout><bash-stderr></bash-stderr>"),
            Output("  a".into())
        );
        assert_eq!(classify("<bash-stdout></bash-stdout>"), Hidden);
        assert_eq!(classify("a < b"), Typed("a < b".into()));
    }

    #[test]
    fn messages_from_other_sessions() {
        let from =
            |head: &str| classify(&format!("[Mandor: message from session {head}]\nhi\nyou"));
        assert_eq!(
            from("\"api\" (id 1); reply with send_message, not here"),
            UserText::Peer("api".into(), "hi\nyou".into())
        );
        assert_eq!(
            from("\"api\" (id 1) on machine \"Studio\"; reply with send_message"),
            UserText::Peer("api, Studio".into(), "hi\nyou".into())
        );
        assert!(matches!(from("api"), UserText::Typed(_)));
    }

    #[test]
    fn what_the_session_told_itself_is_not_the_users() {
        let own = |body: &str| UserText::Peer("this session".into(), body.into());
        let mark = "[Mandor: message from this session itself, not from the user";
        let sent = format!("/compact {mark}] keep the plan");
        assert_eq!(classify(&sent), own("/compact keep the plan"));
        assert_eq!(classify(&format!("/compact {mark}]")), own("/compact"));
        let saved = format!(
            "<command-name>/compact</command-name>\n<command-message>compact</command-message>\n\
             <command-args>{mark}] keep the plan</command-args>"
        );
        assert_eq!(classify(&saved), own("/compact keep the plan"));
        let next = format!("{mark}, written before its conversation was compacted]\nGo on.\nNow.");
        assert_eq!(classify(&next), own("Go on.\nNow."));
        let typed = "/compact keep the plan";
        assert_eq!(classify(typed), UserText::Typed(typed.into()));
    }

    #[test]
    fn messages_pasted_into_a_terminal_are_the_same_messages() {
        let pasted = "\n\n<pasted_content id=\"6d97\">\n[Mandor: message from session \"api\" \
                      (id 1); reply with send_message]\nhi\nyou\n</pasted_content id=\"6d97\">\n";
        assert_eq!(
            classify(pasted),
            UserText::Peer("api".into(), "hi\nyou".into())
        );
        let typed = "look: <pasted_content id=\"1\">\na\n</pasted_content id=\"1\"> ok";
        assert_eq!(classify(typed), UserText::Typed("look: a ok".into()));
        let about = "what is pasted_content id=\"1\"> for?";
        assert_eq!(classify(about), UserText::Typed(about.into()));
    }

    #[test]
    fn the_brief_from_the_session_that_made_this_one() {
        let brief = "[Mandor: this session was created by session \"lead\" (id a). To report \
                     back or ask it something, use the mandor send_message tool with session \
                     \"a\".]\n\nDo it.\nNow.";
        assert_eq!(
            classify(brief),
            UserText::Peer("lead".into(), "Do it.\nNow.".into())
        );
    }
}
