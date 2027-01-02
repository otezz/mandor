//! Over the network from a page that comes from the same Mandor: the browser adds the cookie
//! that lets it in.

use anyhow::{Result, anyhow};
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use futures::{FutureExt as _, StreamExt as _, future::Either};
use js_sys::futures::JsFuture;
use js_sys::wasm_bindgen::{JsCast as _, JsValue, closure::Closure};
use rune::time::Instant;
use serde_json::Value;
use tokio::sync::mpsc;
use web_sys::{Headers, MessageEvent, RequestInit, RequestRedirect, Response, WebSocket};

use super::*;
use crate::task;

pub(super) struct Client;

impl Client {
    pub fn new() -> Self {
        Self
    }

    pub async fn post(
        &self,
        what: &str,
        url: &str,
        headers: &[(&str, String)],
        body: Vec<u8>,
    ) -> Result<Reply, NoReply> {
        let asking = std::pin::pin!(ask(url, headers, &body));
        let late = std::pin::pin!(task::sleep(Duration::from_secs(30)));
        match futures::future::select(asking, late).await {
            Either::Left((Ok(reply), _)) => Ok(reply),
            Either::Left((Err(e), _)) => {
                log::warn!("{what}: {e:?}");
                Err(NoReply { late: false })
            }
            Either::Right(_) => Err(NoReply { late: true }),
        }
    }
}

async fn ask(url: &str, headers: &[(&str, String)], body: &[u8]) -> Result<Reply, JsValue> {
    let window = web_sys::window().ok_or("no window")?;
    let own = Headers::new()?;
    for (name, value) in headers {
        own.set(name, value)?;
    }
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_headers_headers(&own);
    init.set_body(&js_sys::Uint8Array::from(body).into());
    // Mandor sends nobody elsewhere, so it is the sign-in page of what is in front of it.
    init.set_redirect(RequestRedirect::Manual);
    let answer = JsFuture::from(window.fetch_with_str_and_init(url, &init)).await?;
    let answer: Response = answer.dyn_into()?;
    let words = JsFuture::from(answer.text()?).await;
    let words = words.map(|words| words.as_string().unwrap_or_default());
    Ok(Reply {
        status: answer.status(),
        barred: answer.type_() == web_sys::ResponseType::Opaqueredirect,
        body: words.map(String::into_bytes).map_err(|e| {
            log::warn!("the answer ended early: {e:?}");
            NoReply { late: false }
        }),
    })
}

enum News {
    Open,
    Text(String),
    Closed,
}

/// Closes with it, and tells nothing more then.
struct Socket {
    ws: WebSocket,
    news: UnboundedReceiver<News>,
    _open: Closure<dyn FnMut()>,
    _text: Closure<dyn FnMut(MessageEvent)>,
    _closed: Closure<dyn FnMut()>,
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.ws.set_onopen(None);
        self.ws.set_onmessage(None);
        self.ws.set_onclose(None);
        let _ = self.ws.close();
    }
}

impl Socket {
    fn new(url: &str) -> Result<Self> {
        let ws = WebSocket::new(url).map_err(|e| anyhow!("{e:?}"))?;
        let (tx, news) = unbounded();
        let (opened, closed) = (tx.clone(), tx.clone());
        let open = Closure::<dyn FnMut()>::new(move || drop(opened.unbounded_send(News::Open)));
        let text = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
            if let Some(text) = e.data().as_string() {
                let _ = tx.unbounded_send(News::Text(text));
            }
        });
        let close = Closure::<dyn FnMut()>::new(move || drop(closed.unbounded_send(News::Closed)));
        ws.set_onopen(Some(open.as_ref().unchecked_ref()));
        ws.set_onmessage(Some(text.as_ref().unchecked_ref()));
        ws.set_onclose(Some(close.as_ref().unchecked_ref()));
        Ok(Self {
            ws,
            news,
            _open: open,
            _text: text,
            _closed: close,
        })
    }
}

impl Api {
    /// Calls `on_event` for each server event. Reconnects with a short backoff; `on_connect`
    /// runs after every (re)connect so the caller can reload state, since events are not
    /// replayed, and `on_lost` whenever trying to connect fails.
    pub fn start_events(
        &self,
        on_event: impl Fn(Event) + 'static,
        on_connect: impl Fn() + 'static,
        on_lost: impl Fn(&anyhow::Error) + 'static,
    ) {
        let api = self.clone();
        let input = self.inner.input_rx.lock().unwrap().take();
        let mut input = input.expect("start_events runs once");
        task::run(async move || {
            while !api.closed() {
                let began = Instant::now();
                match connect(&api).await {
                    Ok(socket) => {
                        api.inner.up.store(true, Ordering::Relaxed);
                        on_connect();
                        let ended = pass_on(socket, &api, &mut input, &on_event).await;
                        api.inner.up.store(false, Ordering::Relaxed);
                        if let Err(e) = ended {
                            log::warn!("socket error: {e:#}");
                        }
                    }
                    Err(e) => {
                        log::warn!("can't connect: {e:#}");
                        on_lost(&e);
                    }
                }
                let rest = std::pin::pin!(task::sleep(PAUSE.saturating_sub(began.elapsed())));
                let nudged = std::pin::pin!(api.inner.nudge.notified());
                futures::future::select(rest, nudged).await;
            }
        });
    }
}

async fn connect(api: &Api) -> Result<Socket> {
    let base = api.address().replacen("http", "ws", 1);
    let id = api.client_id();
    let mut socket = Socket::new(&format!("{base}/ws?clientId={id}&streams=shown"))?;
    let late = std::pin::pin!(task::sleep(PATIENCE));
    let opened = futures::future::select(socket.news.next(), late).await;
    if matches!(opened, Either::Left((Some(News::Open), _))) {
        return Ok(socket);
    }
    // A browser doesn't tell why; the answer to a question does.
    match api.invoke("app_info", json!({})).await {
        Err(why) => Err(why),
        Ok(_) => Err(anyhow!("the connection for events isn't let through")),
    }
}

/// Passes events and input on until the connection ends.
async fn pass_on(
    mut socket: Socket,
    api: &Api,
    input: &mut mpsc::UnboundedReceiver<String>,
    on_event: &impl Fn(Event),
) -> Result<()> {
    loop {
        futures::select_biased! {
            news = socket.news.next() => match news {
                Some(News::Text(text)) => {
                    let Ok(mut v) = serde_json::from_str::<Value>(&text) else { continue };
                    let name = v["event"].as_str().unwrap_or_default().to_owned();
                    on_event(Event { name, payload: v["payload"].take() });
                }
                Some(News::Open) => {}
                Some(News::Closed) | None => return Ok(()),
            },
            line = input.recv().fuse() => if let Some(line) = line {
                socket.ws.send_with_str(&line).map_err(|e| anyhow!("{e:?}"))?;
            },
            () = api.inner.nudge.notified().fuse() => {
                // A connection that ended unnoticed doesn't answer a question either.
                if api.closed() || !answers(api).await {
                    return Ok(());
                }
            }
        }
    }
}

async fn answers(api: &Api) -> bool {
    let asked = std::pin::pin!(api.invoke("app_info", json!({})));
    let late = std::pin::pin!(task::sleep(HASTE));
    let first = futures::future::select(asked, late).await;
    matches!(first, Either::Left((Ok(_), _)))
}
