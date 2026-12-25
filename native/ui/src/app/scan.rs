//! Reading the QR code that `mandor status` shows, instead of typing an address and a token.

use rune::edit::TextEdit;

use super::connect::whole_link;
use super::{App, Msg};

/// Gets the link that was read, or why there can't be one. Dropped when the user goes back.
pub type Found = Box<dyn FnOnce(Result<String, String>) + Send>;

/// What the phone's program does for it: a screen with what the camera sees.
pub trait Scanner: Send + Sync {
    /// Asks for the camera if need be.
    fn scan(&self, found: Found);
}

/// Whether a code holds what the app can connect with, so that the scanner can pass over others.
pub fn is_mandors(code: &str) -> bool {
    code.starts_with("http") && whole_link(code).is_some()
}

impl App {
    pub(crate) fn on_scanner(&mut self, scanner: &'static dyn Scanner) {
        self.scanner = Some(scanner);
    }

    pub fn can_scan(&self) -> bool {
        self.scanner.is_some()
    }

    pub fn scan(&mut self) {
        let Some(scanner) = self.scanner else { return };
        let link = self.link.clone();
        scanner.scan(Box::new(move |found| link.post(Msg::Scanned(found))));
    }

    /// Connects right away. The page may be closed by now, and then nothing was asked for.
    pub(super) fn scanned(&mut self, found: Result<String, String>) -> bool {
        let Some(page) = self.connecting.as_mut().filter(|p| !p.busy) else {
            return false;
        };
        match found {
            Ok(link) => {
                page.url = TextEdit::new(link);
                self.connect();
            }
            Err(why) => page.trouble = why,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mandors_own_codes_count() {
        assert!(is_mandors("http://192.168.1.5:7420/?token=abc"));
        assert!(is_mandors("https://mandor.example.com/?token=abc"));
        for other in [
            "",
            "https://example.com/",
            "https://example.com/?token=",
            "WIFI:S:home;;",
            "/?token=abc",
        ] {
            assert!(!is_mandors(other), "{other}");
        }
    }

    #[test]
    fn a_scanned_link_is_tried_at_once_and_trouble_is_told() {
        let mut app = App::new(None);
        assert!(!app.scanned(Ok("https://a.example.com/?token=t".into())));
        assert!(app.connecting.is_none());
        app.change_access();
        assert!(app.scanned(Err("No camera".into())));
        assert_eq!(app.connecting.as_ref().unwrap().trouble, "No camera");
        // Refused before anything is sent: this one would travel unencrypted.
        app.scanned(Ok("http://8.8.8.8/?token=t".into()));
        let page = app.connecting.as_ref().unwrap();
        assert_eq!(
            (&*page.url.text, &*page.token.text),
            ("http://8.8.8.8", "t")
        );
        assert!(page.trouble.contains("https"));
    }
}
