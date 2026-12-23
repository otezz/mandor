//! One entry of the conversation.

use rune::{El, Icon, Tx};

use crate::app::App;
use crate::chat::tools::{Detail, Sort, TodoState, sort, summary, tool_label};
use crate::chat::{Call, CallState, Entry, Kind, Queued, Step, Thought, text};
use crate::components::icons::{
    BRAIN, CHAT, EYE, GLOBE, LIST, PEN, PICTURE, PLUG, SEARCH, TERMINAL,
};
use crate::components::*;
use crate::conversation::Conversation;
use crate::style::Ui;

pub fn view(app: &App, ui: &Ui, c: &Conversation, e: &Entry) -> El {
    transcript_row(ui, kind(app, ui, c, e.id, &e.kind, false))
}

/// A message that waits for the turn to end.
pub fn queued(app: &App, ui: &Ui, c: &Conversation, q: &Queued) -> El {
    let foot = bubble_foot(ui, "Waits for this turn");
    let foot = match &q.uuid {
        None => foot,
        Some(uuid) => {
            let (edit, now) = (uuid.clone(), uuid.clone());
            foot.child(
                link_button(ui, "Edit")
                    .key("edit")
                    .on_press(move |a: &mut App| a.edit_queued(&edit)),
            )
            .child(
                link_button(ui, "Send now")
                    .key("send-now")
                    .on_press(move |a: &mut App| a.send_now(Some(&now))),
            )
        }
    };
    let message = kind(app, ui, c, q.id, &q.kind, true);
    transcript_row(ui, stack([message, foot]))
}

fn kind(app: &App, ui: &Ui, c: &Conversation, id: u64, kind: &Kind, waiting: bool) -> El {
    match kind {
        Kind::User { text, images } => {
            let picture = |(i, thumb): (usize, &Option<String>)| {
                let key = format!("sent-{id}-{i}");
                let image = thumb
                    .as_ref()
                    .and_then(|data| c.image(app.pictures.as_ref(), &key, data));
                thumbnail(ui, image.as_ref().map(rune::Image::pixels), &PICTURE)
            };
            let pictures = images.iter().enumerate().map(picture).collect();
            bubble(ui, text, pictures, waiting)
        }
        Kind::Peer { from, body } => {
            let row = format!("peer-{id}");
            let open = c.is_open(&row, false);
            let head = peer_head(ui, from, text::first_line(body), open);
            let body = open.then(|| small_prose::<App>(ui, &body.as_str().into()));
            peer_card(ui, toggles(head, row), body)
        }
        Kind::Reply { text, streaming } => prose::<App>(ui, text, *streaming),
        Kind::Thought(t) => {
            let row = format!("thought-{id}");
            let open = c.is_open(&row, false);
            let head = disclosure(ui, Some(&BRAIN), &thought_label(t), open);
            let mut parts = vec![toggles(head, row)];
            if open {
                parts.push(nest(ui, [thought(ui, &t.text)]));
            }
            stack(parts)
        }
        Kind::Work(steps) => work(ui, c, id, steps),
        Kind::Output(out) => code_block(ui, out),
        Kind::Note { text, error } => event_line(ui, text, *error),
    }
}

fn toggles(el: El, row: String) -> El {
    el.key(row.clone())
        .on_press(move |a: &mut App| a.toggle_row(&row))
}

fn thought_label(t: &Thought) -> String {
    match t.secs {
        _ if t.live => "Thinking".into(),
        Some(secs) => format!("Thought for {secs}s"),
        None => "Thought".into(),
    }
}

fn work(ui: &Ui, c: &Conversation, id: u64, steps: &[Step]) -> El {
    let row = format!("work-{id}");
    let open = c.is_open(&row, false);
    let calls = steps.iter().filter_map(|s| match s {
        Step::Call(call) => Some(call),
        Step::Thought(_) => None,
    });
    let label = match summary(calls) {
        label if label.is_empty() => "Thought".into(),
        label => label,
    };
    let mut parts = vec![toggles(disclosure(ui, None, &label, open), row)];
    if open {
        let step = |s: &Step| match s {
            Step::Thought(t) if t.text.is_empty() => Vec::new(),
            Step::Thought(t) => vec![thought_step(ui, &t.text)],
            Step::Call(call) => tool(ui, c, call),
        };
        parts.push(nest(ui, steps.iter().flat_map(step)));
    }
    stack(parts)
}

fn tool_icon(name: &str) -> &'static Icon {
    match sort(name) {
        Sort::Read => &EYE,
        Sort::Search => &SEARCH,
        Sort::Edit => &PEN,
        Sort::Run => &TERMINAL,
        Sort::Web => &GLOBE,
        Sort::Agent => &CHAT,
        Sort::Plan => &LIST,
        Sort::Other => &PLUG,
    }
}

fn tool(ui: &Ui, c: &Conversation, call: &Call) -> Vec<El> {
    let row = format!("call-{}", call.id);
    let open = match &call.detail {
        Detail::Diff(d) => c.diff_open(&row, d.lines.len()),
        _ => c.is_open(&row, false),
    };
    let line = ToolLine {
        icon: tool_icon(&call.name),
        name: &tool_label(&call.name),
        arg: &call.arg,
        changes: call.changes(),
        trouble: match call.state {
            CallState::Failed => Some("Failed"),
            CallState::Stopped => Some("Stopped"),
            CallState::Running | CallState::Done => None,
        },
        open: call.opens().then_some(open),
    };
    let head = tool_row(ui, &line);
    if !call.opens() {
        return vec![head];
    }
    let (id, image) = (call.id.clone(), call.image);
    let head = head
        .key(row.clone())
        .on_press(move |a: &mut App, _: &mut Tx| {
            a.toggle_row(&row);
            if image {
                a.want_image(&id);
            }
        });
    let mut parts = vec![head];
    if open {
        parts.extend(tool_detail(ui, c, call));
    }
    parts
}

fn tool_detail(ui: &Ui, c: &Conversation, call: &Call) -> Vec<El> {
    let mut parts = Vec::new();
    match &call.detail {
        Detail::None => {}
        Detail::Diff(d) => parts.push(diff_block(ui, d)),
        Detail::Text(t) => parts.push(code_block(ui, t)),
        Detail::Todos(todos) => {
            let done = |s: &TodoState| match s {
                TodoState::Done => "Done",
                TodoState::Now => "Now",
                TodoState::Later => "Later",
            };
            parts.push(todo_list(
                ui,
                todos.iter().map(|(s, t)| (done(s), t.as_str())),
            ));
        }
    }
    if !call.sub.is_empty() {
        parts.push(code_block(ui, &call.sub.join("\n")));
    }
    if let Some(image) = c.fetched(&call.id) {
        parts.push(picture(image.pixels()));
    }
    // A change that worked only says so.
    let said = matches!(call.detail, Detail::Diff(_) | Detail::Todos(_));
    let worth = !said || call.state == CallState::Failed;
    if worth && !call.result.trim().is_empty() {
        parts.push(code_block(ui, text::trim_blank_lines(&call.result)));
    }
    parts
}
