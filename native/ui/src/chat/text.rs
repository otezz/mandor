//! What a user-role text from claude is, the way `ui/chat.js` reads it.

#[derive(Clone, Debug, PartialEq)]
pub enum UserText {
    /// Typed by someone, or a command they ran.
    Typed(String),
    /// From another session: who, and what.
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

pub fn classify(t: &str) -> UserText {
    if t.contains("<local-command-caveat>") {
        return UserText::Hidden;
    }
    if let Some(cmd) = tag(t, "command-name") {
        let args = tag(t, "command-args").unwrap_or_default().trim();
        return UserText::Typed(format!("{cmd} {args}").trim_end().to_owned());
    }
    if let Some(out) = tag(t, "local-command-stdout") {
        return output(out.trim().to_owned());
    }
    if let Some(bash) = tag(t, "bash-input") {
        return UserText::Typed(format!("! {bash}"));
    }
    if let Some(out) = tag(t, "bash-stdout") {
        return output(printed(out, tag(t, "bash-stderr").unwrap_or_default()));
    }
    let trimmed = t.trim();
    if trimmed.starts_with("[Request interrupted by user") && trimmed.ends_with(']') {
        return UserText::Note("Interrupted".into());
    }
    match peer(t) {
        Some((from, body)) => UserText::Peer(from, body),
        None => UserText::Typed(t.to_owned()),
    }
}

/// A message another session sent with Mandor's `send_message` tool.
fn peer(t: &str) -> Option<(String, String)> {
    let rest = t.strip_prefix("[Mandor: message from session \"")?;
    let (head, body) = rest.split_once("]\n")?;
    let (name, about) = head.split_once("\" (id ")?;
    if !about.contains("; reply with send_message") {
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
    Some((from, body.to_owned()))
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
}
