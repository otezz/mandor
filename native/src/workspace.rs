//! The window: a sidebar of groups and sessions kept live from server events, and
//! the active session's view beside it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
    rgb,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::Api;
use crate::chat_view::ChatView;
use crate::term;
use crate::term_view::{Shared, TermView};

/// What the socket thread tells the window.
pub enum UiMsg {
    /// The session list may have changed: fetch it again.
    Reload,
    Status {
        id: String,
        status: String,
    },
    Chat {
        id: String,
        events: Vec<Value>,
    },
}

/// Routes `pty-output` from the socket thread to each open terminal's emulator.
#[derive(Clone, Default)]
pub struct Router(Arc<Mutex<HashMap<String, Arc<Shared>>>>);

impl Router {
    pub fn get(&self, id: &str) -> Option<Arc<Shared>> {
        self.0.lock().unwrap().get(id).cloned()
    }

    pub fn connected(&self) {
        for shared in self.0.lock().unwrap().values() {
            shared.connected();
        }
    }

    fn insert(&self, id: String, shared: Arc<Shared>) {
        self.0.lock().unwrap().insert(id, shared);
    }
}

#[derive(Deserialize, Clone, Default)]
struct Group {
    id: String,
    name: String,
}

#[derive(Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    group_id: Option<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    live: bool,
    #[serde(default)]
    waiting: bool,
}

impl Session {
    fn label(&self) -> &str {
        if !self.name.is_empty() {
            &self.name
        } else {
            self.cwd.rsplit('/').next().unwrap_or(&self.cwd)
        }
    }
}

#[derive(Deserialize, Default)]
struct SessionList {
    #[serde(default)]
    groups: Vec<Group>,
    #[serde(default)]
    sessions: Vec<Session>,
}

const SIDEBAR_BG: u32 = 0x292c3c;
const BORDER: u32 = 0x414559;
const FG: u32 = 0xc6d0f5;
const FG_DIM: u32 = 0xa5adce;
const ROW_ACTIVE: u32 = 0x414559;
const ROW_HOVER: u32 = 0x353849;
const PANE_BG: u32 = 0x303446;

fn status_colour(s: &Session) -> Option<u32> {
    if s.waiting {
        return Some(0xe78284);
    }
    match s.status.as_str() {
        "needs-attention" => Some(0xf4b45a),
        "working" => Some(0x8caaee),
        _ => None,
    }
}

pub struct Workspace {
    api: Api,
    router: Router,
    groups: Vec<Group>,
    sessions: Vec<Session>,
    active: Option<String>,
    terms: HashMap<String, Entity<TermView>>,
    chats: HashMap<String, Entity<ChatView>>,
    focus: FocusHandle,
    reloading: bool,
    reload_again: bool,
}

impl Workspace {
    pub fn new(
        api: Api,
        router: Router,
        initial: Option<String>,
        mut msgs: UnboundedReceiver<UiMsg>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.spawn(async move |this, cx| {
            while let Some(msg) = msgs.next().await {
                let alive = this.update(cx, |ws, cx| match msg {
                    UiMsg::Reload => ws.reload(cx),
                    UiMsg::Chat { id, events } => {
                        if let Some(view) = ws.chats.get(&id) {
                            view.update(cx, |v, cx| v.apply(&events, cx));
                        }
                    }
                    UiMsg::Status { id, status } => {
                        if let Some(s) = ws.sessions.iter_mut().find(|s| s.id == id) {
                            println!("STATUS {} {status}", s.label());
                            s.status = status;
                            cx.notify();
                        }
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                if this.update(cx, |ws, cx| ws.report_viewing(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        // Test hook: open each session in turn, every MANDOR_CYCLE_SECS seconds.
        if let Some(secs) = std::env::var("MANDOR_CYCLE_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
        {
            cx.spawn(async move |this, cx| {
                for n in 0.. {
                    cx.background_executor()
                        .timer(Duration::from_secs(secs))
                        .await;
                    let alive = this.update(cx, |ws, cx| {
                        if let Some(s) = ws.sessions.get(n % ws.sessions.len().max(1)) {
                            println!("OPEN {} ({})", s.label(), s.kind);
                            ws.open(s.id.clone(), None, cx);
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        let mut ws = Self {
            api,
            router,
            groups: Vec::new(),
            sessions: Vec::new(),
            active: initial,
            terms: HashMap::new(),
            chats: HashMap::new(),
            focus: cx.focus_handle(),
            reloading: false,
            reload_again: false,
        };
        ws.reload(cx);
        ws
    }

    /// One `session_list` in flight at a time; a burst of events collapses into
    /// at most one more fetch.
    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.reloading {
            self.reload_again = true;
            return;
        }
        self.reloading = true;
        let api = self.api.clone();
        let started = std::time::Instant::now();
        let task = cx.background_spawn(async move {
            api.invoke("session_list", json!({}))
                .and_then(|v| Ok(serde_json::from_value::<SessionList>(v)?))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |ws, cx| {
                ws.reloading = false;
                match result {
                    Ok(list) => {
                        println!(
                            "SIDEBAR {} groups {} sessions in {} ms ({} ms since launch)",
                            list.groups.len(),
                            list.sessions.len(),
                            started.elapsed().as_millis(),
                            crate::STARTED.get().map_or(0, |t| t.elapsed().as_millis())
                        );
                        ws.groups = list.groups;
                        ws.sessions = list.sessions;
                        if let Some(id) = ws.active.clone()
                            && !ws.terms.contains_key(&id)
                        {
                            ws.open(id, None, cx);
                        }
                        cx.notify();
                    }
                    Err(e) => log::warn!("{e:#}"),
                }
                if std::mem::take(&mut ws.reload_again) {
                    ws.reload(cx);
                }
            });
        })
        .detach();
    }

    fn open(&mut self, id: String, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.iter().find(|s| s.id == id).cloned() else {
            return;
        };
        self.active = Some(id.clone());
        if session.kind == "terminal" && !self.terms.contains_key(&id) {
            let (wake_tx, wake_rx) = futures::channel::mpsc::unbounded();
            let shared = Shared::new(term::new_emulator(80, 24), wake_tx);
            self.router.insert(id.clone(), shared.clone());
            let (api, id2) = (self.api.clone(), id.clone());
            let view = cx.new(|cx| TermView::new(api, id2, shared, wake_rx, cx));
            self.terms.insert(id.clone(), view);
        }
        if let Some(window) = window {
            if let Some(view) = self.terms.get(&id) {
                window.focus(&view.read(cx).focus_handle(cx), cx);
            } else if let Some(view) = self.chats.get(&id) {
                window.focus(&view.read(cx).focus_handle(cx), cx);
            }
        }
        if session.status == "needs-attention" {
            let (api, id) = (self.api.clone(), id.clone());
            cx.background_spawn(async move { api.invoke("ack_attention", json!({ "id": id })) })
                .detach();
        }
        self.report_viewing(cx);
        cx.notify();
    }

    fn report_viewing(&self, cx: &mut Context<Self>) {
        if self.api.readonly() {
            return;
        }
        let api = self.api.clone();
        let ids: Vec<String> = self.active.iter().cloned().collect();
        cx.background_spawn(async move {
            if let Err(e) = api.invoke(
                "set_viewing",
                json!({ "clientId": api.client_id(), "ids": ids }),
            ) {
                log::warn!("{e:#}");
            }
        })
        .detach();
    }

    fn session_row(&self, s: &Session, cx: &mut Context<Self>) -> AnyElement {
        let active = self.active.as_deref() == Some(s.id.as_str());
        let dim = !s.live;
        let id = s.id.clone();
        div()
            .id(SharedString::from(s.id.clone()))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .py(px(5.))
            .mx(px(6.))
            .rounded(px(6.))
            .cursor_pointer()
            .when(active, |d| d.bg(rgb(ROW_ACTIVE)))
            .when(!active, |d| d.hover(|d| d.bg(rgb(ROW_HOVER))))
            .on_click(cx.listener(move |ws, _, window, cx| ws.open(id.clone(), Some(window), cx)))
            .child(
                div()
                    .size(px(6.))
                    .rounded(px(3.))
                    .flex_shrink_0()
                    .when_some(status_colour(s), |d, c| d.bg(rgb(c))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(if dim { FG_DIM } else { FG }))
                    .child(s.label().to_owned()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.))
                    .text_color(rgb(FG_DIM))
                    .child(match (s.kind.as_str(), s.status.as_str()) {
                        (_, "suspended") => "zz",
                        ("terminal", _) => ">_",
                        _ => "",
                    }),
            )
            .into_any_element()
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut sections: Vec<(&str, Vec<usize>)> = Vec::new();
        let mut shown = vec![false; self.sessions.len()];
        for g in &self.groups {
            let members: Vec<usize> = (0..self.sessions.len())
                .filter(|&i| self.sessions[i].group_id.as_deref() == Some(g.id.as_str()))
                .collect();
            members.iter().for_each(|&i| shown[i] = true);
            sections.push((&g.name, members));
        }
        sections.push((
            "Ungrouped",
            (0..shown.len()).filter(|&i| !shown[i]).collect(),
        ));
        let mut rows: Vec<AnyElement> = Vec::new();
        for (title, members) in sections.into_iter().filter(|(_, m)| !m.is_empty()) {
            rows.push(
                div()
                    .px(px(16.))
                    .pt(px(12.))
                    .pb(px(4.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(FG_DIM))
                    .truncate()
                    .child(title.to_owned())
                    .into_any_element(),
            );
            for i in members {
                rows.push(self.session_row(&self.sessions[i], cx));
            }
        }
        div()
            .id("sidebar")
            .w(px(240.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .pb(px(12.))
            .bg(rgb(SIDEBAR_BG))
            .border_r_1()
            .border_color(rgb(BORDER))
            .text_size(px(13.))
            .overflow_y_scroll()
            .children(rows)
    }

    /// A chat view needs the window for its text field, so it is made here, on
    /// first show, rather than in `open`.
    fn pane(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(id) = self.active.clone() else {
            return placeholder("Pick a session");
        };
        if let Some(view) = self.terms.get(&id) {
            return view.clone().into_any_element();
        }
        if !self.chats.contains_key(&id)
            && self.sessions.iter().any(|s| s.id == id && s.kind == "chat")
        {
            let api = self.api.clone();
            let view = cx.new(|cx| ChatView::new(api, id.clone(), window, cx));
            window.focus(&view.read(cx).focus_handle(cx), cx);
            self.chats.insert(id.clone(), view);
        }
        match self.chats.get(&id) {
            Some(view) => view.clone().into_any_element(),
            None if self.sessions.iter().any(|s| s.id == id) => placeholder("Opening..."),
            None => placeholder("Session not found"),
        }
    }
}

fn placeholder(text: &str) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(FG_DIM))
        .child(text.to_owned())
        .into_any_element()
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| {
            println!(
                "FIRST_FRAME {} ms since launch",
                crate::STARTED.get().map_or(0, |t| t.elapsed().as_millis())
            )
        });
        let pane = self.pane(window, cx);
        div()
            .size_full()
            .flex()
            .bg(rgb(PANE_BG))
            .text_color(rgb(FG))
            .track_focus(&self.focus)
            .child(self.sidebar(cx))
            .child(div().flex_1().min_w_0().h_full().child(pane))
    }
}

/// Socket-thread side: turn server events into terminal feeds and window messages.
pub fn route_event(
    name: &str,
    payload: &Value,
    api: &Api,
    router: &Router,
    ui: &UnboundedSender<UiMsg>,
    capture: &Mutex<Option<std::fs::File>>,
) {
    match name {
        "pty-output" => {
            let Some(id) = payload["id"].as_str() else {
                return;
            };
            let Some(shared) = router.get(id) else {
                return;
            };
            let b64 = payload["b64"].as_str().unwrap_or_default();
            use base64::Engine as _;
            match base64::engine::general_purpose::STANDARD.decode(b64) {
                Ok(bytes) => {
                    if let Some(f) = capture.lock().unwrap().as_mut() {
                        let _ = std::io::Write::write_all(f, &bytes);
                    }
                    shared.feed(&bytes, api, id);
                }
                Err(e) => log::warn!("bad pty-output: {e}"),
            }
        }
        "chat-event" => {
            if let (Some(id), Some(events)) = (payload["id"].as_str(), payload["events"].as_array())
            {
                let _ = ui.unbounded_send(UiMsg::Chat {
                    id: id.to_owned(),
                    events: events.clone(),
                });
            }
        }
        "session-status" => {
            if let (Some(id), Some(status)) = (payload["id"].as_str(), payload["status"].as_str()) {
                let _ = ui.unbounded_send(UiMsg::Status {
                    id: id.to_owned(),
                    status: status.to_owned(),
                });
            }
        }
        "store-update" | "session-started" | "pty-exit" | "chat-exit" => {
            let _ = ui.unbounded_send(UiMsg::Reload);
        }
        _ => {}
    }
}
