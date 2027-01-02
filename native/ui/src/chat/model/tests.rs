use super::super::tools::Verdict;
use super::*;
use serde_json::json;

fn model(events: &[Value]) -> ChatModel {
    let mut m = ChatModel::new("/w", 1_000);
    m.apply_events(events);
    m
}

fn part(e: Value) -> Value {
    json!({ "type": "stream_event", "event": e })
}

fn says(id: &str, content: Value) -> Value {
    json!({ "type": "assistant", "message": { "id": id, "content": content } })
}

fn tool(id: &str, name: &str, input: Value) -> Value {
    json!({ "type": "tool_use", "id": id, "name": name, "input": input })
}

fn result(id: &str, content: Value) -> Value {
    json!({ "type": "user", "message": { "content": [
        { "type": "tool_result", "tool_use_id": id, "content": content }] } })
}

/// Each entry in a few characters.
fn outline(m: &ChatModel) -> Vec<String> {
    let step = |s: &Step| match s {
        Step::Thought(t) => format!("~{}", t.text),
        Step::Call(c) => format!("{}:{:?}", c.name, c.state),
    };
    let entry = |e: &Entry| match &e.kind {
        Kind::Answers(pairs) => format!("answers {}", pairs.len()),
        Kind::User { text, images } => format!("> {text}{}", "#".repeat(images.len())),
        Kind::Peer { from, body } => format!("@{from} {body}"),
        Kind::Reply { text, streaming } => format!("{text}{}", if *streaming { "..." } else { "" }),
        Kind::Thought(t) => format!("~{}{}", t.text, if t.live { "..." } else { "" }),
        Kind::Work(steps) => format!("[{}]", steps.iter().map(step).collect::<Vec<_>>().join(" ")),
        Kind::Output(t) => format!("$ {t}"),
        Kind::Note { text, .. } => format!("* {text}"),
    };
    m.entries.iter().map(entry).collect()
}

#[test]
fn events_already_seen_are_skipped() {
    let mut m = ChatModel::new("", 0);
    m.load_history(&[json!({"type": "user", "message": {"content": "hi"}, "timestamp": "2026-12-23T00:00:01.500Z"})]);
    m.apply_events(&[
        json!({"seq": 1, "type": "mandor_user", "text": "again"}),
        json!({"seq": 2, "type": "result", "subtype": "success"}),
    ]);
    m.apply_events(&[json!({"seq": 2, "type": "mandor_user", "text": "twice"})]);
    assert_eq!(outline(&m), ["> hi", "> again"]);
    assert_eq!(m.entries[0].at, Some(1_797_984_001_000));
    assert!(!m.busy);
    assert_eq!(m.signals, [Signal::TurnEnded]);
}

#[test]
fn a_new_folder_is_reported_once() {
    let init = |cwd: &str| json!({ "type": "system", "subtype": "init", "cwd": cwd });
    let mut m = model(&[json!({ "type": "control_response", "response": {
        "request_id": "mandor_init", "response": {} } })]);
    assert_eq!(std::mem::take(&mut m.signals), [Signal::Moved]);
    m.apply_events(&[init("/w")]);
    assert_eq!(m.signals, []);
    m.apply_events(&[
        init("/w/.claude/worktrees/x"),
        init("/w/.claude/worktrees/x"),
    ]);
    assert_eq!(m.signals, [Signal::Moved]);
}

#[test]
fn a_streamed_reply_becomes_the_finished_one() {
    let mut m = model(&[
        part(json!({"type": "message_start", "message": {"id": "m"}})),
        part(
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking"}}),
        ),
        part(
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "hm"}}),
        ),
    ]);
    assert_eq!(
        (outline(&m), m.activity()),
        (vec!["~hm...".into()], "Thinking".into())
    );
    m.now_ms = 5_200;
    m.apply_events(&[
        says("m", json!([{"type": "thinking", "thinking": "hmm"}])),
        part(json!({"type": "content_block_start", "index": 1, "content_block": {"type": "text"}})),
        part(json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "Hel"}})),
        part(json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "lo"}})),
    ]);
    assert_eq!(outline(&m), ["~hmm", "Hello..."]);
    assert!(matches!(&m.entries[0].kind, Kind::Thought(t) if t.secs == Some(4)));
    m.apply_events(&[says("m", json!([{"type": "text", "text": "Hello there"}]))]);
    assert_eq!(outline(&m), ["~hmm", "Hello there"]);
}

#[test]
fn thinking_that_says_nothing_leaves_nothing() {
    let m = model(&[
        part(json!({"type": "message_start", "message": {"id": "m"}})),
        part(
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking"}}),
        ),
        says("m", json!([{"type": "thinking", "thinking": ""}])),
        says("m", json!([{"type": "text", "text": "ok"}])),
    ]);
    assert_eq!(outline(&m), ["ok"]);
}

#[test]
fn a_stopped_turn_keeps_what_was_written() {
    let m = model(&[
        part(json!({"type": "message_start", "message": {"id": "m"}})),
        part(json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text"}})),
        part(
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Half"}}),
        ),
        part(json!({"type": "content_block_start", "index": 1, "content_block": {"type": "text"}})),
        json!({"type": "user", "message": {"content": "[Request interrupted by user]"}}),
        json!({"type": "result", "subtype": "error_during_execution"}),
    ]);
    assert_eq!(outline(&m), ["Half", "* Interrupted"]);
}

#[test]
fn calls_in_a_row_are_one_entry_and_text_ends_it() {
    let m = model(&[
        says(
            "a",
            json!([tool("1", "Read", json!({"file_path": "/w/a"}))]),
        ),
        result(
            "1",
            json!([{"type": "text", "text": "out"}, {"type": "image"}]),
        ),
        says(
            "b",
            json!([{"type": "thinking", "thinking": "next"}, tool("2", "Bash", json!({"command": "ls"}))]),
        ),
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "2", "is_error": true, "content": "no"}]}}),
        says("c", json!([{"type": "text", "text": "done"}])),
        says("d", json!([tool("3", "Bash", json!({"command": "sleep"}))])),
    ]);
    assert_eq!(
        outline(&m),
        ["[Read:Done ~next Bash:Failed]", "done", "[Bash:Running]"]
    );
    assert_eq!(m.activity(), "Running sleep");
    let Kind::Work(steps) = &m.entries[0].kind else {
        panic!()
    };
    let Step::Call(read) = &steps[0] else {
        panic!()
    };
    assert_eq!(
        (read.arg.as_str(), read.result.as_str(), read.image),
        ("a", "out", true)
    );
}

#[test]
fn a_turn_that_ends_stops_its_calls() {
    let mut m = model(&[says(
        "a",
        json!([tool("1", "Bash", json!({"command": "x"}))]),
    )]);
    m.apply_events(&[json!({"type": "result", "subtype": "success"})]);
    assert_eq!(outline(&m), ["[Bash:Stopped]"]);
}

#[test]
fn an_agent_reports_on_its_own_call() {
    let m = model(&[
        says(
            "a",
            json!([tool("1", "Task", json!({"description": "look"}))]),
        ),
        json!({"type": "assistant", "parent_tool_use_id": "1", "message": {"content": [
            tool("2", "Grep", json!({"pattern": "x"})), {"type": "text", "text": "\nfound\nmore"}]}}),
    ]);
    let Kind::Work(steps) = &m.entries[0].kind else {
        panic!()
    };
    let Step::Call(task) = &steps[0] else {
        panic!()
    };
    assert_eq!(task.sub, ["Search x", "found"]);
    assert_eq!(m.entries.len(), 1);
}

#[test]
fn queued_messages_are_delivered_or_withdrawn() {
    let mut m = model(&[
        json!({"type": "mandor_user", "text": "one", "queued": 1, "uuid": "u1"}),
        json!({"type": "mandor_user", "text": "two", "queued": 2, "uuid": "u2"}),
    ]);
    assert_eq!((m.last_queued(), m.entries.len()), (Some("u2"), 0));
    m.apply_events(&[
        says("m", json!([{"type": "text", "text": "busy"}])),
        json!({"type": "mandor_delivered", "ids": [1]}),
        json!({"type": "control_response", "response": {"request_id": "r", "response": {"cancelled": true, "message_uuid": "u2"}}}),
        json!({"type": "control_response", "response": {"request_id": "r", "response": {"cancelled": false, "message_uuid": "u1"}}}),
    ]);
    assert_eq!(outline(&m), ["busy", "> one"]);
    assert!(m.queued.is_empty());
    let gone = |uuid: &str, text: Option<&str>| Signal::Withdrawn {
        uuid: uuid.into(),
        text: text.map(Into::into),
    };
    assert_eq!(m.signals, [gone("u2", Some("two")), gone("u1", None)]);
}

#[test]
fn what_waited_when_claude_ended_is_not_shown_as_sent() {
    let waiting = [
        json!({"type": "mandor_user", "text": "same", "queued": 1, "uuid": "u1"}),
        json!({"type": "mandor_user", "text": "same", "queued": 2, "uuid": "u2", "images": [null]}),
        json!({"type": "mandor_user", "text": "taken", "queued": 3, "uuid": "u3"}),
    ];
    let uuids = |m: &ChatModel| {
        let all = m.unsent.iter().map(|q| q.uuid.clone().unwrap());
        all.collect::<Vec<_>>()
    };
    let mut m = model(&waiting);
    // claude took the last one in, which only its transcript told.
    m.ended(&json!([
        {"uuid": "u1", "text": "same", "images": [], "at": 5},
        {"uuid": "u2", "text": "same", "images": ["c21hbGw="], "at": 6},
    ]));
    assert_eq!((outline(&m), m.queued.len()), (vec!["> taken".into()], 0));
    assert_eq!(uuids(&m), ["u1", "u2"]);
    let Kind::User { images, .. } = &m.unsent[1].kind else {
        panic!()
    };
    assert_eq!(images, &[Some("c21hbGw=".to_owned())]);

    // Sent after all, and at once in the conversation as nothing else goes on.
    m.apply_events(&[json!({"type": "mandor_user", "text": "same", "uuid": "u1"})]);
    assert_eq!(uuids(&m), ["u2"]);
    assert_eq!(outline(&m), ["> taken", "> same"]);
    m.set_unsent(&json!([]));
    assert!(m.unsent.is_empty());

    // An older Mandor tells nothing.
    let mut m = model(&waiting);
    m.ended(&serde_json::Value::Null);
    assert_eq!(uuids(&m), ["u1", "u2", "u3"]);
    assert!(m.queued.is_empty() && m.entries.is_empty());
    assert_eq!(m.unsent_text("u3"), Some("taken"));
}

#[test]
fn questions_wait_in_order_until_answered_anywhere() {
    let ask = |id: &str, tool: &str, input: Value| {
        json!({"type": "control_request", "request_id": id, "request": {
            "subtype": "can_use_tool", "tool_name": tool, "input": input, "permission_suggestions": []}})
    };
    let mut m = model(&[
        ask("1", "Bash", json!({"command": "rm x"})),
        ask("1", "Bash", json!({"command": "rm x"})),
        ask("2", "ExitPlanMode", json!({"plan": "do it"})),
        ask(
            "3",
            "AskUserQuestion",
            json!({"questions": [
            {"question": "Which?", "multiSelect": true, "options": [{"label": "A", "description": "first"}]}]}),
        ),
        ask(
            "4",
            "Edit",
            json!({"file_path": "/w/a", "old_string": "x", "new_string": "y"}),
        ),
    ]);
    let titles: Vec<_> = m.asks.iter().map(|a| a.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "Run a command?",
            "Ready to implement this plan?",
            "Claude has a question",
            "Edit a file?"
        ]
    );
    assert_eq!(m.asks[0].kind, AskKind::Tool(Detail::Text("rm x".into())));
    assert_eq!(m.asks[0].rules, None);
    assert_eq!(m.activity(), "Waiting for your answer");
    assert_eq!(m.asks[3].about, "a");
    let AskKind::Questions(q) = &m.asks[2].kind else {
        panic!()
    };
    assert!(q[0].several && q[0].options == [("A".into(), "first".into())]);
    m.apply_events(&[
        json!({"type": "mandor_resolved", "request_id": "1", "behavior": "allow"}),
        json!({"type": "control_cancel_request", "request_id": "3"}),
        ask("1", "Bash", json!({"command": "rm x"})),
    ]);
    assert_eq!(
        m.asks.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        ["2", "4"]
    );
}

#[test]
fn messages_from_other_sessions_and_pictures() {
    let m = model(&[
        json!({"type": "mandor_user", "text": "[Mandor: message from session \"api\" (id 1); reply with send_message]\nhi"}),
        json!({"type": "mandor_peer", "from": "web", "text": "yo"}),
        json!({"type": "mandor_user", "text": "look", "images": ["data:x", null]}),
        json!({"type": "user", "message": {"content": [{"type": "image"}, {"type": "text", "text": "old"}]}}),
        json!({"type": "mandor_bash", "command": "ls"}),
        json!({"type": "mandor_bash_output", "stdout": "", "stderr": "", "code": 2}),
    ]);
    assert_eq!(
        outline(&m),
        [
            "@api hi",
            "@web yo",
            "> look##",
            "> old#",
            "> ! ls",
            "* No output",
            "* Exit code 2"
        ]
    );
}

#[test]
fn claudes_own_bookkeeping_is_not_shown() {
    let m = model(&[
        json!({"type": "user", "isMeta": true, "message": {"content": "x"}}),
        json!({"type": "user", "isSynthetic": true, "message": {"content": "x"}}),
        json!({"type": "user", "isCompactSummary": true, "message": {"content": "x"}}),
        json!({"type": "system", "subtype": "compact_boundary"}),
        json!({"type": "system", "subtype": "status", "status": "compacting"}),
        json!({"type": "something_new"}),
    ]);
    assert_eq!(outline(&m), ["* Conversation compacted"]);
    assert_eq!(m.activity(), "Compacting");
}

#[test]
fn settings_name_the_model_and_effort() {
    let mut m = ChatModel::new("", 0);
    m.apply_events(&[json!({"seq": 1, "type": "control_response", "response": {
        "subtype": "success", "request_id": "r",
        "response": {"applied": {"model": "claude-haiku-5-5", "effort": "medium"}}}})]);
    assert_eq!(m.info.model_label(), "Haiku 5.5");
    assert_eq!(m.info.effort, "medium");
}

#[test]
fn how_a_request_was_answered_stays_on_its_tool() {
    let mut m = ChatModel::new("/w", 0);
    let ask = |id: &str, tool: &str, input: Value| {
        json!({"type": "control_request", "request_id": id, "request": {
            "subtype": "can_use_tool", "tool_name": tool, "input": input, "tool_use_id": id}})
    };
    let call = json!({"type": "assistant", "message": {"id": "m", "content": [
        {"type": "tool_use", "id": "1", "name": "Bash", "input": {"command": "ls"}}]}});
    let resolved =
        |id: &str, how: &str| json!({"type": "mandor_resolved", "request_id": id, "behavior": how});
    m.apply_events(&[
        call,
        ask("1", "Bash", json!({"command": "ls"})),
        resolved("1", "deny"),
    ]);
    let Kind::Work(steps) = &m.entries[0].kind else {
        panic!("a tool call")
    };
    assert!(matches!(&steps[0], Step::Call(c) if c.verdict == Some(Verdict::Denied)));
    assert_eq!((m.entries.len(), m.asks.len()), (1, 0));
    // An agent's calls aren't in the conversation by themselves.
    m.apply_events(&[ask("2", "Read", json!({})), resolved("2", "allow")]);
    m.apply_events(&[
        ask("3", "ExitPlanMode", json!({"plan": "x"})),
        resolved("3", "allow"),
    ]);
    let notes: Vec<_> = m.entries[1..].iter().map(|e| e.kind.clone()).collect();
    let note = |text: &str| Kind::Note {
        text: text.into(),
        error: false,
    };
    assert_eq!(
        notes,
        [note("Allowed: Read a file?"), note("Plan approved")]
    );
}

#[test]
fn answers_are_shown_from_events_and_transcripts() {
    let result = json!({
        "questions": [{"question": "Why?"}, {"question": "Where?"}, {"question": "Not said"}],
        "answers": {"Where?": "Here", "Why?": "Because"}});
    for name in ["tool_use_result", "toolUseResult"] {
        let mut m = ChatModel::new("/w", 0);
        let mut ev = json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "q", "content": "said"}]}});
        ev[name] = result.clone();
        m.apply_events(&[ev]);
        let pair = |q: &str, a: &str| (q.to_owned(), a.to_owned());
        let want = vec![pair("Why?", "Because"), pair("Where?", "Here")];
        assert_eq!(m.entries[0].kind, Kind::Answers(want));
    }
}

#[test]
fn a_turn_is_timed_from_its_message() {
    let mut m = ChatModel::new("/w", 70_000);
    let sent = json!({"seq": 1, "type": "mandor_user", "text": "go", "at": 10_000});
    m.load_snapshot(&json!({"init": null, "busy": true, "events": [sent]}));
    assert_eq!(
        m.busy_secs(70_000),
        Some(60),
        "it went on before this window looked"
    );
    m.apply_events(&[json!({"seq": 2, "type": "result"})]);
    assert_eq!(m.busy_secs(70_000), None);
    m.apply_events(&[json!({"seq": 3, "type": "mandor_user", "text": "more"})]);
    assert_eq!(m.busy_secs(75_000), Some(5));
}

#[test]
fn a_conversation_that_starts_in_the_middle_is_read_as_it_stands() {
    let ask = |id: &str| {
        json!({ "type": "control_request", "request_id": id, "request": {
            "subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": id, "input": {} } })
    };
    let mut events = [
        json!({ "type": "system", "subtype": "init", "cwd": "/w", "model": "m" }),
        json!({ "type": "system", "subtype": "status", "permissionMode": "plan" }),
        json!({ "type": "mandor_user", "text": "wait", "queued": 7, "uuid": "u7" }),
        ask("open"),
        ask("answered"),
        // From here on it is whole: the calls of these two came before.
        result("gone", json!("out")),
        json!({ "type": "mandor_resolved", "request_id": "answered", "behavior": "allow" }),
        says(
            "m1",
            json!([tool("here", "Bash", json!({ "command": "ls" }))]),
        ),
        result("here", json!("out")),
        says(
            "m2",
            json!([tool("left", "Bash", json!({ "command": "ls" }))]),
        ),
        json!({ "type": "result", "subtype": "success" }),
        json!({ "type": "mandor_delivered", "ids": [7] }),
    ];
    for (n, ev) in events.iter_mut().enumerate() {
        ev["seq"] = json!(n * 2 + 1);
    }
    let mut m = ChatModel::new("/w", 0);
    m.load_snapshot(&json!({ "events": events, "busy": false }));
    assert_eq!(
        outline(&m),
        [
            "* Allowed: Run a command?",
            "[Bash:Done Bash:Stopped]",
            "> wait"
        ]
    );
    assert_eq!((m.asks.len(), m.queued.len()), (1, 0));
    assert_eq!((m.info.model.as_str(), m.info.mode.as_str()), ("m", "plan"));
}
