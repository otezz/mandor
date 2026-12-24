//! Which Mandor a phone talks to: asked for once, then kept in the system's credential store.

use anyhow::{Result, anyhow, bail};
use rune::credentials::Credentials;
use rune::edit::TextEdit;
use serde_json::json;

use super::{App, Msg};
use crate::api::{Api, Refused};

/// What the credential store knows it by.
const SERVICE: &str = "com.otezz.mandor-native";

/// The page that asks for the address and the token.
#[derive(Default)]
pub struct Connecting {
    pub url: TextEdit,
    pub token: TextEdit,
    pub trouble: String,
    pub busy: bool,
    /// There is a Mandor already, to go back to.
    pub changing: bool,
}

/// The address and the token.
type Access = (String, String);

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
    let token = String::from_utf8(kept.secret().to_vec()).ok()?;
    Some((kept.account().to_owned(), token))
}

impl App {
    /// The app runs on a phone: Mandor is elsewhere, and there is no desktop around it.
    pub fn on_phone(&mut self) {
        self.phone = true;
    }

    /// Whether it shows a demo, which has a clock of its own.
    pub fn is_made_up(&self) -> bool {
        self.clock_ms.is_some()
    }

    /// Connects to the Mandor of the last time, or asks which.
    pub(super) fn find_access(&self) {
        let link = self.link.clone();
        std::thread::spawn(move || link.post(Msg::Access(kept(), None)));
    }

    pub(super) fn take_access(&mut self, access: Option<Access>, unkept: Option<String>) -> bool {
        match access {
            Some((url, token)) => {
                self.keep_drafts();
                self.start_over();
                self.link.api = Some(Api::new(url, token, false));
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
        fresh.pictures = self.pictures.take();
        fresh.kept = self.kept.take();
        fresh.zoom = self.zoom;
        fresh.filter = self.filter;
        fresh.copy_on_select = self.copy_on_select;
        fresh.focused = self.focused;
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

    /// Asks for another Mandor, or another token of this one.
    pub fn change_access(&mut self) {
        self.connecting = Some(Connecting {
            url: TextEdit::new(self.address().unwrap_or_default()),
            changing: true,
            ..Connecting::default()
        });
    }

    /// Stays with the Mandor there is.
    pub fn keep_access(&mut self) {
        self.connecting = None;
    }

    /// Forgets the Mandor and its token.
    pub(super) fn forget_access(&mut self) {
        self.forget_drafts();
        self.start_over();
        self.current_before = None;
        self.split_before.clear();
        self.connecting = Some(Connecting::default());
        let link = self.link.clone();
        std::thread::spawn(move || {
            if let Err(e) = Credentials::system().delete(SERVICE) {
                link.post(Msg::NoAccess(anyhow!(
                    "The token is still in the keychain: {e}"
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

    /// Tries what is written, and keeps it when it works.
    pub fn connect(&mut self) {
        let Some(page) = self.connecting.as_mut().filter(|p| !p.busy) else {
            return;
        };
        let url = match address(&page.url.text) {
            Ok(url) => url,
            Err(e) => {
                page.trouble = e.to_string();
                return;
            }
        };
        page.busy = true;
        page.trouble.clear();
        let token = page.token.text.trim().to_owned();
        let link = self.link.clone();
        std::thread::spawn(move || {
            let api = Api::new(url.clone(), token.clone(), false);
            if let Err(e) = api.invoke("app_info", json!({})) {
                link.post(Msg::NoAccess(e));
                return;
            }
            let kept = Credentials::system().write(SERVICE, &url, token.as_bytes());
            let unkept = kept.err().map(|e| {
                log::warn!("{e}");
                "This phone can't keep the token, so it asks again next time.".to_owned()
            });
            link.post(Msg::Access(Some((url, token)), unkept));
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
