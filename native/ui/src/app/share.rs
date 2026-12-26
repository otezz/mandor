//! What another app of the phone shares, until the user chooses a session for it.

use std::path::Path;

use rune::FileHandle;

use super::compose::Held;
use super::terminals::TerminalMsg;
use super::{App, Msg, Shown, TERMINAL};
use crate::pictures::is_picture;
use crate::sessions::SessionRef;
use crate::typing::typed;

#[derive(Default)]
pub struct Shared {
    pub text: String,
    pub files: Vec<FileHandle>,
}

impl Shared {
    /// The title belongs to the text, which often has it already.
    pub fn new(title: Option<&str>, text: Option<&str>, files: Vec<FileHandle>) -> Self {
        let text = text.unwrap_or_default().trim();
        let title = title.map(str::trim).filter(|t| !t.is_empty());
        let text = match title {
            Some(title) if !text.is_empty() && !text.contains(title) => format!("{title}\n{text}"),
            Some(title) if text.is_empty() && files.is_empty() => title.to_owned(),
            _ => text.to_owned(),
        };
        Self { text, files }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.files.is_empty()
    }

    /// What it is, in a few words.
    pub fn words(&self) -> String {
        let files = match &self.files[..] {
            [] => return self.text.lines().next().unwrap_or_default().to_owned(),
            [one] => one.name().to_owned(),
            all if all.iter().all(pictured) => format!("{} pictures", all.len()),
            all => format!("{} files", all.len()),
        };
        match self.text.is_empty() {
            true => files,
            false => format!("{files} and a text"),
        }
    }
}

/// Other apps don't always give a picture a name that tells.
pub(super) fn pictured(file: &FileHandle) -> bool {
    let kind = file.mime().is_some_and(|m| m.starts_with("image/"));
    kind || is_picture(Path::new(file.name()))
}

impl App {
    /// Shows the sessions, to choose the one that gets this.
    pub fn share(&mut self, shared: Shared) {
        if shared.is_empty() {
            return self.say_trouble("There is nothing in it that Mandor can take".into());
        }
        if self.settings.is_some() {
            self.close_settings();
        }
        self.close_start();
        self.dialog = None;
        self.menu = None;
        self.context = None;
        self.viewing = None;
        self.picking = None;
        self.renaming = None;
        self.told = None;
        self.shown = Shown::List;
        self.sharing = Some(shared);
    }

    pub fn sharing(&self) -> Option<&Shared> {
        self.sharing.as_ref()
    }

    pub fn stop_sharing(&mut self) {
        self.sharing = None;
    }

    /// Opens the session the user chose, which gets what is being shared.
    pub fn open_chosen(&mut self, at: SessionRef) {
        self.open(at.clone());
        let Some(Shared { text, files }) = self.sharing.take() else {
            return;
        };
        let files: Vec<_> = files.into_iter().map(Held::File).collect();
        if self.field_of(&at) == TERMINAL {
            if !text.is_empty() {
                self.link.post(Msg::Terminal(at, TerminalMsg::Paste(text)));
            }
            if !files.is_empty() {
                self.files_in_terminal(files);
            }
            return;
        }
        if !text.is_empty() {
            let field = self.draft_text();
            field.finish_composition();
            let end = field.text.len();
            field.set_selection(end, end);
            let gap = if typed(field).is_empty() { "" } else { "\n" };
            field.insert(&format!("{gap}{text}"));
        }
        if !files.is_empty() {
            self.add_files(files);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> FileHandle {
        FileHandle::from_bytes(name, vec![1])
    }

    #[test]
    fn a_title_is_only_added_when_the_text_lacks_it() {
        let text = |title, text| Shared::new(title, text, vec![]).text;
        assert_eq!(text(Some("Rune"), Some("https://a.b")), "Rune\nhttps://a.b");
        assert_eq!(
            text(Some("Rune"), Some("Rune: https://a.b")),
            "Rune: https://a.b"
        );
        assert_eq!(text(Some("Rune"), None), "Rune");
        assert_eq!(text(None, Some(" hi\n")), "hi");
        assert!(Shared::new(Some(" "), None, vec![]).is_empty());
        let named = Shared::new(Some("IMG_1"), None, vec![file("a.png")]);
        assert_eq!(named.text, "", "it only names the file");
    }

    #[test]
    fn it_is_named_by_what_it_holds() {
        let words = |text, files: &[&str]| {
            let files = files.iter().map(|f| file(f)).collect();
            Shared::new(None, Some(text), files).words()
        };
        assert_eq!(words("one\ntwo", &[]), "one");
        assert_eq!(words("", &["notes.pdf"]), "notes.pdf");
        assert_eq!(words("", &["a.png", "b.jpg"]), "2 pictures");
        assert_eq!(words("look", &["a.png", "b.pdf"]), "2 files and a text");
    }
}
