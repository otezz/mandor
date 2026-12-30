//! One entry of the conversation.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::Rc;

use rune::{El, Icon, PopupItem, Tx};

use super::find::Marks;
use crate::app::App;
use crate::chat::tools::{Detail, Sort, TodoState, Verdict, sort, summary, tool_label};
use crate::chat::{Call, CallState, Entry, Kind, Queued, Step, Thought, text};
use crate::components::icons::{
    BRAIN, CHAT, EYE, GLOBE, LIST, PEN, PICTURE, PLUG, SEARCH, TERMINAL,
};
use crate::components::*;
use crate::conversation::{Conversation, Sending, local_pictures, unwrap_row};
use crate::style::Ui;
use crate::when::clock_text;

/// In the menu of a message's text.
const COPY_MESSAGE: &str = "copy-message";

/// `ends_turn` when it is a reply after which claude waited for the user.
pub fn view(app: &App, ui: &Ui, c: &Conversation, e: &Entry, m: &Marks, ends_turn: bool) -> El {
    let shown = kind(app, ui, c, e.id, &e.kind, false, m);
    let foot = foot(app, ui, e, ends_turn);
    let missing = missing_pictures(ui, c, &e.kind);
    let shown = match foot.is_some() || !missing.is_empty() {
        true => stack([shown].into_iter().chain(missing).chain(foot)),
        false => shown,
    };
    let row = transcript_row(ui, shown);
    if e.kind.said().is_none() {
        return row;
    }
    let id = e.id;
    row.selection_menu(
        |_: &App, _, menu| menu.item(PopupItem::new(COPY_MESSAGE, "Copy Message")),
        move |a: &mut App, picked, _, tx| {
            if picked == COPY_MESSAGE {
                a.copy_entry(id, tx);
            }
        },
    )
}

/// When it was said.
fn foot(app: &App, ui: &Ui, e: &Entry, ends_turn: bool) -> Option<El> {
    let time = clock_text(e.at?, app.now_ms());
    match &e.kind {
        Kind::User { .. } => Some(under_bubble(ui, &time)),
        Kind::Reply { .. } if ends_turn => Some(under_reply(ui, &time)),
        _ => None,
    }
}

fn missing_pictures(ui: &Ui, c: &Conversation, kind: &Kind) -> Vec<El> {
    let Kind::Reply { text, .. } = kind else {
        return Vec::new();
    };
    if c.missing.is_empty() {
        return Vec::new();
    }
    let gone = local_pictures(text).into_iter();
    let gone = gone.filter(|source| c.missing.contains(source));
    gone.map(|source| event_line(ui, &format!("Picture not available: {source}"), false))
        .collect()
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
    let message = kind(app, ui, c, q.id, &q.kind, true, &Marks::default());
    transcript_row(ui, stack([message, foot]))
}

/// A message that still waited when claude ended.
pub fn unsent(app: &App, ui: &Ui, c: &Conversation, q: &Queued) -> El {
    let message = kind(app, ui, c, q.id, &q.kind, true, &Marks::default());
    let uuid = q.uuid.clone().unwrap_or_default();
    if c.resending.contains(&uuid) {
        return transcript_row(ui, stack([message, bubble_foot(ui, "Sending")]));
    }
    let action = |label, key: &str, act: fn(&mut App, &str)| {
        let uuid = uuid.clone();
        link_button(ui, label)
            .key(key)
            .on_press(move |a: &mut App| act(a, &uuid))
    };
    let mut foot = bubble_foot(ui, "Not sent, the session stopped");
    if !c.model.unsent_here {
        foot = foot.child(action("Send", "send-unsent", |a, uuid| a.send_unsent(uuid)));
    }
    // Another session's words aren't the user's to change.
    if matches!(q.kind, Kind::User { .. }) {
        foot = foot.child(action("Edit", "edit-unsent", |a, uuid| a.edit_unsent(uuid)));
    }
    let remove = action("Remove", "remove-unsent", |a, uuid| a.remove_unsent(uuid));
    transcript_row(ui, stack([message, foot.child(remove)]))
}

/// A message that Mandor doesn't have yet.
pub fn sending(app: &App, ui: &Ui, c: &Conversation, s: &Sending) -> El {
    let message = kind(app, ui, c, s.id, &s.kind, true, &Marks::default());
    transcript_row(ui, stack([message, bubble_foot(ui, "Sending")]))
}

/// What a picture is remembered by, whichever message it is in.
fn picture_name(data: &str) -> String {
    let mut hash = DefaultHasher::new();
    data.hash(&mut hash);
    format!("sent-{:x}", hash.finish())
}

fn kind(
    app: &App,
    ui: &Ui,
    c: &Conversation,
    id: u64,
    kind: &Kind,
    waiting: bool,
    m: &Marks,
) -> El {
    match kind {
        Kind::User { text, images } => {
            let picture = |(i, thumb): (usize, &Option<String>)| {
                let name = thumb.as_deref().map_or_else(String::new, picture_name);
                let image = thumb
                    .as_ref()
                    .and_then(|data| c.image(app.pictures.as_deref(), &name, data));
                let small = thumbnail(ui, image.as_ref().map(rune::Image::pixels), &PICTURE);
                match (image, thumb.clone()) {
                    (Some(_), Some(thumb)) => small
                        .key(format!("sent-{id}-{i}"))
                        .on_press(move |a: &mut App| a.view_sent(&name, &thumb)),
                    _ => small,
                }
            };
            let pictures = images.iter().enumerate().map(picture).collect();
            m.on(ui, bubble(ui, text, pictures, waiting), "said", &[])
        }
        Kind::Peer { from, body } => {
            let row = format!("peer-{id}");
            let open = m.open(c, &row, false);
            let head = peer_head(ui, from, text::first_line(body), open);
            let folds = [(&*row, false)];
            let body = open.then(|| {
                m.in_prose(body, "body", &folds, |seek| {
                    small_prose::<App>(ui, &body.as_str().into(), seek, App::copy, app.links())
                })
            });
            peer_card(ui, toggles(head, row), body)
        }
        Kind::Reply { text, streaming } => m.in_prose(text, "reply", &[], |seek| {
            let shelf = c.pictures.clone();
            let pictures = move |source: &str| shelf.get(source);
            let flip = move |a: &mut App, block| a.toggle_row(&unwrap_row(id, block));
            let code = CodeActions {
                copy: App::copy,
                unwrapped: c.unwrapped(id),
                flip: Some(Rc::new(flip)),
            };
            prose(
                ui,
                text,
                *streaming,
                seek,
                pictures,
                App::view_picture,
                code,
                app.links(),
            )
        }),
        Kind::Thought(t) => {
            let row = format!("thought-{id}");
            let open = m.open(c, &row, false);
            let head = disclosure(ui, Some(&BRAIN), &thought_label(t), open);
            let mut parts = vec![toggles(head, row.clone())];
            if open {
                let words = thought(ui, &t.text);
                parts.push(nest(ui, [m.on(ui, words, "thought", &[(&row, false)])]));
            }
            stack(parts)
        }
        Kind::Work(steps) => work(ui, c, id, steps, m),
        Kind::Output(out) => m.on(ui, code_block(ui, out, App::copy), "output", &[]),
        Kind::Answers(pairs) => {
            let pairs = pairs.iter().map(|(q, a)| (q.as_str(), a.as_str()));
            m.on(ui, answers_card(ui, pairs), "answers", &[])
        }
        Kind::Note { text, error } => {
            let line = m.on(ui, event_line(ui, text, *error), "note", &[]);
            let Some(url) = text::web_address(text) else {
                return line;
            };
            let url = url.to_owned();
            let open = link_button(ui, "Open")
                .key("open-link")
                .on_press(move |a: &mut App, tx: &mut Tx| a.open_url(&url, tx));
            event_with(line, open)
        }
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

fn work(ui: &Ui, c: &Conversation, id: u64, steps: &[Step], m: &Marks) -> El {
    let row = format!("work-{id}");
    let open = m.open(c, &row, false);
    let calls = steps.iter().filter_map(|s| match s {
        Step::Call(call) => Some(call),
        Step::Thought(_) => None,
    });
    let label = match summary(calls) {
        label if label.is_empty() => "Thought".into(),
        label => label,
    };
    let mut parts = vec![toggles(disclosure(ui, None, &label, open), row.clone())];
    if open {
        let step = |(i, s): (usize, &Step)| match s {
            Step::Thought(t) if t.text.is_empty() => Vec::new(),
            Step::Thought(t) => {
                let part = format!("thought-{i}");
                let words = thought_step(ui, &t.text);
                vec![m.on(ui, words, &part, &[(&row, false)])]
            }
            Step::Call(call) => tool(ui, c, call, &row, m),
        };
        parts.push(nest(ui, steps.iter().enumerate().flat_map(step)));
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

fn tool(ui: &Ui, c: &Conversation, call: &Call, work: &str, m: &Marks) -> Vec<El> {
    let row = format!("call-{}", call.id);
    let at_first = match &call.detail {
        Detail::Diff(d) => Conversation::opens_small(d.lines.len()),
        _ => false,
    };
    let open = m.open(c, &row, at_first);
    let line = ToolLine {
        icon: tool_icon(&call.name),
        name: &tool_label(&call.name),
        arg: &call.arg,
        changes: call.changes(),
        verdict: call.verdict.map(Verdict::word),
        trouble: match call.state {
            CallState::Failed if call.verdict == Some(Verdict::Denied) => None,
            CallState::Failed => Some("Failed"),
            CallState::Stopped => Some("Stopped"),
            CallState::Running | CallState::Done => None,
        },
        open: call.opens().then_some(open),
    };
    let head = tool_row(ui, &line);
    let head = m.on(ui, head, &format!("{row}-head"), &[(work, false)]);
    if !call.opens() {
        return vec![head];
    }
    let (id, image, name) = (call.id.clone(), call.image, row.clone());
    let toggled = row.clone();
    let head = head.key(name).on_press(move |a: &mut App, _: &mut Tx| {
        a.toggle_row(&toggled);
        if image {
            a.want_result(&id);
        }
    });
    let mut parts = vec![head];
    if open {
        let folds = [(work, false), (&*row, at_first)];
        let detail = stack(tool_detail(ui, c, call));
        parts.push(m.on(ui, detail, &row, &folds));
    }
    parts
}

fn tool_detail(ui: &Ui, c: &Conversation, call: &Call) -> Vec<El> {
    let mut parts = Vec::new();
    match &call.detail {
        Detail::None => {}
        Detail::Diff(d) => parts.push(diff_block(ui, d)),
        Detail::Text(t) => parts.push(code_block(ui, t, App::copy)),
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
        parts.push(code_block(ui, &call.sub.join("\n"), App::copy));
    }
    if let Some(image) = c.pictures.get(&call.id) {
        let id = call.id.clone();
        parts.push(
            picture(image.pixels())
                .key(format!("picture-{id}"))
                .on_press(move |a: &mut App| a.view_picture(&id)),
        );
    }
    // A change that worked only says so.
    let said = matches!(call.detail, Detail::Diff(_) | Detail::Todos(_));
    let worth = !said || call.state == CallState::Failed;
    if worth && !call.result.trim().is_empty() {
        parts.push(code_block(
            ui,
            text::trim_blank_lines(&call.result),
            App::copy,
        ));
    }
    parts
}
