//! Over the network with threads of its own: everywhere but in a browser.

use anyhow::{Result, anyhow};
use futures::{SinkExt as _, StreamExt as _};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::{
    self, Message,
    client::IntoClientRequest as _,
    http::{HeaderMap, HeaderValue},
};

use super::*;

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Whether Cloudflare Access answered instead of Mandor: it sends a browser to its sign-in page,
/// and says no to a wrong service token.
fn barred(status: u16, headers: &HeaderMap) -> bool {
    let sign_in = || {
        let to = headers.get("location")?.to_str().ok()?.split_once("://")?.1;
        let host = to.split(['/', '?', '#', ':']).next()?.to_lowercase();
        Some(host == "cloudflareaccess.com" || host.ends_with(".cloudflareaccess.com"))
    };
    let own = |names: &[&str]| names.iter().any(|name| headers.contains_key(*name));
    match status {
        300..=399 => sign_in().unwrap_or(false),
        401 => own(&["cf-access-aud", "cf-access-domain"]),
        403 => own(&["cf-access-aud", "cf-access-domain", "cf-ray"]),
        _ => false,
    }
}

/// That time for another computer that stays away, which may well be off.
const LONG_PAUSE: Duration = Duration::from_secs(15);

pub(super) struct Client(ureq::Agent);

impl Client {
    pub fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            // Mandor sends nobody elsewhere; a sign-in page would pass for its answer.
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(30)))
            .build();
        Self(agent.into())
    }

    pub async fn post(
        &self,
        what: &str,
        url: &str,
        headers: &[(&str, String)],
        body: Vec<u8>,
    ) -> Result<Reply, NoReply> {
        let post = self.0.post(url);
        let post = headers
            .iter()
            .fold(post, |post, (name, value)| post.header(*name, value));
        let failed = |e: ureq::Error| {
            log::warn!("{what}: {e}");
            NoReply {
                late: matches!(e, ureq::Error::Timeout(_)),
            }
        };
        let mut res = post.send(&body[..]).map_err(failed)?;
        let status = res.status().as_u16();
        let barred = barred(status, res.headers());
        let body = res.body_mut().with_config().limit(MOST).read_to_vec();
        Ok(Reply {
            status,
            barred,
            body: body.map_err(failed),
        })
    }
}

impl Api {
    fn look_again(&self) {
        if let Some(found) = self.inner.look_up.as_ref().and_then(|look| look()) {
            *self.inner.access.write().unwrap() = found;
        }
    }

    /// Runs the socket on its own thread and calls `on_event` there for each server event.
    /// Reconnects with a short backoff; `on_connect` runs after every (re)connect so the
    /// caller can reload state, since events are not replayed. `on_lost` runs whenever trying to
    /// connect fails, not when a connection that ends can be made again at once; for one of the
    /// `directs` also then, as only it can tell what goes on there.
    pub fn start_events(
        &self,
        on_event: impl Fn(Event) + Send + 'static,
        on_connect: impl Fn() + Send + 'static,
        on_lost: impl Fn(&anyhow::Error) + Send + 'static,
    ) {
        let api = self.clone();
        let mut input_rx = self
            .inner
            .input_rx
            .lock()
            .unwrap()
            .take()
            .expect("start_events runs once");
        std::thread::Builder::new()
            .name("mandor-ws".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("tokio runtime");
                rt.block_on(async move {
                    let nudge = &api.inner.nudge;
                    let up = |up| api.inner.up.store(up, Ordering::Relaxed);
                    let most = if api.inner.direct { LONG_PAUSE } else { PAUSE };
                    let mut pause = PAUSE;
                    while !api.closed() {
                        let began = Instant::now();
                        let connected = tokio::select! {
                            connected = connect(&api) => connected,
                            () = nudge.notified() => continue,
                        };
                        match connected {
                            Ok(ws) => {
                                pause = PAUSE;
                                up(true);
                                on_connect();
                                let ended = run_socket(ws, &api, &mut input_rx, &on_event).await;
                                up(false);
                                match &ended {
                                    Ok(()) => log::info!("socket closed"),
                                    Err(e) => log::warn!("socket error: {e:#}"),
                                }
                                if api.inner.direct && !api.closed() {
                                    on_lost(&anyhow!("the connection ended"));
                                }
                            }
                            Err(e) => {
                                log::warn!("can't connect: {e:#}");
                                on_lost(&e);
                                api.look_again();
                            }
                        }
                        tokio::select! {
                            () = tokio::time::sleep_until(began + pause) => {
                                pause = (pause * 2).min(most);
                            }
                            () = nudge.notified() => pause = PAUSE,
                        }
                    }
                });
            })
            .expect("spawn socket thread");
    }
}

async fn connect(api: &Api) -> Result<Socket> {
    let (base, token) = api.access();
    let ws_base = base
        .replacen("http://", "ws://", 1)
        .replacen("https://", "wss://", 1);
    let url = format!(
        "{ws_base}/ws?clientId={}&streams=shown",
        api.inner.client_id
    );
    let mut req = url.into_client_request()?;
    for (name, value) in api.credentials(&token) {
        req.headers_mut()
            .insert(name, HeaderValue::from_str(&value)?);
    }
    let connecting = tokio_tungstenite::connect_async(req);
    match tokio::time::timeout(PATIENCE, connecting).await? {
        Ok((ws, _)) => Ok(ws),
        Err(tungstenite::Error::Http(res)) if barred(res.status().as_u16(), res.headers()) => {
            Err(Barred.into())
        }
        Err(tungstenite::Error::Http(res)) if res.status().as_u16() == 401 => Err(Refused.into()),
        Err(e) => Err(e.into()),
    }
}

/// Passes events and input on until the connection ends.
async fn run_socket(
    ws: Socket,
    api: &Api,
    input_rx: &mut mpsc::UnboundedReceiver<String>,
    on_event: &impl Fn(Event),
) -> Result<()> {
    let (mut tx, mut rx) = ws.split();
    let mut ping = tokio::time::interval(PATIENCE);
    let mut heard = true;
    // When a sign of life that was asked for in haste has to be there.
    let mut due = None;
    loop {
        tokio::select! {
            msg = rx.next() => {
                let Some(msg) = msg else { return Ok(()) };
                heard = true;
                due = None;
                match msg? {
                    Message::Text(text) => {
                        let Ok(mut v) = serde_json::from_str::<Value>(&text) else { continue };
                        let name = v["event"].as_str().unwrap_or_default().to_owned();
                        on_event(Event { name, payload: v["payload"].take() });
                    }
                    Message::Close(_) => return Ok(()),
                    _ => {}
                }
            }
            () = api.inner.nudge.notified() => {
                if api.closed() {
                    return Ok(());
                }
                due = Some(Instant::now() + HASTE);
                tx.send(Message::Ping(Vec::new().into())).await?;
            }
            () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                return Err(anyhow!("no answer any more"));
            }
            Some(input) = input_rx.recv() => tx.send(Message::Text(input.into())).await?,
            _ = ping.tick() => {
                // A network that went away doesn't end the connection.
                if !std::mem::take(&mut heard) {
                    return Err(anyhow!("no answer any more"));
                }
                tx.send(Message::Ping(Vec::new().into())).await?;
            }
        }
    }
}
