//! What is different for the app as a page: the browser's Back, and notifications while the page
//! is closed.

use rune::Tx;

use super::App;
#[cfg(target_arch = "wasm32")]
use super::Msg;
#[cfg(target_arch = "wasm32")]
use crate::browser;
use crate::sessions::SessionRef;

/// Whether this browser rings for Mandor while the page is closed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Push {
    #[default]
    Unknown,
    On,
    Off,
    Insecure,
    /// An iPhone only offers it to a page on the home screen.
    HomeScreenFirst,
    Unsupported,
    Blocked,
    /// A phone needs an app that brings them.
    NoHelper,
    /// That app hasn't answered yet.
    Joining,
    /// On, but the phone's settings show none of this app.
    Muted,
}

impl Push {
    pub fn about(self) -> &'static str {
        match self {
            Self::Unknown => "Looking whether this browser can.",
            Self::On | Self::Off => {
                "Tells this device when a session needs you and nobody is at the computer."
            }
            Self::Insecure => "Needs a secure connection: open Mandor at an https:// address.",
            Self::HomeScreenFirst => {
                "First choose Share, then Add to Home Screen, and turn it on in the app from there."
            }
            Self::Unsupported => "This browser can't.",
            Self::Blocked => "Blocked for this page in the browser's own settings.",
            Self::NoHelper => {
                "Needs the app ntfy, from Google Play or F-Droid. It brings them here."
            }
            Self::Joining => "Waiting for the app that brings them.",
            Self::Muted => "Turned off for this app in the phone's own settings.",
        }
    }

    /// Whether it is on, where that can be changed.
    pub fn switch(self) -> Option<bool> {
        match self {
            Self::On | Self::Joining | Self::Muted => Some(true),
            Self::Off => Some(false),
            _ => None,
        }
    }
}

/// "Firefox on Android", from what a browser tells of itself.
#[cfg(any(target_arch = "wasm32", test))]
pub fn browser_name(agent: &str) -> String {
    // Most say that they are several: the first that fits is the one.
    let first = |known: &[(&str, &'static str)]| {
        let found = known.iter().find(|(sign, _)| agent.contains(sign));
        found.map(|(_, name)| *name)
    };
    let browser = first(&[
        ("Edg", "Edge"),
        ("OPR/", "Opera"),
        ("SamsungBrowser/", "Samsung Internet"),
        ("Firefox/", "Firefox"),
        ("FxiOS/", "Firefox"),
        ("CriOS/", "Chrome"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
        ("AppleWebKit/", "Safari"),
    ]);
    let system = first(&[
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Android", "Android"),
        ("Windows", "Windows"),
        ("Macintosh", "Mac"),
        ("Linux", "Linux"),
    ]);
    let browser = browser.unwrap_or("Browser");
    system.map_or_else(|| browser.to_owned(), |on| format!("{browser} on {on}"))
}

/// A change of `Push`, or why it can't be made.
type Changed = anyhow::Result<Push>;

/// An address that ends like this asks for a session: a notification's, or a link from another
/// Mandor.
const TOLD: &str = "#session=";

/// The page around the app.
pub struct Page {
    url: String,
    /// There is an entry in the browser's history for what Back would leave.
    entered: bool,
    /// The address still has the session it asked for, which a reload shouldn't go back to.
    asked: bool,
    pub push: Push,
}

impl App {
    /// The app is a page of a browser, at `url`.
    pub fn in_page(&mut self, url: String, touch: bool) {
        self.touch = touch;
        let (url, told) = match url.split_once(TOLD) {
            Some((url, id)) => (url.to_owned(), Some(id.to_owned())),
            None => (url, None),
        };
        self.page = Some(Page {
            url,
            entered: false,
            asked: told.is_some(),
            push: Push::Unknown,
        });
        if let Some(id) = told {
            self.open_told(&id);
        }
    }

    /// Keeps an entry in the browser's history as long as Back has something to do here.
    pub(super) fn follow_history(&mut self, tx: &mut Tx) {
        let wanted = self.is_narrow() && self.can_step_back();
        let Some(page) = &mut self.page else { return };
        if std::mem::take(&mut page.asked)
            && let Err(e) = tx.replace_url(&page.url)
        {
            log::warn!("the address stays as it is: {e}");
        }
        if wanted == page.entered {
            return;
        }
        page.entered = wanted;
        if !wanted {
            tx.history_back();
        } else if let Err(e) = tx.push_url(&page.url) {
            log::warn!("no entry for Back: {e}");
        }
    }

    /// The address changed: to a session's, or the browser went back, which took the entry away.
    pub fn address_changed(&mut self, url: &str, tx: &mut Tx) {
        let Some(page) = &mut self.page else { return };
        if let Some((_, id)) = url.split_once(TOLD) {
            page.asked = true;
            self.open_told(id);
            return self.follow_history(tx);
        }
        if !std::mem::take(&mut page.entered) || !(self.is_narrow() && self.can_step_back()) {
            return;
        }
        if self.nothing_over() {
            self.step_back(tx);
        } else {
            self.menu = None;
            self.context = None;
            self.viewing = None;
            self.renaming = None;
            self.text_menu = None;
            match self.picking.is_some() {
                true => self.picking = None,
                false => self.dialog = None,
            }
        }
        self.follow_history(tx);
    }

    /// Opens the session a notification was about, once it is known.
    pub fn open_told(&mut self, id: &str) {
        match self.find_told(id) {
            Some(at) => self.open(at),
            None => {
                self.told = Some(id.to_owned());
                self.load(None);
            }
        }
    }

    fn find_told(&self, id: &str) -> Option<SessionRef> {
        // Elsewhere Mandor passes other computers on, and theirs notify by themselves.
        let known = self.sections.iter();
        known
            .filter(|s| self.phone || s.place.machine.is_none())
            .flat_map(|s| s.list.sessions.iter().map(move |one| (s, one)))
            .find(|(_, one)| one.id == id)
            .map(|(s, one)| SessionRef {
                place: s.place.clone(),
                id: one.id.clone(),
            })
    }

    pub fn push(&self) -> Option<Push> {
        self.page.as_ref().map(|p| p.push)
    }

    pub(super) fn push_changed(&mut self, to: Changed) {
        let Some(page) = &mut self.page else { return };
        match to {
            Ok(push) => page.push = push,
            Err(e) => {
                if page.push == Push::Unknown {
                    // Only looked, which nobody asked for.
                    page.push = Push::Unsupported;
                    return log::warn!("notifications: {e:#}");
                }
                self.say_trouble(format!("Notifications: {e:#}"));
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn look_for_push(&self) {}

    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_push(&mut self, _: bool) {}

    #[cfg(target_arch = "wasm32")]
    pub(super) fn look_for_push(&self) {
        self.link
            .work(async |link, api| link.post(Msg::Push(browser::look(api).await)));
    }

    #[cfg(target_arch = "wasm32")]
    pub fn hear_notifications(&self) {
        let link = self.link.clone();
        browser::on_notification(move |id| link.post(Msg::OpenTold(id)));
    }

    #[cfg(target_arch = "wasm32")]
    pub fn set_push(&mut self, on: bool) {
        let asking = match on.then(browser::ask).transpose() {
            Ok(asking) => asking,
            Err(e) => return self.push_changed(Err(e)),
        };
        self.link.work(async move |link, api| {
            link.post(Msg::Push(match asking {
                Some(asking) => browser::turn_on(api, asking).await,
                None => browser::turn_off(api).await,
            }));
        });
    }

    /// After the list of `machine` was read.
    pub(super) fn open_told_before(&mut self, machine: Option<&str>) {
        let Some(id) = self.told.take() else { return };
        match self.find_told(&id) {
            Some(at) => self.open(at),
            // Once this Mandor's list is there, a session that isn't in it was closed. A phone
            // may still read those of other computers.
            None if self.phone || machine.is_some() => self.told = Some(id),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_is_named_with_what_it_runs_on() {
        let webkit = "AppleWebKit/605.1.15 (KHTML, like Gecko)";
        for (agent, name) in [
            (
                "Mozilla/5.0 (Android 16; Mobile; rv:146.0) Gecko/146.0 Firefox/146.0".to_owned(),
                "Firefox on Android",
            ),
            (
                format!("Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) {webkit}"),
                "Safari on iPhone",
            ),
            (
                format!("Mozilla/5.0 (X11; Linux x86_64) {webkit} Chrome/143.0 Safari/537.36"),
                "Chrome on Linux",
            ),
            (
                format!(
                    "Mozilla/5.0 (Windows NT 10.0) {webkit} Chrome/143.0 Safari/537.36 Edg/143"
                ),
                "Edge on Windows",
            ),
            (String::new(), "Browser"),
        ] {
            assert_eq!(browser_name(&agent), name);
        }
    }
}
