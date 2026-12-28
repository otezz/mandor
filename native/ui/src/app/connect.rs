//! Which Mandor a phone talks to: asked for once, then kept in the system's credential store.

use anyhow::{Result, anyhow, bail};
use rune::credentials::Credentials;
use rune::edit::TextEdit;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::settings::SettingsMsg;
use super::{App, Msg, computers};
use crate::api::{Api, Barred, Refused, ServiceToken, Unreachable};

/// What the credential store knows it by.
const SERVICE: &str = "com.otezz.mandor-native";

/// The page that asks for the address and the token.
#[derive(Default)]
pub struct Connecting {
    pub url: TextEdit,
    pub token: TextEdit,
    /// Cloudflare Access is in front of it, and wants a service token.
    pub guarded: bool,
    pub service_id: TextEdit,
    pub service_secret: TextEdit,
    pub trouble: String,
    pub busy: bool,
    /// There is a Mandor already, to go back to.
    pub changing: bool,
    pub whom: Whom,
    /// The secrets that there are already. They aren't shown, and stay when none are written.
    pub(super) saved: Option<(String, Option<ServiceToken>)>,
}

impl Connecting {
    pub fn has_token(&self) -> bool {
        self.saved.is_some()
    }

    pub fn has_service_secret(&self) -> bool {
        matches!(&self.saved, Some((_, Some(_))))
    }

    /// What is written, or else the saved one.
    fn secrets(&self) -> (String, &str) {
        let (token, service) = match &self.saved {
            Some((token, service)) => (token.as_str(), service.as_ref()),
            None => ("", None),
        };
        let written = |field: &str| !field.trim().is_empty();
        let token = match written(&self.token.text) {
            true => self.token.text.trim(),
            false => token,
        };
        let secret = match written(&self.service_secret.text) {
            true => &self.service_secret.text,
            false => service.map_or("", |s| &s.secret),
        };
        (token.to_owned(), secret)
    }

    /// The page for a Mandor that there is.
    pub(super) fn to(api: &Api) -> Self {
        let service = api.service_token();
        Self {
            url: TextEdit::new(api.address()),
            guarded: service.is_some(),
            service_id: TextEdit::new(service.map_or("", |s| &s.id)),
            saved: Some((api.token(), service.cloned())),
            ..Self::default()
        }
    }
}

/// Which computer the page is about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Whom {
    /// The Mandor that the phone talks to first.
    #[default]
    Main,
    /// Another one, to talk to directly.
    Another,
    /// Another one that there is already, by its id.
    Known(String),
}

/// What it takes to reach a Mandor.
#[derive(Clone, Serialize, Deserialize)]
pub struct Access {
    pub(super) url: String,
    token: String,
    service: Option<ServiceToken>,
}

/// The token and the service token as one secret.
#[derive(Serialize, Deserialize)]
struct Both {
    token: String,
    service_id: String,
    service_secret: String,
}

impl Access {
    /// Without a service token the secret is the token alone.
    fn secret(&self) -> Vec<u8> {
        let Some(service) = &self.service else {
            return self.token.clone().into_bytes();
        };
        let both = Both {
            token: self.token.clone(),
            service_id: service.id.clone(),
            service_secret: service.secret.clone(),
        };
        serde_json::to_vec(&both).unwrap_or_default()
    }

    pub(super) fn from_secret(url: String, secret: &[u8]) -> Option<Self> {
        if let Ok(both) = serde_json::from_slice::<Both>(secret) {
            let service = Some(ServiceToken {
                id: both.service_id,
                secret: both.service_secret,
            });
            let token = both.token;
            return Some(Self {
                url,
                token,
                service,
            });
        }
        let token = String::from_utf8(secret.to_vec()).ok()?;
        Some(Self {
            url,
            token,
            service: None,
        })
    }

    pub(super) fn api(self) -> Api {
        let api = Api::new(self.url, self.token, false).with_service_token(self.service);
        api.keep_to_directs();
        api
    }
}

/// What is written, also when it was copied with the name of its header before it.
fn service_token(id: &str, secret: &str) -> Result<ServiceToken> {
    let word = |typed: &str| -> Result<String> {
        let word = typed.rsplit(':').next().unwrap_or_default().trim();
        if word.is_empty() {
            bail!("Cloudflare Access needs both the client ID and the client secret.");
        }
        if !word.chars().all(|c| c.is_ascii_graphic()) {
            bail!("That is no service token of Cloudflare Access.");
        }
        Ok(word.to_owned())
    };
    Ok(ServiceToken {
        id: word(id)?,
        secret: word(secret)?,
    })
}

/// A host that is reached without leaving a network of the user's own.
fn is_private(host: &str) -> bool {
    use std::net::IpAddr;
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    match bare.parse() {
        Ok(IpAddr::V4(ip)) => {
            let [a, b, ..] = ip.octets();
            let tailnet = a == 100 && (64..128).contains(&b);
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || tailnet
        }
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
        }
        Err(_) => !bare.contains('.') || bare.ends_with(".local") || bare.ends_with(".ts.net"),
    }
}

/// The address and the token of a link that has both, as Mandor shows and copies it.
pub(super) fn whole_link(typed: &str) -> Option<(String, String)> {
    let (url, token) = typed.trim().split_once("/?token=")?;
    let token = token.split(['&', '#']).next()?;
    (!token.is_empty()).then(|| (url.to_owned(), token.to_owned()))
}

/// The address as it is used. A token never goes over the internet unencrypted.
fn address(typed: &str) -> Result<String> {
    let typed = typed.trim();
    let (scheme, rest) = match typed.split_once("://") {
        Some((scheme, rest)) => (scheme.to_lowercase(), rest),
        None => (String::new(), typed),
    };
    let rest = rest.trim_end_matches('/');
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty() || authority.contains(['@', ' ']) {
        bail!("That is no address of a Mandor.");
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.parse::<u16>().is_ok() => host,
        _ => authority,
    };
    match scheme.as_str() {
        "https" => {}
        "http" | "" if is_private(host) => return Ok(format!("http://{rest}")),
        "" => {}
        "http" => bail!("Use https: over the internet the token must be encrypted."),
        _ => bail!("The address starts with http or https."),
    }
    Ok(format!("https://{rest}"))
}

fn kept() -> Option<Access> {
    let kept = Credentials::system().read(SERVICE).ok()??;
    Access::from_secret(kept.account().to_owned(), kept.secret())
}

impl App {
    /// The app runs on a phone: Mandor is elsewhere, and there is no desktop around it.
    pub fn on_phone(&mut self) {
        self.phone = true;
        self.touch = true;
    }

    /// Whether it shows a demo, which has a clock of its own.
    pub fn is_made_up(&self) -> bool {
        self.clock_ms.is_some()
    }

    /// Connects to the Mandor of the last time, or asks which.
    pub(super) fn find_access(&self) {
        let link = self.link.clone();
        crate::task::run(async move || link.post(Msg::Access(kept(), None)));
    }

    pub(super) fn take_access(&mut self, access: Option<Access>, unkept: Option<String>) -> bool {
        match access {
            Some(access) => {
                self.keep_drafts();
                if self.address().is_some_and(|before| before != access.url) {
                    if let Some(before) = &self.link.api {
                        self.unsubscribe(before);
                    }
                    self.host.clear();
                }
                self.start_over();
                self.link.api = Some(access.api());
                self.listen();
                if let Some(why) = unkept {
                    self.say_trouble(why);
                }
            }
            None => self.connecting = Some(Connecting::default()),
        }
        true
    }

    /// Leaves the Mandor of before, with everything known of it.
    fn start_over(&mut self) {
        if let Some(api) = self.link.api.take() {
            api.close();
        }
        // Answers still on their way go to the old inbox, which nobody reads any more.
        let mut fresh = Self::new(None);
        fresh.link.waker = self.link.waker.clone();
        fresh.phone = self.phone;
        fresh.touch = self.touch;
        if let Some(device) = self.device {
            fresh.on_device(device);
        }
        fresh.scanner = self.scanner;
        fresh.camera = self.camera;
        fresh.colors = self.colors.take();
        fresh.color = self.color;
        fresh.told = self.told.take();
        fresh.sharing = self.sharing.take();
        fresh.pictures = self.pictures.take();
        fresh.kept = self.kept.take();
        fresh.zoom = self.zoom;
        fresh.filter = self.filter;
        fresh.copy_on_select = self.copy_on_select;
        fresh.focused = self.focused;
        fresh.host = std::mem::take(&mut self.host);
        fresh.themes = std::mem::take(&mut self.themes);
        fresh.theme = std::mem::take(&mut self.theme);
        fresh.fixed_theme = self.fixed_theme.take();
        // The session on screen the last time is known by now, or comes with the lists.
        fresh.current_before = self.current_before.take();
        fresh.split_before = std::mem::take(&mut self.split_before);
        *self = fresh;
    }

    /// Where the Mandor is that the phone talks to.
    pub fn address(&self) -> Option<String> {
        self.link.api.as_ref().map(Api::address)
    }

    /// What that computer is called, or its address while no name is known.
    pub fn main_name(&self) -> String {
        match self.host.is_empty() {
            true => self.address().unwrap_or_else(|| "Mandor".into()),
            false => self.host.clone(),
        }
    }

    /// Whether that computer is there, and otherwise what is wrong.
    pub fn main_state(&self) -> Result<(), String> {
        let up = self.link.api.as_ref().is_none_or(Api::is_up);
        match &self.trouble {
            Some(why) => Err(why.clone()),
            None if up => Ok(()),
            None => Err("Connecting".into()),
        }
    }

    pub(super) fn look_for_host(&self) {
        if self.phone {
            self.link.call("app_info", json!({}), |info| {
                let info = info.ok()?;
                let word = |key: &str| info[key].as_str().unwrap_or("").to_owned();
                Some(Msg::Settings(SettingsMsg::About {
                    version: word("version"),
                    host: word("host"),
                }))
            });
        }
    }

    /// Asks for another Mandor, or another token of this one.
    pub fn change_access(&mut self) {
        let page = self.link.api.as_ref().map(Connecting::to);
        self.connecting = Some(Connecting {
            changing: true,
            ..page.unwrap_or_default()
        });
    }

    /// Stays with the Mandor there is.
    pub fn keep_access(&mut self) {
        self.connecting = None;
    }

    /// Forgets the Mandor and its token.
    pub(super) fn forget_access(&mut self) {
        self.leave_device();
        self.forget_drafts();
        self.start_over();
        self.host.clear();
        self.current_before = None;
        self.split_before.clear();
        self.connecting = Some(Connecting::default());
        let link = self.link.clone();
        crate::task::run(async move || {
            let gone = Credentials::system().delete(SERVICE);
            if let Err(e) = gone.and(computers::forget()) {
                link.post(Msg::NoAccess(anyhow!(
                    "The token is still on this phone: {e}"
                )));
            }
        });
    }

    pub fn typed_address(&mut self) -> &mut TextEdit {
        &mut self.connecting.get_or_insert_default().url
    }

    pub fn typed_token(&mut self) -> &mut TextEdit {
        &mut self.connecting.get_or_insert_default().token
    }

    pub fn typed_service_id(&mut self) -> &mut TextEdit {
        &mut self.connecting.get_or_insert_default().service_id
    }

    pub fn typed_service_secret(&mut self) -> &mut TextEdit {
        &mut self.connecting.get_or_insert_default().service_secret
    }

    pub fn toggle_guarded(&mut self) {
        let page = self.connecting.get_or_insert_default();
        page.guarded = !page.guarded;
    }

    /// Tries what is written, and keeps it when it works.
    pub fn connect(&mut self) {
        let Some(page) = self.connecting.as_mut().filter(|p| !p.busy) else {
            return;
        };
        if let Some((url, token)) = whole_link(&page.url.text) {
            page.url = TextEdit::new(url);
            page.token = TextEdit::new(token);
        }
        let (token, secret) = page.secrets();
        let service = || {
            let id = &page.service_id.text;
            page.guarded.then(|| service_token(id, secret)).transpose()
        };
        let found = address(&page.url.text).and_then(|url| Ok((url, service()?)));
        let (url, service) = match found {
            Ok((url, Some(_))) if !url.starts_with("https:") => {
                page.trouble = "Cloudflare Access needs an address with https.".into();
                return;
            }
            Ok(found) => found,
            Err(e) => {
                page.trouble = e.to_string();
                return;
            }
        };
        let whom = page.whom.clone();
        if whom != Whom::Main && self.talks_to(&url, &whom) {
            let page = self.connecting.get_or_insert_default();
            page.trouble = computers::ALREADY.into();
            return;
        }
        let page = self.connecting.get_or_insert_default();
        page.busy = true;
        page.trouble.clear();
        let link = self.link.clone();
        crate::task::run(async move || {
            let api =
                Api::new(url.clone(), token.clone(), false).with_service_token(service.clone());
            let info = match api.invoke("app_info", json!({})).await {
                Ok(info) => info,
                Err(e) => return link.post(Msg::NoAccess(e)),
            };
            let access = Access {
                url,
                token,
                service,
            };
            if whom != Whom::Main {
                let host = info["host"].as_str().unwrap_or_default().to_owned();
                return link.post(Msg::Computer(whom, access, host));
            }
            let kept = Credentials::system().write(SERVICE, &access.url, &access.secret());
            let unkept = kept.err().map(|e| {
                log::warn!("{e}");
                "This phone can't keep the token, so it asks again next time.".to_owned()
            });
            link.post(Msg::Access(Some(access), unkept));
        });
    }

    pub(super) fn no_access(&mut self, why: &anyhow::Error) -> bool {
        let page = self.connecting.get_or_insert_default();
        page.busy = false;
        page.trouble = format!("{why:#}");
        // It shows as dots, so nobody could correct it.
        if why.is::<Refused>() {
            page.token.clear();
        }
        if why.is::<Unreachable>() {
            page.trouble =
                "This phone can't reach that address. Is the computer on, and does the address work from the network the phone is on?".into();
        }
        if why.is::<Barred>() {
            if page.guarded {
                page.trouble = "Cloudflare Access doesn't accept this service token.".into();
            }
            page.guarded = true;
            page.service_secret.clear();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_token_goes_and_another_trouble_leaves_it() {
        let mut app = App::new(None);
        app.change_access();
        let after = |app: &mut App, why| {
            *app.typed_token() = TextEdit::new("typed");
            app.no_access(&why);
            app.typed_token().text.clone()
        };
        assert_eq!(after(&mut app, Refused.into()), "");
        assert_eq!(after(&mut app, anyhow!("no route")), "typed");
    }

    #[test]
    fn cloudflare_access_makes_it_ask_for_a_service_token() {
        let mut app = App::new(None);
        app.change_access();
        app.no_access(&Barred.into());
        let page = app.connecting.as_mut().unwrap();
        assert!(page.guarded && page.trouble.contains("service token"));
        page.url = TextEdit::new("https://mandor.example.com");
        page.service_id = TextEdit::new("CF-Access-Client-Id: a.access");
        app.connect();
        let page = app.connecting.as_mut().unwrap();
        assert!(!page.busy && page.trouble.contains("both"));
        page.service_secret = TextEdit::new("s");
        page.url = TextEdit::new("http://desk:7420");
        app.connect();
        let page = app.connecting.as_ref().unwrap();
        assert!(!page.busy && page.trouble.contains("https"));
        app.no_access(&Barred.into());
        let page = app.connecting.as_ref().unwrap();
        assert!(page.trouble.contains("accept") && page.service_secret.text.is_empty());
        let found = service_token("CF-Access-Client-Id: a.access", " s ").unwrap();
        assert_eq!((&*found.id, &*found.secret), ("a.access", "s"));
        assert!(service_token("a b", "s").is_err());
    }

    #[test]
    fn secrets_that_arent_written_stay_as_they_are() {
        let service = service_token("a.access", "s").unwrap();
        let api = Api::new("https://a".into(), "own".into(), false);
        let mut page = Connecting::to(&api.with_service_token(Some(service)));
        assert!(page.token.text.is_empty() && page.service_secret.text.is_empty());
        assert!(page.has_token() && page.has_service_secret());
        assert_eq!(page.secrets(), ("own".into(), "s"));
        page.token = TextEdit::new(" new ");
        assert_eq!(page.secrets(), ("new".into(), "s"));
        page.service_secret = TextEdit::new("other");
        assert_eq!(page.secrets(), ("new".into(), "other"));
        assert_eq!(Connecting::default().secrets(), (String::new(), ""));
    }

    #[test]
    fn a_token_kept_before_there_were_service_tokens_still_works() {
        let old = Access::from_secret("https://a".into(), b"own").unwrap();
        assert!(old.token == "own" && old.service.is_none());
        assert_eq!(old.secret(), b"own");
        let service = service_token("a.access", "s").unwrap();
        let new = Access {
            service: Some(service.clone()),
            ..old
        };
        let back = Access::from_secret("https://a".into(), &new.secret()).unwrap();
        assert!(back.token == "own" && back.service == Some(service));
    }

    #[test]
    fn another_mandor_shows_nothing_of_the_one_before() {
        let mut app = App::new(Some(Api::new("http://a:1".into(), "t".into(), true)));
        app.on_phone();
        app.sections = crate::demo::app().sections;
        app.open(crate::demo::here("titles"));
        app.change_access();
        let page = app.connecting.as_ref().unwrap();
        assert!(page.changing && page.url.text == "http://a:1");
        app.keep_access();
        assert!(app.connecting.is_none() && app.current.is_some());

        let before = app.link.clone();
        app.change_access();
        app.start_over();
        before.post(Msg::Say("too late".into()));
        assert!(app.inbox.try_recv().is_err());
        assert!(app.phone && app.connecting.is_none() && app.address().is_none());
        assert!(app.current.is_none() && app.sections[0].list.sessions.is_empty());
    }

    #[test]
    fn a_whole_link_has_the_address_and_the_token() {
        let mut app = App::new(None);
        app.change_access();
        *app.typed_address() = TextEdit::new(" http://8.8.8.8:7420/?token=abc#session=x");
        app.connect();
        let page = app.connecting.as_ref().unwrap();
        assert_eq!(page.url.text, "http://8.8.8.8:7420");
        assert_eq!(page.token.text, "abc");
        assert!(!page.busy && !page.trouble.is_empty(), "nothing was sent");
        assert!(whole_link("192.168.1.5:7420").is_none());
    }

    #[test]
    fn a_token_only_travels_open_in_a_network_of_ones_own() {
        let ok = |typed: &str| address(typed).ok();
        assert_eq!(
            ok("192.168.1.5:7420").as_deref(),
            Some("http://192.168.1.5:7420")
        );
        assert_eq!(
            ok("http://100.100.1.2:7420/").as_deref(),
            Some("http://100.100.1.2:7420")
        );
        assert_eq!(ok("desk:7420").as_deref(), Some("http://desk:7420"));
        assert_eq!(
            ok("mandor.example.com").as_deref(),
            Some("https://mandor.example.com")
        );
        assert_eq!(ok("https://8.8.8.8").as_deref(), Some("https://8.8.8.8"));
        for bad in [
            "",
            "http://",
            "http://mandor.example.com",
            "http://8.8.8.8:7420",
            "ftp://desk",
            "http://desk@8.8.8.8",
        ] {
            assert_eq!(ok(bad), None, "{bad}");
        }
    }
}
