//! Notifications of a phone's app while it is closed. The phone's program gets them from the system;
//! the computers have to know where to send them.

use rune::Tx;
use serde::Deserialize;
use serde_json::{Value, json};

use super::page::Push;
use super::{App, Msg, Shown};
use crate::api::Api;

/// Of the links that Mandor opens.
pub const SCHEME: &str = "mandor";
const SESSION: &str = "mandor://session/";

/// What the phone's program does for them.
pub trait Device: Send + Sync {
    /// `None` while the system isn't ready.
    fn look(&self) -> Option<Registration>;
    /// Asks the user if need be. `key` is the first computer's.
    fn turn_on(&self, key: &str);
    fn turn_off(&self);
    /// The sessions on screen, about which the user needs no notification.
    fn showing(&self, sessions: &[String]);
    /// Has `told` called whenever `look` tells something else.
    fn on_change(&self, told: Box<dyn Fn() + Send>);
}

/// How it is on this phone.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Registration {
    /// There is an app that brings them.
    helper: bool,
    /// The phone's settings let this app show them.
    allowed: bool,
    /// The user turned them on.
    wanted: bool,
    /// Where computers send them, as `push_subscribe` takes it.
    subscription: Option<Value>,
    /// What the phone calls itself.
    device: Option<String>,
    /// Why it ended by itself.
    trouble: Option<String>,
    /// Tells one time from the next with the same reason.
    trouble_at: Option<u64>,
}

impl Registration {
    pub fn read(json: &str) -> Option<Self> {
        serde_json::from_str(json)
            .inspect_err(|e| log::warn!("{e}"))
            .ok()
    }

    fn push(&self) -> Push {
        match self {
            Self { helper: false, .. } => Push::NoHelper,
            Self { wanted: false, .. } => Push::Off,
            Self { allowed: false, .. } => Push::Muted,
            Self {
                subscription: None, ..
            } => Push::Joining,
            _ => Push::On,
        }
    }

    fn endpoint(&self) -> Option<&str> {
        self.subscription.as_ref()?["endpoint"].as_str()
    }
}

async fn subscribe(api: &Api, subscription: Value, name: Option<String>) -> anyhow::Result<()> {
    let args = json!({ "subscription": subscription, "name": name });
    api.invoke("push_subscribe", args).await?;
    Ok(())
}

impl App {
    pub(crate) fn on_device(&mut self, device: &'static dyn Device) {
        let link = self.link.clone();
        device.on_change(Box::new(move || link.post(Msg::Device)));
        self.registered = device.look();
        self.device = Some(device);
    }

    /// Whether this phone gets them; `None` where that can't be, as on an iPhone.
    pub fn phone_push(&self) -> Option<Push> {
        self.device?;
        Some(self.registered.as_ref().map_or(Push::Unknown, |r| r.push()))
    }

    pub(super) fn device_changed(&mut self) -> bool {
        let Some(new) = self.device.and_then(|d| d.look()) else {
            return false;
        };
        let old = self.registered.replace(new.clone());
        if old.as_ref() == Some(&new) {
            return false;
        }
        // What is known from the start was said back then.
        let fresh = old.as_ref().is_some_and(|o| o.trouble_at != new.trouble_at);
        let old = old.unwrap_or_default();
        if let Some(why) = new.trouble.filter(|_| fresh) {
            self.say_trouble(why);
        }
        let before = old.endpoint();
        let changed = before
            != new
                .subscription
                .as_ref()
                .and_then(|s| s["endpoint"].as_str());
        for api in self.apis() {
            if let Some(before) = before.filter(|_| changed) {
                unsubscribe(&api, before);
            }
            self.subscribe(api);
        }
        true
    }

    /// Of each computer that this phone talks to by itself.
    fn apis(&self) -> Vec<Api> {
        let others = self.computers.iter().map(|c| c.api());
        self.link.api.iter().chain(others).cloned().collect()
    }

    /// Tells a computer where to send them. Mandor may forget it, so that is done on each connection.
    pub(super) fn subscribe(&self, api: Api) {
        let registered = self.registered.as_ref().filter(|r| r.wanted);
        let Some(to) = registered.and_then(|r| r.subscription.clone()) else {
            return;
        };
        let name = registered.and_then(|r| r.device.clone());
        crate::task::run(async move || {
            if let Err(e) = subscribe(&api, to, name).await {
                log::warn!("{} can't notify this phone: {e:#}", api.address());
            }
        });
    }

    /// A computer that the phone won't talk to any more shouldn't notify it either.
    pub(super) fn unsubscribe(&self, api: &Api) {
        if let Some(endpoint) = self.registered.as_ref().and_then(|r| r.endpoint()) {
            unsubscribe(api, endpoint);
        }
    }

    pub fn set_phone_push(&mut self, on: bool) {
        let Some(device) = self.device else { return };
        if !on {
            // `device_changed` tells the computers.
            return device.turn_off();
        }
        self.link.work(async move |link, api| {
            let key = api.invoke("push_public_key", json!({})).await;
            match key {
                Ok(key) => device.turn_on(key.as_str().unwrap_or_default()),
                Err(e) => link.post(Msg::Trouble(format!("Notifications: {e:#}"))),
            }
        });
    }

    /// Which sessions need no notification while the app is on screen.
    pub(super) fn show_device(&mut self) {
        let Some(device) = self.device else { return };
        let there = self.shown == Shown::Session;
        let shown: Vec<_> = self.panes().iter().filter(|_| there).collect();
        if !shown.iter().map(|at| &at.id).eq(&self.on_device) {
            let ids: Vec<_> = shown.iter().map(|at| at.id.clone()).collect();
            device.showing(&ids);
            self.on_device = ids;
        }
    }

    /// Before the phone forgets every computer.
    pub(super) fn leave_device(&self) {
        for api in self.apis() {
            self.unsubscribe(&api);
        }
        if let Some(device) = self.device {
            device.turn_off();
        }
    }

    /// A notification was pressed: it leads to `mandor://session/<id>`.
    pub fn open_address(&mut self, url: &str, _: &mut Tx) {
        if let Some(id) = url.strip_prefix(SESSION) {
            self.open_told(id);
        }
    }
}

fn unsubscribe(api: &Api, endpoint: &str) {
    let (api, args) = (api.clone(), json!({ "endpoint": endpoint }));
    crate::task::run(async move || {
        if let Err(e) = api.invoke("push_unsubscribe", args).await {
            log::warn!("{} may go on notifying this phone: {e:#}", api.address());
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::demo;

    #[derive(Default)]
    struct Phone {
        now: Mutex<Registration>,
        showing: Mutex<Vec<Vec<String>>>,
        told: Mutex<Option<Box<dyn Fn() + Send>>>,
    }

    impl Device for Phone {
        fn look(&self) -> Option<Registration> {
            Some(self.now.lock().unwrap().clone())
        }
        fn turn_on(&self, _: &str) {}
        fn turn_off(&self) {
            self.is(Registration {
                helper: true,
                ..Registration::default()
            });
        }
        fn showing(&self, sessions: &[String]) {
            self.showing.lock().unwrap().push(sessions.to_vec());
        }
        fn on_change(&self, told: Box<dyn Fn() + Send>) {
            *self.told.lock().unwrap() = Some(told);
        }
    }

    impl Phone {
        fn is(&self, now: Registration) {
            *self.now.lock().unwrap() = now;
            self.told.lock().unwrap().as_ref().unwrap()();
        }
    }

    fn phone() -> (App, &'static Phone) {
        phone_that(Registration::default())
    }

    fn phone_that(is: Registration) -> (App, &'static Phone) {
        let phone: &Phone = Box::leak(Box::default());
        *phone.now.lock().unwrap() = is;
        let mut app = demo::app();
        app.on_phone();
        app.on_device(phone);
        (app, phone)
    }

    fn read(json: Value) -> Registration {
        Registration::read(&json.to_string()).unwrap()
    }

    #[test]
    fn the_switch_follows_the_phone() {
        let (mut app, phone) = phone();
        assert_eq!(app.phone_push(), Some(Push::NoHelper));
        let mut now = json!({ "helper": true, "allowed": true, "wanted": false });
        let mut is = |name: &str, value: Value| {
            now[name] = value;
            phone.is(read(now.clone()));
            app.poll(0.0, &mut Tx::default());
            app.phone_push().unwrap()
        };
        assert_eq!(is("helper", json!(true)), Push::Off);
        assert_eq!(is("wanted", json!(true)), Push::Joining);
        let to = json!({ "endpoint": "https://push.example/a", "keys": {} });
        assert_eq!(is("subscription", to), Push::On);
        assert_eq!(is("allowed", json!(false)), Push::Muted);
        assert_eq!(demo::app().phone_push(), None, "a desktop has none");
    }

    #[test]
    fn why_it_is_off_is_said_each_time_but_not_at_the_next_start() {
        let (mut app, phone) = phone();
        let off = |at: u64| {
            read(json!({
                "helper": true, "allowed": true, "wanted": false, "trouble": "No", "troubleAt": at,
            }))
        };
        for at in [1, 2] {
            app.said = None;
            phone.is(off(at));
            app.poll(0.0, &mut Tx::default());
            assert_eq!(app.said().unwrap().words, "No");
        }
        let (mut app, phone) = phone_that(off(2));
        phone.is(off(2));
        app.poll(0.0, &mut Tx::default());
        assert!(app.said().is_none());
    }

    #[test]
    fn the_phone_knows_which_session_is_open() {
        let (mut app, phone) = phone();
        app.open(demo::here("titles"));
        app.poll(0.0, &mut Tx::default());
        app.poll(0.0, &mut Tx::default());
        app.go_back();
        app.poll(0.0, &mut Tx::default());
        let told = phone.showing.lock().unwrap();
        assert_eq!(told.last(), Some(&vec![]));
        assert!(told.contains(&vec!["titles".to_owned()]));
    }

    #[test]
    fn a_pressed_notification_opens_its_session() {
        let (mut app, _) = phone();
        app.open_address("mandor://session/titles", &mut Tx::default());
        assert_eq!(app.current, Some(demo::here("titles")));
        app.open_address("mandor://else/config", &mut Tx::default());
        assert_eq!(app.current, Some(demo::here("titles")));
    }

    #[test]
    fn a_closed_session_isnt_waited_for() {
        let mut app = demo::app();
        app.open_address("mandor://session/gone", &mut Tx::default());
        app.open_told_before(Some("studio"));
        assert!(app.told.is_some(), "this computer's list tells");
        app.open_told_before(None);
        assert!(app.told.is_none());
        let (mut app, _) = phone();
        app.open_told("gone");
        app.open_told_before(None);
        assert!(app.told.is_some(), "another computer may have it");
    }
}
