//! One chat session: the conversation as a virtual list of messages and tool cards,
//! a composer, Stop, and permission prompts answered in place.

use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ListAlignment, ListState, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, list,
    prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use gpui_component::text::TextView;
use serde_json::{Value, json};

use crate::api::Api;
use crate::chat_model::{ChatModel, Item, PermState, ToolState};

const FG: u32 = 0xc6d0f5;
const FG_DIM: u32 = 0xa5adce;
const SURFACE: u32 = 0x3b3f52;
const BORDER: u32 = 0x51576d;
const ACCENT: u32 = 0x8caaee;
const RED: u32 = 0xe78284;
const GREEN: u32 = 0xa6d189;
const MONO: &str = "JetBrains Mono";
const RESULT_LINES: usize = 8;

pub struct ChatView {
    api: Api,
    id: String,
    model: ChatModel,
    list: ListState,
    input: Entity<TextareaState>,
    /// Live events that arrive before history and the snapshot have loaded.
    pending: Option<Vec<Value>>,
    error: Option<String>,
    _input_events: Subscription,
}

impl ChatView {
    pub fn new(api: Api, id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .submit_on_enter(true)
                .placeholder("Message claude (Enter sends, Shift+Enter for a new line)")
        });
        let sub = cx.subscribe_in(&input, window, |view, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                view.send(window, cx);
            }
        });
        let list = ListState::new(0, ListAlignment::Bottom, px(800.));
        list.set_follow_mode(gpui::FollowMode::Tail);
        let mut view = Self {
            api,
            id,
            model: ChatModel::default(),
            list,
            input,
            pending: Some(Vec::new()),
            error: None,
            _input_events: sub,
        };
        view.load(cx);
        if let Some(secs) = std::env::var("MANDOR_CHAT_STOP_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
        {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(secs))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    println!("STOP busy {}", view.model.busy);
                    view.stop(cx);
                });
            })
            .detach();
        }
        if let Ok(text) = std::env::var("MANDOR_CHAT_SEND") {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(4))
                    .await;
                let _ = this.update_in(cx, |view, window, cx| {
                    view.input
                        .update(cx, |input, cx| input.set_value(text, window, cx));
                    view.send(window, cx);
                    println!("SENT");
                });
            })
            .detach();
        }
        view
    }

    /// History from the transcript, then the backend's log, as syncChat in ui/app.js.
    fn load(&mut self, cx: &mut Context<Self>) {
        let (api, id) = (self.api.clone(), self.id.clone());
        let started = Instant::now();
        let task = cx.background_spawn(async move {
            let history = api.invoke("chat_history", json!({ "id": id }))?;
            let snap = api.invoke("chat_snapshot", json!({ "id": id })).ok();
            anyhow::Ok((history, snap))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                let fetched = started.elapsed();
                match result {
                    Ok((history, snap)) => {
                        let history = history.as_array().cloned().unwrap_or_default();
                        view.model.load_history(&history);
                        if let Some(snap) = snap.filter(|s| !s.is_null()) {
                            view.model
                                .apply_events(snap["events"].as_array().map_or(&[], |v| v));
                            view.model.busy = snap["busy"] == true;
                        }
                    }
                    Err(e) => view.error = Some(format!("Couldn't load the conversation: {e:#}")),
                }
                let held: Vec<Value> = view
                    .pending
                    .take()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|ev| ev["type"] != "stream_event")
                    .collect();
                view.model.apply_events(&held);
                view.model.take_changed();
                view.list.reset(view.model.items.len());
                view.list.scroll_to_end();
                println!(
                    "CHAT loaded {} items in {} ms, applied in {} ms",
                    view.model.items.len(),
                    fetched.as_millis(),
                    (started.elapsed() - fetched).as_millis()
                );
                cx.notify();
            });
        })
        .detach();
    }

    pub fn apply(&mut self, events: &[Value], cx: &mut Context<Self>) {
        if let Some(pending) = self.pending.as_mut() {
            pending.extend_from_slice(events);
            return;
        }
        let before = self.model.items.len();
        let was_busy = self.model.busy;
        self.model.apply_events(events);
        for ix in self.model.take_changed() {
            if ix < before {
                self.list.splice(ix..ix + 1, 1);
            }
        }
        let added = self.model.items.len() - before;
        if added > 0 {
            self.list.splice(before..before, added);
        }
        if was_busy != self.model.busy {
            println!("BUSY {} items {}", self.model.busy, self.model.items.len());
        }
        self.auto_answer(cx);
        cx.notify();
    }

    /// Test hook: MANDOR_CHAT_ANSWER=allow|deny answers each open permission prompt
    /// through the same path as the buttons.
    fn auto_answer(&mut self, cx: &mut Context<Self>) {
        let Ok(how) = std::env::var("MANDOR_CHAT_ANSWER") else {
            return;
        };
        let open: Vec<String> = self
            .model
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Permission {
                    request_id,
                    state: PermState::Open,
                    ..
                } => Some(request_id.clone()),
                _ => None,
            })
            .collect();
        for rid in open {
            println!("ANSWER {how} {rid}");
            self.answer(rid, how == "allow", cx);
        }
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.list.scroll_to_end();
        self.invoke("chat_send", json!({ "id": self.id, "text": text }), cx);
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.invoke(
            "chat_control",
            json!({ "id": self.id, "request": { "subtype": "interrupt" } }),
            cx,
        );
    }

    fn answer(&mut self, request_id: String, allow: bool, cx: &mut Context<Self>) {
        let Some(input) = self.model.answering(&request_id) else {
            return;
        };
        for ix in self.model.take_changed() {
            self.list.splice(ix..ix + 1, 1);
        }
        let response = if allow {
            json!({ "behavior": "allow", "updatedInput": input })
        } else {
            json!({ "behavior": "deny", "message": "The user denied this." })
        };
        self.invoke(
            "chat_permission",
            json!({ "id": self.id, "requestId": request_id, "response": response }),
            cx,
        );
        cx.notify();
    }

    fn invoke(&mut self, cmd: &'static str, args: Value, cx: &mut Context<Self>) {
        let api = self.api.clone();
        let task = cx.background_spawn(async move { api.invoke(cmd, args) });
        cx.spawn(async move |this, cx| {
            if let Err(e) = task.await {
                let _ = this.update(cx, |view, cx| {
                    view.error = Some(format!("{e:#}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn render_item(&self, ix: usize, entity: &Entity<Self>) -> AnyElement {
        let row = div().w_full().px(px(24.)).py(px(6.));
        match &self.model.items[ix] {
            Item::User(text) => row
                .flex()
                .justify_end()
                .child(
                    div()
                        .max_w(px(640.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(10.))
                        .bg(rgb(SURFACE))
                        .child(TextView::markdown(("u", ix), text.clone()).selectable(true)),
                )
                .into_any_element(),
            Item::Assistant { text, .. } => row
                .child(TextView::markdown(("a", ix), text.clone()).selectable(true))
                .into_any_element(),
            Item::Thinking(text) => row
                .text_color(rgb(FG_DIM))
                .italic()
                .text_size(px(12.))
                .child(first_lines(text, 3))
                .into_any_element(),
            Item::Note(text) => row
                .flex()
                .justify_center()
                .text_size(px(12.))
                .text_color(rgb(FG_DIM))
                .child(first_lines(text, RESULT_LINES))
                .into_any_element(),
            Item::Tool {
                name,
                arg,
                state,
                result,
            } => {
                let colour = match state {
                    ToolState::Pending => ACCENT,
                    ToolState::Done => GREEN,
                    ToolState::Error => RED,
                    ToolState::Stopped => FG_DIM,
                };
                row.child(
                    div()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .text_size(px(12.))
                        .font_family(MONO)
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .px(px(10.))
                                .py(px(5.))
                                .child(div().text_color(rgb(colour)).child(name.clone()))
                                .child(div().truncate().text_color(rgb(FG)).child(arg.clone())),
                        )
                        .when(!result.trim().is_empty(), |d| {
                            d.child(
                                div()
                                    .px(px(10.))
                                    .py(px(5.))
                                    .border_t_1()
                                    .border_color(rgb(BORDER))
                                    .text_color(rgb(FG_DIM))
                                    .child(first_lines(result, RESULT_LINES)),
                            )
                        }),
                )
                .into_any_element()
            }
            Item::Permission {
                request_id,
                title,
                detail,
                state,
                ..
            } => {
                let open = *state == PermState::Open;
                let status = match state {
                    PermState::Open => "",
                    PermState::Answering => "Answering...",
                    PermState::Allowed => "Allowed",
                    PermState::Denied => "Denied",
                    PermState::Cancelled => "Cancelled",
                };
                let button = |label: &'static str, allow: bool, bg: u32| {
                    let (entity, rid) = (entity.clone(), request_id.clone());
                    div()
                        .id(SharedString::from(format!("{label}-{request_id}")))
                        .px(px(14.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .bg(rgb(bg))
                        .text_color(rgb(0x232634))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(label)
                        .on_click(move |_, _, cx| {
                            entity.update(cx, |v, cx| v.answer(rid.clone(), allow, cx))
                        })
                };
                row.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .p(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(if open { 0xf4b45a } else { BORDER }))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title.clone()))
                        .when(!detail.is_empty(), |d| {
                            d.child(
                                div()
                                    .font_family(MONO)
                                    .text_size(px(12.))
                                    .text_color(rgb(FG_DIM))
                                    .child(first_lines(detail, RESULT_LINES)),
                            )
                        })
                        .child(if open {
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(button("Allow", true, GREEN))
                                .child(button("Deny", false, RED))
                                .into_any_element()
                        } else {
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(FG_DIM))
                                .child(status)
                                .into_any_element()
                        }),
                )
                .into_any_element()
            }
        }
    }
}

fn first_lines(text: &str, n: usize) -> String {
    let mut lines = text.lines();
    let mut out: Vec<&str> = lines.by_ref().take(n).collect();
    if lines.next().is_some() {
        out.push("...");
    }
    out.join("\n")
}

impl Focusable for ChatView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl Render for ChatView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let messages = list(self.list.clone(), move |ix, _, cx| {
            entity.read(cx).render_item(ix, &entity)
        })
        .size_full();
        let busy = self.model.busy;
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_color(rgb(FG))
            .text_size(px(14.5))
            .child(div().flex_1().min_h_0().child(messages))
            .when_some(self.error.clone(), |d, e| {
                d.child(
                    div()
                        .px(px(24.))
                        .text_size(px(12.))
                        .text_color(rgb(RED))
                        .child(e),
                )
            })
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(8.))
                    .px(px(24.))
                    .pt(px(6.))
                    .pb(px(14.))
                    .child(div().flex_1().child(Textarea::new(&self.input)))
                    .child(
                        div()
                            .id("chat-action")
                            .px(px(14.))
                            .py(px(7.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .bg(rgb(if busy { RED } else { ACCENT }))
                            .text_color(rgb(0x232634))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if busy { "Stop" } else { "Send" })
                            .on_click(cx.listener(move |view, _, window, cx| {
                                if view.model.busy {
                                    view.stop(cx);
                                } else {
                                    view.send(window, cx);
                                }
                            })),
                    ),
            )
    }
}
