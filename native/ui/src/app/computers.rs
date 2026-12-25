//! The other computers that a phone talks to. It has a connection of its own to each, so that they
//! stay in reach while another one is off.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use anyhow::{Context as _, Result};
use rune::credentials::{CredentialError, Credentials};
use rune::edit::TextEdit;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::connect::{Access, Connecting, Whom};
use super::{App, Msg, lost_words};
use crate::api::{Api, is_local};
use crate::sessions::{Machine, SessionList, SessionRef};

/// What the credential store knows them by.
const SERVICE: &str = "com.otezz.mandor-native.computers";
const ACCOUNT: &str = "all";

pub(super) const ALREADY: &str = "This phone already talks to that computer.";

/// How one of them is kept.
#[derive(Clone, Serialize, Deserialize)]
pub struct Kept {
    id: String,
    name: String,
    access: Access,
    /// The id and the address by which the phone's Mandor turned out to know the same computer.
    #[serde(rename = "relay")]
    listed_as: Option<(String, String)>,
}

pub struct Computer {
    kept: Kept,
    api: Api,
    up: bool,
    trouble: Option<String>,
}

/// How the connection to a computer is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Way {
    There,
    /// Not there, for this reason.
    Away(String),
    /// Not known yet.
    Trying,
}

#[derive(Default)]
pub struct Computers {
    all: Vec<Computer>,
    /// What the phone keeps is known, so it may be written over.
    known: bool,
    /// Which ones are the same is being found out, and whether to do so again after.
    comparing: Option<bool>,
    /// The addresses of those that are known not to be the same.
    differ: HashSet<(String, String)>,
}

/// What one of them may be the same as.
#[derive(Clone)]
enum Other {
    Main,
    Machine(Machine),
    Computer(String),
}

/// One of them by its id, another one, and whether these are the same; `None` if unknown.
pub struct Pair {
    id: String,
    other: Other,
    addresses: (String, String),
    same: Option<bool>,
}

impl Computer {
    pub fn id(&self) -> &str {
        &self.kept.id
    }

    pub fn name(&self) -> &str {
        &self.kept.name
    }

    pub(super) fn api(&self) -> &Api {
        &self.api
    }

    pub fn address(&self) -> &str {
        &self.kept.access.url
    }

    fn is(&self, m: &Machine) -> bool {
        let listed = self.kept.listed_as.as_ref();
        listed.is_some_and(|(id, url)| *id == m.id && *url == m.url)
    }
}

impl Computers {
    pub fn iter(&self) -> impl Iterator<Item = &Computer> {
        self.all.iter()
    }

    fn get(&mut self, id: &str) -> Option<&mut Computer> {
        self.all.iter_mut().find(|c| c.kept.id == id)
    }
}

/// What is still to be written, `None` when nothing is. The last one wins.
static TO_KEEP: Mutex<Option<Vec<u8>>> = Mutex::new(None);
/// Held while the credential store is used for this.
static KEEPING: Mutex<()> = Mutex::new(());

fn keep() -> Result<(), CredentialError> {
    let _alone = KEEPING.lock().unwrap();
    write()
}

fn write() -> Result<(), CredentialError> {
    let what = TO_KEEP.lock().unwrap().take();
    what.map_or(Ok(()), |bytes| {
        Credentials::system().write(SERVICE, ACCOUNT, &bytes)
    })
}

fn read() -> Result<Vec<Kept>> {
    let _alone = KEEPING.lock().unwrap();
    write()?;
    match Credentials::system().read(SERVICE)? {
        Some(kept) => serde_json::from_slice(kept.secret()).context("not a list of computers"),
        None => Ok(Vec::new()),
    }
}

/// Forgets all of them, with their tokens.
pub(super) fn forget() -> Result<(), CredentialError> {
    let _alone = KEEPING.lock().unwrap();
    *TO_KEEP.lock().unwrap() = None;
    Credentials::system().delete(SERVICE).map(drop)
}

/// A computer's name for itself, and the ids of what it has, which are made up at random.
type Marks = (String, HashSet<String>);

async fn marks(api: &Api, of: &Other) -> Result<Marks> {
    let ask = async |command: &'static str| match of {
        Other::Main => api.invoke(command, json!({})).await,
        Other::Computer(id) => api.invoke_on(Some(id), command, json!({})).await,
        Other::Machine(m) => {
            let args = json!({ "machine": m.id, "command": command, "args": {} });
            api.invoke("machine_invoke", args).await
        }
    };
    let (info, list) = (ask("app_info").await?, ask("session_list").await?);
    let list: SessionList = serde_json::from_value(list)?;
    let groups = list.groups.into_iter().map(|g| g.id);
    let ids = groups.chain(list.sessions.into_iter().map(|s| s.id));
    let host = info["host"].as_str().unwrap_or_default();
    Ok((host.to_owned(), ids.collect()))
}

/// Two computers can have the same name, but not the same sessions and groups as well.
fn same(a: &Marks, b: &Marks) -> Option<bool> {
    if a.0 != b.0 {
        return Some(false);
    }
    let known = !a.1.is_empty() && !b.1.is_empty();
    known.then(|| !a.1.is_disjoint(&b.1))
}

impl App {
    pub(super) fn load_computers(&self) {
        let link = self.link.clone();
        crate::task::run(async move || link.post(Msg::Computers(read())));
    }

    pub(super) fn take_computers(&mut self, kept: Result<Vec<Kept>>) -> bool {
        match kept {
            Ok(all) => {
                self.computers.known = true;
                for kept in all {
                    self.connect_to(kept);
                }
                self.set_machines()
            }
            Err(e) => {
                log::warn!("{e:#}");
                self.say_trouble("Can't read which other computers this phone knows.".into());
                true
            }
        }
    }

    /// Starts a connection, in place of the one there was to it.
    fn connect_to(&mut self, kept: Kept) {
        let Some(main) = &self.link.api else { return };
        let api = main.add_direct(&kept.id, kept.access.clone().api());
        let to = |msg: fn(Option<String>) -> Msg| {
            let (link, id) = (self.link.clone(), kept.id.clone());
            move || link.post(msg(Some(id.clone())))
        };
        let (events, losses) = (self.link.clone(), self.link.clone());
        let (from, lost) = (kept.id.clone(), kept.id.clone());
        api.start_events(
            move |ev| events.post(Msg::Server(Some(from.clone()), ev)),
            to(Msg::Connected),
            move |why| losses.post(Msg::Lost(Some(lost.clone()), lost_words(why))),
        );
        let address = kept.access.url.clone();
        let new = Computer {
            kept,
            api,
            up: false,
            trouble: None,
        };
        match self.computers.get(&new.kept.id) {
            Some(old) => {
                let old = std::mem::replace(old, new);
                if old.kept.access.url != address {
                    self.unsubscribe(&old.api);
                }
            }
            None => self.computers.all.push(new),
        }
    }

    fn keep_computers(&self) {
        if !self.computers.known {
            return;
        }
        let kept: Vec<_> = self.computers.iter().map(|c| &c.kept).collect();
        let Ok(bytes) = serde_json::to_vec(&kept) else {
            return;
        };
        *TO_KEEP.lock().unwrap() = Some(bytes);
        let link = self.link.clone();
        crate::task::run(async move || {
            if let Err(e) = keep() {
                log::warn!("{e}");
                let words = "This phone can't keep its other computers. It forgets the change.";
                link.post(Msg::Trouble(words.into()));
            }
        });
    }

    /// Every other computer: a phone's own ones, or those that Mandor passes things on to.
    pub(super) fn all_machines(&self) -> Vec<Machine> {
        if !self.phone {
            return self.machines.clone().unwrap_or_default();
        }
        let own = |c: &Computer| Machine {
            id: c.kept.id.clone(),
            name: c.kept.name.clone(),
            url: c.kept.access.url.clone(),
        };
        self.computers.iter().map(own).collect()
    }

    pub fn way_to(&self, c: &Computer) -> Way {
        match &c.trouble {
            _ if c.up => Way::There,
            None => Way::Trying,
            Some(why) => Way::Away(why.clone()),
        }
    }

    /// The computers that the phone's Mandor knows and the phone doesn't.
    pub fn not_added(&self) -> impl Iterator<Item = &Machine> {
        let own = |m: &&Machine| self.computers.iter().any(|c| c.is(m));
        self.machines.iter().flatten().filter(move |m| !own(m))
    }

    /// Reads anew what is open of the sessions that are `there`.
    pub(super) fn reconnect(&mut self, there: impl Fn(&SessionRef) -> bool) {
        self.reconnect_terminals(&there);
        self.reconnect_chats(&there);
    }

    fn reconnect_to(&mut self, id: &str) {
        self.reconnect(|at| at.place.machine.as_deref() == Some(id));
        self.report_viewing();
    }

    pub(super) fn reached(&mut self, id: &str) -> bool {
        // The connection may be another one by now.
        let Some(c) = self.computers.get(id).filter(|c| c.api.is_up()) else {
            return false;
        };
        c.up = true;
        c.trouble = None;
        let api = c.api.clone();
        self.subscribe(api);
        self.set_link(id, true, None);
        self.reconnect_to(id);
        self.compare();
        true
    }

    pub(super) fn lost(&mut self, id: &str, why: String) -> bool {
        let Some(c) = self.computers.get(id).filter(|c| !c.api.is_up()) else {
            return false;
        };
        c.up = false;
        let changed = c.trouble.as_ref() != Some(&why);
        c.trouble = Some(why.clone());
        self.set_link(id, false, Some(why)) || changed
    }

    /// Whether there is a connection to this address, other than the one that is asked about.
    pub(super) fn talks_to(&self, url: &str, whom: &Whom) -> bool {
        let other = |c: &&Computer| *whom != Whom::Known(c.kept.id.clone());
        let mut others = self.computers.iter().filter(other);
        self.address().as_deref() == Some(url) || others.any(|c| c.address() == url)
    }

    /// Asks for another computer to talk to directly.
    pub fn add_computer(&mut self) {
        self.connecting = Some(Connecting {
            changing: true,
            whom: Whom::Another,
            ..Connecting::default()
        });
    }

    /// The same for one that the phone's Mandor knows, by the address it has there.
    pub fn add_known(&mut self, url: &str) {
        self.add_computer();
        if let Some(page) = &mut self.connecting {
            // What the other computer calls itself would be the phone here.
            page.url = TextEdit::new(if is_local(url) { "" } else { url });
        }
    }

    pub fn change_computer(&mut self, id: &str) {
        let Some(c) = self.computers.get(id) else {
            return;
        };
        self.connecting = Some(Connecting {
            changing: true,
            whom: Whom::Known(id.to_owned()),
            ..Connecting::to(&c.api)
        });
    }

    pub(super) fn take_computer(&mut self, whom: Whom, access: Access, host: String) -> bool {
        // Not wanted any more.
        if self.connecting.as_ref().is_none_or(|p| p.whom != whom) {
            return false;
        }
        self.connecting = None;
        let id = match whom {
            Whom::Known(id) => id,
            _ => uuid::Uuid::new_v4().to_string(),
        };
        // Another address may be another computer.
        let before = self.computers.get(&id);
        let before = before.filter(|c| c.kept.access.url == access.url);
        let listed_as = before.and_then(|c| c.kept.listed_as.clone());
        let bare = access.url.split("://").last().unwrap_or_default();
        let name = if host.is_empty() { bare } else { &host }.to_owned();
        self.connect_to(Kept {
            id,
            name,
            access,
            listed_as,
        });
        if !self.computers.known {
            self.say_trouble("This phone can't keep it, so it asks again next time.".into());
        }
        self.keep_computers();
        self.set_machines()
    }

    /// Ends the connection to a computer. What is written for it comes back with it.
    pub(super) fn forget_computer(&mut self, id: &str) {
        let Some(i) = self.computers.all.iter().position(|c| c.kept.id == id) else {
            return;
        };
        let gone = self.computers.all.remove(i);
        self.unsubscribe(&gone.api);
        if let Some(api) = &self.link.api {
            api.drop_direct(id);
        }
        if let Some((listed, _)) = &gone.kept.listed_as {
            self.call_it(id, listed);
        }
        self.keep_computers();
        self.set_machines();
    }

    /// What was known of the computer `from` goes on as `to`.
    fn call_it(&mut self, from: &str, to: &str) {
        self.call_approvals(from, to);
        let is = |machine: &Option<String>| machine.as_deref() == Some(from);
        if self
            .sections
            .iter()
            .any(|s| s.place.machine.as_deref() == Some(to))
        {
            self.sections.retain(|s| !is(&s.place.machine));
        }
        for s in &mut self.sections {
            if is(&s.place.machine) {
                s.place.machine = Some(to.to_owned());
            }
        }
        let call = |at: &mut SessionRef| {
            if is(&at.place.machine) {
                at.place.machine = Some(to.to_owned());
            }
        };
        fn keys<T>(map: &mut HashMap<SessionRef, T>, call: &impl Fn(&mut SessionRef)) {
            let all = std::mem::take(map).into_iter();
            map.extend(all.map(|(mut at, x)| {
                call(&mut at);
                (at, x)
            }));
        }
        keys(&mut self.chats.open, &call);
        keys(&mut self.chats.drafts, &call);
        keys(&mut self.terminals.open, &call);
        keys(&mut self.own_names, &call);
        let on_the_way = self.chats.on_the_way.iter_mut().map(|(at, ..)| at);
        let adding = self.chats.adding.iter_mut().map(|(_, at)| at);
        let waiting = self.chats.waiting.iter_mut().map(|w| &mut w.at);
        self.current
            .iter_mut()
            .chain(&mut self.current_before)
            .chain(&mut self.split)
            .chain(&mut self.split_before)
            .chain(&mut self.chats.recent)
            .chain(on_the_way)
            .chain(adding)
            .chain(waiting)
            .for_each(call);
    }

    /// Finds out which of these computers are listed twice.
    pub(super) fn compare(&mut self) {
        if let Some(again) = &mut self.computers.comparing {
            *again = true;
            return;
        }
        let Some(main) = self.link.api.clone() else {
            return;
        };
        let own = &self.computers;
        let machines: Vec<_> = self.machines.iter().flatten().collect();
        let free = |m: &&&Machine| !own.iter().any(|c| c.is(m));
        let mut pairs = Vec::new();
        for (i, c) in own.all.iter().enumerate().filter(|(_, c)| c.up) {
            let mut others = Vec::new();
            if main.is_up() {
                others.push((Other::Main, main.address()));
                if !machines.iter().any(|m| c.is(m)) {
                    let free = machines.iter().filter(free);
                    others.extend(free.map(|&m| (Other::Machine(m.clone()), m.url.clone())));
                }
            }
            let before = own.all[..i].iter().filter(|c| c.up);
            others.extend(before.map(|c| {
                let other = Other::Computer(c.kept.id.clone());
                (other, c.address().to_owned())
            }));
            pairs.extend(others.into_iter().map(|(other, address)| Pair {
                id: c.kept.id.clone(),
                other,
                addresses: (c.address().to_owned(), address),
                same: None,
            }));
        }
        pairs.retain(|p| !own.differ.contains(&p.addresses));
        if pairs.is_empty() {
            return;
        }
        self.computers.comparing = Some(false);
        let link = self.link.clone();
        crate::task::run(async move || {
            let mut known = HashMap::new();
            let mut ask = async |other: &Other| -> Option<Marks> {
                let id = match other {
                    Other::Main => None,
                    Other::Machine(m) => Some(m.id.clone()),
                    Other::Computer(id) => Some(id.clone()),
                };
                if let Some(found) = known.get(&id) {
                    return Option::clone(found);
                }
                let found = marks(&main, other).await;
                let found = found.map_err(|e| log::warn!("{e:#}")).ok();
                known.insert(id, found.clone());
                found
            };
            for p in &mut pairs {
                let own = ask(&Other::Computer(p.id.clone())).await;
                if let Some(own) = own {
                    p.same = ask(&p.other).await.and_then(|other| same(&own, &other));
                }
            }
            link.post(Msg::Same(pairs));
        });
    }

    pub(super) fn take_same(&mut self, pairs: Vec<Pair>) -> bool {
        let again = self.computers.comparing.take() == Some(true);
        let mut changed = false;
        for p in pairs {
            // Either may have been changed or removed meanwhile.
            let c = self.computers.get(&p.id);
            let Some(c) = c.filter(|c| c.kept.access.url == p.addresses.0) else {
                continue;
            };
            match (p.same, p.other) {
                (Some(false), _) => drop(self.computers.differ.insert(p.addresses)),
                (Some(true), Other::Machine(m)) => {
                    c.kept.name.clone_from(&m.name);
                    c.kept.listed_as = Some((m.id.clone(), m.url));
                    self.call_it(&m.id, &p.id);
                    self.keep_computers();
                    self.set_machines();
                    self.reconnect_to(&p.id);
                    changed = true;
                }
                (Some(true), _) => {
                    self.forget_computer(&p.id);
                    self.say_trouble(ALREADY.into());
                    changed = true;
                }
                (None, _) => {}
            }
        }
        if again {
            self.compare();
        }
        changed
    }

    /// A phone with a connection to this computer, which doesn't connect by itself.
    #[cfg(test)]
    pub(super) fn pretend_computer(&mut self, id: &str, name: &str, api: Api) {
        self.on_phone();
        self.computers.comparing = Some(false);
        let main = self.link.api.as_ref().unwrap();
        main.keep_to_directs();
        let api = main.add_direct(id, api);
        let url = format!("https://{id}");
        let kept = Kept {
            id: id.into(),
            name: name.into(),
            access: Access::from_secret(url, b"t").unwrap(),
            listed_as: None,
        };
        self.computers.all.push(Computer {
            kept,
            api,
            up: false,
            trouble: None,
        });
        self.set_machines();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A phone that has a connection of its own to one computer, which its Mandor lists too.
    fn phone() -> App {
        let nowhere = || Api::new("http://127.0.0.1:9".into(), "t".into(), false);
        let mut app = App::new(Some(nowhere()));
        app.link.api.as_ref().unwrap().pretend_up(true);
        app.pretend_computer("own", "studio-host", nowhere());
        app.machines = Some(vec![machine("m1", "Studio"), machine("m2", "Attic")]);
        app.set_machines();
        app
    }

    fn machine(id: &str, name: &str) -> Machine {
        Machine {
            id: id.into(),
            name: name.into(),
            url: format!("http://{id}"),
        }
    }

    fn at(machine: &str, id: &str) -> SessionRef {
        let mut at = crate::demo::here(id);
        at.place.machine = Some(machine.into());
        at
    }

    fn found(app: &App, machine: &str) -> Vec<Pair> {
        let list = app.machines.iter().flatten();
        let m = list.clone().find(|m| m.id == machine).unwrap().clone();
        let addresses = ("https://own".into(), m.url.clone());
        vec![Pair {
            id: "own".into(),
            other: Other::Machine(m),
            addresses,
            same: Some(true),
        }]
    }

    fn listed(app: &App) -> Vec<&str> {
        let all = app.sections.iter();
        all.filter_map(|s| s.place.machine.as_deref()).collect()
    }

    fn connected(app: &mut App, up: bool) {
        app.computers.all[0].api.pretend_up(up);
        if up {
            app.reached("own");
        } else {
            app.lost("own", "gone".into());
        }
    }

    #[test]
    fn a_name_alone_does_not_make_two_computers_one() {
        let marks = |name: &str, ids: &[&str]| -> Marks {
            (name.into(), ids.iter().map(ToString::to_string).collect())
        };
        let a = marks("studio", &["1", "2"]);
        assert_eq!(same(&a, &marks("studio", &["2", "3"])), Some(true));
        assert_eq!(same(&a, &marks("studio", &["3"])), Some(false));
        assert_eq!(same(&a, &marks("attic", &["1"])), Some(false));
        assert_eq!(same(&a, &marks("studio", &[])), None);
    }

    fn offered(app: &App) -> Vec<&str> {
        app.not_added().map(|m| m.id.as_str()).collect()
    }

    #[test]
    fn a_phone_lists_its_own_computers_and_offers_the_others_once() {
        let mut app = phone();
        assert_eq!(
            (listed(&app), offered(&app)),
            (vec!["own"], vec!["m1", "m2"])
        );
        let pairs = found(&app, "m1");
        app.take_same(pairs);
        assert_eq!((listed(&app), offered(&app)), (vec!["own"], vec!["m2"]));
        let heading = app.sections[1].heading.as_ref().unwrap();
        assert_eq!(heading.name, "Studio");

        // At another address it can be another computer.
        app.machines.as_mut().unwrap()[0].url = "http://elsewhere".into();
        assert_eq!(offered(&app), ["m1", "m2"]);
        app.phone = false;
        app.set_machines();
        assert_eq!(listed(&app), ["m1", "m2"], "a desktop goes through Mandor");
    }

    #[test]
    fn a_computer_shows_once_in_the_settings() {
        let mut app = phone();
        let pairs = found(&app, "m1");
        app.take_same(pairs);
        app.open_settings();
        app.host = "desk".into();
        assert_eq!(app.main_name(), "desk");
        let env = rune::Env::new(true, 1.0);
        let mut rt = rune::Runtime::new(app, crate::views::root, (400.0, 3000.0), env);
        rt.frame(0.0);
        rt.frame(0.02);
        for (key, there) in [("own", true), ("m1", false), ("m2", true)] {
            let key = format!("computer-{key}");
            assert_eq!(rt.find(&key).is_some(), there, "{key}");
        }
        rt.click("change-own");
        rt.frame(0.02);
        assert!(rt.state.connecting.is_some());
    }

    #[test]
    fn what_is_written_waits_for_its_computer() {
        let mut app = phone();
        app.chats.drafts.entry(at("m1", "a")).or_default().text = TextEdit::new("unsent");
        let pairs = found(&app, "m1");
        app.take_same(pairs);
        assert_eq!(app.chats.drafts[&at("own", "a")].text.text, "unsent");
        app.forget_computer("own");
        assert_eq!(app.chats.drafts[&at("m1", "a")].text.text, "unsent");
        assert_eq!(listed(&app), [""; 0]);
        assert_eq!(offered(&app), ["m1", "m2"]);
    }

    #[test]
    fn what_waits_for_a_computer_that_is_gone_goes_to_no_other() {
        const OK: &str = "200 OK\r\nContent-Length: 4\r\n\r\nnull";
        let (main, heard) = crate::api::tests::answering(&[OK; 12]);
        let mut app = App::new(Some(Api::new(main, "t".into(), false)));
        let nowhere = Api::new("http://127.0.0.1:9".into(), "t".into(), false);
        app.pretend_computer("own", "studio-host", nowhere);
        app.machines = Some(vec![machine("m1", "Studio")]);
        let pairs = found(&app, "m1");
        app.take_same(pairs);
        app.current = Some(at("own", "a"));
        app.chats.draft.text = TextEdit::new("unsent");
        let ready = crate::conversation::Conversation::ready(crate::chat::ChatModel::new("", 0));
        app.put_conversation(at("own", "a"), ready);
        app.forget_computer("own");
        for place in ["own", "m1"] {
            let sent = futures::executor::block_on(app.link.api.as_ref().unwrap().invoke_on(
                Some(&place.to_owned()),
                "chat_send",
                json!({}),
            ));
            assert!(sent.is_err(), "{place}");
        }
        let asked: Vec<_> = heard.try_iter().collect();
        assert!(asked.iter().all(|a| !a.contains("chat_send")), "{asked:?}");
        app.settle_split();
        app.open(crate::demo::here("b"));
        assert_eq!(app.chats.draft.text.text, "");
        assert_eq!(app.chats.drafts[&at("m1", "a")].text.text, "unsent");
    }

    #[test]
    fn an_address_that_means_the_computer_itself_is_not_filled_in() {
        let mut app = phone();
        for (url, filled) in [
            ("http://localhost:7420", ""),
            ("http://127.0.0.1:7421", ""),
            (
                "https://attic.example.ts.net",
                "https://attic.example.ts.net",
            ),
        ] {
            app.add_known(url);
            assert_eq!(app.connecting.as_ref().unwrap().url.text, filled);
        }
    }

    #[test]
    fn a_phone_hears_a_computer_only_from_itself() {
        let mut app = phone();
        let pairs = found(&app, "m1");
        app.take_same(pairs);
        let note = |app: &App| app.sections[1].heading.clone().unwrap().note;
        connected(&mut app, true);
        assert_eq!(app.way_to(&app.computers.all[0]), Way::There);
        // One that is back already isn't lost.
        assert!(!app.lost("own", "late".into()));
        connected(&mut app, false);
        assert_eq!(note(&app), "Offline");
        for id in ["m1", "own"] {
            let link = json!({ "machine": id, "connected": true, "error": null });
            assert!(!app.on_event(None, "machine-link", &link));
        }
        assert_eq!(note(&app), "Offline");
        let away = Way::Away("gone".into());
        assert_eq!(app.way_to(&app.computers.all[0]), away);
    }

    #[test]
    fn a_computer_that_is_back_reads_only_its_chats_again() {
        let mut app = phone();
        for at in [at("own", "a"), at("other", "b")] {
            app.put_conversation(at.clone(), crate::conversation::Conversation::default());
            app.split.push(at);
        }
        app.current = Some(at("own", "a"));
        let reads = |app: &App, on: &str, id: &str| app.conversation_of(&at(on, id)).unwrap().reads;
        let before = (reads(&app, "own", "a"), reads(&app, "other", "b"));
        connected(&mut app, true);
        assert!(reads(&app, "own", "a") > before.0);
        assert_eq!(reads(&app, "other", "b"), before.1);
    }

    #[test]
    fn a_computer_at_another_address_has_to_be_known_again() {
        let mut app = phone();
        let pairs = found(&app, "m1");
        app.take_same(pairs);
        app.computers.comparing = Some(false);
        assert!(app.talks_to("https://own", &Whom::Another));
        assert!(!app.talks_to("https://own", &Whom::Known("own".into())));
        for (url, stays) in [("https://own", true), ("https://attic", false)] {
            app.change_computer("own");
            let access = Access::from_secret(url.into(), b"new").unwrap();
            app.take_computer(Whom::Known("own".into()), access, "studio-host".into());
            assert_eq!(
                app.computers.all[0].kept.listed_as.is_some(),
                stays,
                "{url}"
            );
        }
        assert!(app.computers.all.len() == 1 && app.connecting.is_none());
        let access = Access::from_secret("https://b".into(), b"t").unwrap();
        assert!(
            !app.take_computer(Whom::Another, access, String::new()),
            "cancelled"
        );
        app.link.api.as_ref().unwrap().close();
    }
}
