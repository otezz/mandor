//! What another app of the phone shares, until the user chooses a session for it.

use std::fs;
use std::path::Path;
use std::sync::Once;
use std::time::Duration;

use rune::FileHandle;

use super::compose::Held;
use super::terminals::TerminalMsg;
use super::{App, Msg, Shown, TERMINAL};
use crate::pictures::is_picture;
use crate::sessions::SessionRef;
use crate::typing::typed;

/// Nothing takes this long to be shared.
const GIVEN_UP: Duration = Duration::from_secs(3600);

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

    /// What an iPhone's share sheet left in `from`, each time in a folder of its own. It moves to
    /// `own`, where it stays until the app has been started again.
    pub fn take(from: &Path, own: &Path) -> Option<Self> {
        static CLEARED: Once = Once::new();
        CLEARED.call_once(|| drop(fs::remove_dir_all(own)));
        let mut all = Self::default();
        for left in fs::read_dir(from).ok()?.flatten() {
            let (left, name) = (left.path(), left.file_name());
            if left.extension().is_some() {
                // Still being filled, unless that was given up.
                let age = fs::metadata(&left).and_then(|m| m.modified()).ok();
                if age.and_then(|m| m.elapsed().ok()) > Some(GIVEN_UP) {
                    let _ = fs::remove_dir_all(&left);
                }
                continue;
            }
            let here = own.join(name);
            if let Err(e) = fs::create_dir_all(own).and_then(|()| fs::rename(&left, &here)) {
                log::warn!("something shared: {e}");
                continue;
            }
            let read = |name| fs::read_to_string(here.join(name)).ok();
            let one = Self::new(
                read("title").as_deref(),
                read("text").as_deref(),
                files_in(&here.join("files")),
            );
            if !all.text.is_empty() && !one.text.is_empty() {
                all.text.push('\n');
            }
            all.text.push_str(&one.text);
            all.files.extend(one.files);
        }
        (!all.is_empty()).then_some(all)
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

/// Each is in a numbered folder, as two can have the same name.
fn files_in(folder: &Path) -> Vec<FileHandle> {
    let list = |folder: &Path| {
        let all = fs::read_dir(folder).into_iter().flatten().flatten();
        let mut all: Vec<_> = all.map(|e| e.path()).collect();
        all.sort();
        all
    };
    let numbers = list(folder);
    let files = numbers.iter().flat_map(|n| list(n));
    files.map(FileHandle::from_path).collect()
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
        self.sidebar_open = true;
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
    fn what_the_share_sheet_left_is_taken_once() {
        let base = std::env::temp_dir().join(format!("mandor-shared-{}", std::process::id()));
        let (from, own) = (base.join("group"), base.join("own"));
        assert!(Shared::take(&from, &own).is_none(), "no folder yet");
        let put = |path: &str, words: &str| {
            let path = from.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, words).unwrap();
        };
        put("A/title", "Rune");
        put("A/text", "https://a.b");
        put("A/files/001/a.png", "second");
        put("A/files/000/a.png", "first");
        put("B.part/text", "not yet");
        let shared = Shared::take(&from, &own).unwrap();
        assert_eq!(shared.text, "Rune\nhttps://a.b");
        assert_eq!(shared.words(), "2 pictures and a text");
        let first = shared.files[0].path().unwrap();
        assert_eq!(fs::read(first).unwrap(), b"first");
        assert!(Shared::take(&from, &own).is_none(), "only once");
        assert!(from.join("B.part").exists());
        fs::remove_dir_all(base).unwrap();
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
