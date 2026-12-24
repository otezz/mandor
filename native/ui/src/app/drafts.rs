//! What is written but not sent, kept on a phone, where the system ends an app it doesn't show.

use std::path::PathBuf;

use rune::edit::TextEdit;
use serde::{Deserialize, Serialize};

use super::App;
use crate::conversation::{Attachment, Draft};
use crate::sessions::SessionRef;

/// The most kept of pictures, in bytes of base64. The text is always kept.
const MOST: usize = 12_000_000;

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    /// The Mandor whose sessions they are for.
    address: String,
    drafts: Vec<Written>,
}

#[derive(Serialize, Deserialize)]
struct Written {
    at: SessionRef,
    text: String,
    files: Vec<String>,
    pictures: Vec<Picture>,
}

#[derive(Serialize, Deserialize)]
struct Picture {
    media_type: String,
    data: String,
    thumb: String,
}

impl Written {
    /// Leaves out the pictures there is no `room` for.
    fn new(at: &SessionRef, draft: &Draft, room: &mut usize) -> Self {
        let picture = |i: &Attachment| Picture {
            media_type: i.media_type.clone(),
            data: i.data.to_string(),
            thumb: i.thumb.to_string(),
        };
        let fits = |i: &&Attachment| {
            let left = room.checked_sub(i.data.len() + i.thumb.len());
            *room = left.unwrap_or(*room);
            left.is_some()
        };
        Self {
            at: at.clone(),
            text: draft.text.text.clone(),
            files: draft.files.clone(),
            pictures: draft.images.iter().filter(fits).map(picture).collect(),
        }
    }

    fn draft(self) -> (SessionRef, Draft) {
        let picture = |p: Picture| Attachment {
            thumb: p.thumb.into(),
            ..Attachment::new(&p.media_type, &p.data)
        };
        let mut text = TextEdit::new(self.text);
        text.set_caret(text.text.len());
        let draft = Draft {
            text,
            files: self.files,
            images: self.pictures.into_iter().map(picture).collect(),
        };
        (self.at, draft)
    }
}

impl App {
    fn drafts_file(&self) -> Option<PathBuf> {
        let (look, _) = self.kept.as_ref().filter(|_| self.phone)?;
        Some(look.with_file_name("drafts.json"))
    }

    /// Writes down what isn't sent yet.
    pub(super) fn keep_drafts(&self) {
        let (Some(file), Some(address)) = (self.drafts_file(), self.address()) else {
            return;
        };
        let current = self.current.iter().map(|at| (at, &self.chats.draft));
        // The first sent comes last, as each is put before what is there already.
        let on_the_way = self.chats.on_the_way.iter().rev();
        let all = self.chats.drafts.iter().chain(current);
        let all = all.chain(on_the_way.map(|(at, _, draft)| (at, draft)));
        let mut room = MOST;
        let drafts: Vec<_> = all
            .filter(|(_, draft)| !draft.is_empty())
            .map(|(at, draft)| Written::new(at, draft, &mut room))
            .collect();
        if drafts.is_empty() {
            return self.forget_drafts();
        }
        let write = || {
            let bytes = serde_json::to_vec(&Kept { address, drafts })?;
            std::fs::create_dir_all(file.parent().unwrap_or(&file))?;
            let new = file.with_extension("new");
            std::fs::write(&new, bytes)?;
            std::fs::rename(&new, &file)
        };
        if let Err(e) = write() {
            log::warn!("{}: {e}", file.display());
        }
    }

    /// Takes up what was written for the sessions of this Mandor.
    pub(super) fn restore_drafts(&mut self) {
        let (Some(file), Some(address)) = (self.drafts_file(), self.address()) else {
            return;
        };
        let kept = std::fs::read(file).ok();
        let kept: Kept = kept
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if kept.address == address {
            for (at, draft) in kept.drafts.into_iter().map(Written::draft) {
                self.draft_for(at).put_before(draft);
            }
        } else {
            self.forget_drafts();
        }
    }

    pub(super) fn forget_drafts(&self) {
        if let Some(file) = self.drafts_file() {
            let _ = std::fs::remove_file(file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Api;
    use crate::app::chats::ChatMsg;
    use crate::demo;

    fn phone(file: &std::path::Path, address: &str) -> App {
        let mut app = App::new(None);
        app.on_phone();
        app.remember_in(file.to_owned());
        app.link.api = Some(Api::new(address.into(), String::new(), false));
        app.restore_drafts();
        app
    }

    #[test]
    fn what_is_written_outlives_the_app_but_not_its_mandor() {
        let folder = std::env::temp_dir().join(format!("mandor-drafts-{}", std::process::id()));
        let file = folder.join("window.json");
        let (here, there) = (demo::here("stream"), demo::here("titles"));
        let draft = |text: &str| Draft {
            text: TextEdit::new(text),
            ..Draft::default()
        };
        let mut app = phone(&file, "http://one");
        app.current = Some(here.clone());
        app.chats.draft = draft("on screen");
        app.chats.draft.files.push("/tmp/a".into());
        let picture = Attachment::new("image/png", "AAAA");
        app.chats.draft.images.push(picture);
        app.chats.drafts.insert(there.clone(), draft("elsewhere"));
        app.keep_drafts();

        let next = phone(&file, "http://one");
        let kept = &next.chats.drafts[&here];
        assert_eq!(kept.text.text, "on screen");
        assert_eq!(kept.files, ["/tmp/a"]);
        assert_eq!(&*kept.images[0].data, "AAAA");
        assert_eq!(next.chats.drafts[&there].text.text, "elsewhere");

        assert!(phone(&file, "http://two").chats.drafts.is_empty());
        assert!(phone(&file, "http://one").chats.drafts.is_empty());

        app.keep_drafts();
        app.forget_access();
        assert!(phone(&file, "http://one").chats.drafts.is_empty());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn what_is_sent_does_not_come_back() {
        let folder = std::env::temp_dir().join(format!("mandor-sent-{}", std::process::id()));
        let file = folder.join("window.json");
        let at = demo::here("stream");
        let draft = |text: &str| Draft {
            text: TextEdit::new(text),
            ..Draft::default()
        };
        let again = || {
            let next = phone(&file, "http://one");
            next.chats.drafts.get(&at).map(|d| d.text.text.clone())
        };
        let mut app = phone(&file, "http://one");
        app.current = Some(at.clone());
        app.chats.draft = draft("newer");
        for (n, text) in [(1, "first"), (2, "second")] {
            app.chats.on_the_way.push((at.clone(), n, draft(text)));
        }
        app.keep_drafts();
        assert_eq!(again().unwrap(), "first\n\nsecond\n\nnewer");
        app.chat_msg(at.clone(), ChatMsg::Sent(1));
        assert_eq!(again().unwrap(), "second\n\nnewer");
        let failed = ChatMsg::NotSent(2, draft("second"), "no".into());
        app.chat_msg(at.clone(), failed);
        assert_eq!(again().unwrap(), "second\n\nnewer");
        app.put_draft(Draft::default());
        app.keep_drafts();
        assert!(!folder.join("drafts.json").exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn pictures_past_the_limit_are_left_out() {
        let picture = |n| Attachment {
            thumb: "".into(),
            ..Attachment::new("image/png", &"A".repeat(n))
        };
        let all = Draft {
            text: TextEdit::new("words"),
            images: vec![picture(6), picture(5), picture(4)],
            ..Draft::default()
        };
        let mut room = 10;
        let kept = Written::new(&demo::here("stream"), &all, &mut room);
        let sizes: Vec<_> = kept.pictures.iter().map(|p| p.data.len()).collect();
        assert_eq!((kept.text.as_str(), sizes, room), ("words", vec![6, 4], 0));
    }
}
