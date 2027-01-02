//! Notifications while the page is closed: the browser's push service brings them to `web/static/sw.js`.

use anyhow::{Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use js_sys::futures::JsFuture;
use js_sys::wasm_bindgen::{JsCast as _, JsValue, closure::Closure};
use js_sys::{JSON, Reflect, Uint8Array};
use serde_json::{Value, json};
use web_sys::{
    MessageEvent, Notification, NotificationPermission, PushSubscription,
    PushSubscriptionOptionsInit, ServiceWorkerContainer, ServiceWorkerRegistration, Window,
};

use crate::api::Api;
use crate::app::{Push, browser_name};

fn failed(e: JsValue) -> anyhow::Error {
    let words = e.dyn_ref::<js_sys::Error>().map(|e| e.message().into());
    anyhow!(words.unwrap_or_else(|| format!("{e:?}")))
}

fn window() -> Result<Window> {
    web_sys::window().ok_or_else(|| anyhow!("no window"))
}

fn has(object: &JsValue, name: &str) -> bool {
    Reflect::has(object, &name.into()).unwrap_or(false)
}

/// Whether media of this kind apply, as in CSS.
pub fn matches(window: &Window, media: &str) -> bool {
    let list = window.match_media(media).ok().flatten();
    list.is_some_and(|l| l.matches())
}

/// Workers exist only on a secure page.
fn workers(window: &Window) -> Option<ServiceWorkerContainer> {
    let navigator = window.navigator();
    has(&navigator, "serviceWorker").then(|| navigator.service_worker())
}

/// The worker opens the page it was registered from, so it has the same way in.
async fn registration(window: &Window) -> Result<ServiceWorkerRegistration> {
    let workers = workers(window).ok_or_else(|| anyhow!("this browser has no service workers"))?;
    let search = window.location().search().unwrap_or_default();
    let registering = workers.register(&format!("/sw.js{search}"));
    JsFuture::from(registering).await.map_err(failed)?;
    let ready = workers.ready().map_err(failed)?;
    let ready = JsFuture::from(ready).await.map_err(failed)?;
    Ok(ready.unchecked_into())
}

async fn subscription(r: &ServiceWorkerRegistration) -> Result<Option<PushSubscription>> {
    let push = r.push_manager().map_err(failed)?;
    let there = push.get_subscription().map_err(failed)?;
    let there = JsFuture::from(there).await.map_err(failed)?;
    Ok(there.dyn_into().ok())
}

async fn tell_mandor(api: &Api, subscription: &PushSubscription) -> Result<()> {
    let words = JSON::stringify(subscription).map_err(failed)?;
    let subscription: Value = serde_json::from_str(&String::from(words))?;
    let agent = window()?.navigator().user_agent().unwrap_or_default();
    let args = json!({ "subscription": subscription, "name": browser_name(&agent) });
    api.invoke("push_subscribe", args).await?;
    Ok(())
}

/// How it is now.
pub async fn look(api: &Api) -> Result<Push> {
    let window = window()?;
    if !window.is_secure_context() {
        return Ok(Push::Insecure);
    }
    // Only Apple's browsers on a phone or a tablet have it.
    let navigator = window.navigator();
    let standalone = Reflect::get(&navigator, &"standalone".into()).ok();
    if standalone.is_some_and(|s| s == false) && matches(&window, "(pointer: coarse)") {
        return Ok(Push::HomeScreenFirst);
    }
    if workers(&window).is_none() || !has(&window, "PushManager") || !has(&window, "Notification") {
        return Ok(Push::Unsupported);
    }
    if Notification::permission() == NotificationPermission::Denied {
        return Ok(Push::Blocked);
    }
    let Some(there) = subscription(&registration(&window).await?).await? else {
        return Ok(Push::Off);
    };
    // Mandor may have forgotten this device.
    tell_mandor(api, &there).await?;
    Ok(Push::On)
}

/// Asks the user. Browsers allow that only while a press is being handled.
pub fn ask() -> Result<js_sys::Promise> {
    let asking = Notification::request_permission().map_err(failed)?;
    Ok(asking.unchecked_into())
}

pub async fn turn_on(api: &Api, asking: js_sys::Promise) -> Result<Push> {
    let answer = JsFuture::from(asking).await.map_err(failed)?;
    if answer.as_string().as_deref() != Some("granted") {
        bail!("the browser didn't allow it");
    }
    let key = api.invoke("push_public_key", json!({})).await?;
    let key = URL_SAFE_NO_PAD.decode(key.as_str().unwrap_or_default())?;
    let options = PushSubscriptionOptionsInit::new();
    options.set_user_visible_only(true);
    options.set_application_server_key(&Uint8Array::from(key.as_slice()));
    let registration = registration(&window()?).await?;
    let push = registration.push_manager().map_err(failed)?;
    let subscribing = push.subscribe_with_options(&options).map_err(failed)?;
    let there = JsFuture::from(subscribing).await.map_err(failed)?;
    tell_mandor(api, there.unchecked_ref()).await?;
    Ok(Push::On)
}

pub async fn turn_off(api: &Api) -> Result<Push> {
    let registration = registration(&window()?).await?;
    if let Some(there) = subscription(&registration).await? {
        let args = json!({ "endpoint": there.endpoint() });
        api.invoke("push_unsubscribe", args).await?;
        let ending = there.unsubscribe().map_err(failed)?;
        JsFuture::from(ending).await.map_err(failed)?;
    }
    Ok(Push::Off)
}

/// Calls `open` with the session of each notification pressed while the page is there.
pub fn on_open(open: impl Fn(String) + 'static) {
    let Some(workers) = web_sys::window().and_then(|w| workers(&w)) else {
        return;
    };
    let hear = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
        let get = |name: &str| Reflect::get(&e.data(), &name.into()).ok()?.as_string();
        if get("type").as_deref() == Some("open-session")
            && let Some(id) = get("id")
        {
            open(id);
        }
    });
    workers.set_onmessage(Some(hear.as_ref().unchecked_ref()));
    // As long as the page.
    hear.forget();
}
