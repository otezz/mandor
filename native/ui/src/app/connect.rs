//! Which Mandor a phone talks to: asked for once, then kept in the system's credential store.

use anyhow::{Context as _, Result, bail};
use rune::credentials::Credentials;
use rune::edit::TextEdit;
use serde_json::json;

use super::{App, Msg};
use crate::api::Api;

/// What the credential store knows it by.
const SERVICE: &str = "com.otezz.mandor-native";

/// The page that asks for the address and the token.
#[derive(Default)]
pub struct Connecting {
    pub url: TextEdit,
    pub token: TextEdit,
    pub trouble: String,
    pub busy: bool,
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

    /// Connects to the Mandor of the last time, or asks which.
    pub(super) fn find_access(&self) {
        let link = self.link.clone();
        std::thread::spawn(move || link.post(Msg::Access(kept())));
    }

    pub(super) fn take_access(&mut self, access: Option<Access>) -> bool {
        match access {
            Some((url, token)) => {
                self.connecting = None;
                self.link.api = Some(Api::new(url, token, false));
                self.listen();
            }
            None => self.connecting = Some(Connecting::default()),
        }
        true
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
            let connect = || -> Result<()> {
                let api = Api::new(url.clone(), token.clone(), false);
                api.invoke("app_info", json!({}))?;
                Credentials::system()
                    .write(SERVICE, &url, token.as_bytes())
                    .context("It works, but can't be kept")
            };
            link.post(match connect() {
                Ok(()) => Msg::Access(Some((url, token))),
                Err(e) => Msg::NoAccess(format!("{e:#}")),
            });
        });
    }

    pub(super) fn no_access(&mut self, why: String) -> bool {
        let page = self.connecting.get_or_insert_default();
        page.busy = false;
        page.trouble = why;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
