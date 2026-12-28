//! What helps to write a message: pictures and files, and suggestions for commands.

use anyhow::{Result, bail};
use rune::{ClipboardContent, FileHandle, PhotoPickerOptions, Tx, WebFile};

use super::share::pictured;
use super::{App, Msg};
use crate::chat::info::{Command, slash_word};
use crate::conversation::{Attachment, Conversation};
use crate::pictures::prepare;
use crate::sessions::SessionRef;
use crate::typing::{caret, typed};

/// The most suggestions shown at once.
const MOST: usize = 8;
/// How long after Ctrl+X a Ctrl+S still belongs to it, in seconds.
const CHORD: f64 = 1.5;
/// The largest file a page takes, in bytes: it holds it in memory.
#[cfg(target_arch = "wasm32")]
const LARGEST: usize = 100 << 20;

/// Where the user is in the suggestions for what is typed.
#[derive(Default)]
pub struct Suggest {
    typed: String,
    chosen: usize,
    closed: bool,
}

/// Pictures and files made ready.
#[derive(Default)]
pub struct Added {
    pub images: Vec<Attachment>,
    pub files: Vec<String>,
    pub failed: Vec<String>,
}

/// A file to add: one of this computer, or one that a page was given.
#[derive(Clone)]
pub(super) enum Held {
    File(FileHandle),
    Web(WebFile),
}

impl Held {
    pub(super) fn all(content: &ClipboardContent) -> Vec<Self> {
        let here = content.files().iter().map(FileHandle::from_path);
        let web = content.web_files().iter().cloned().map(Held::Web);
        here.map(Held::File).chain(web).collect()
    }

    pub(super) async fn ready(self) -> Result<FileHandle> {
        match self {
            Held::File(file) => Ok(file),
            #[cfg(target_arch = "wasm32")]
            Held::Web(file) => match file.read(LARGEST).await {
                Some(bytes) => Ok(FileHandle::from_bytes(file.name(), bytes)),
                None => bail!("{} is too large or can't be read", file.name()),
            },
            #[cfg(not(target_arch = "wasm32"))]
            Held::Web(file) => bail!("only a page has {}", file.name()),
        }
    }
}

pub(super) enum Source {
    File(Held),
    Picture(std::sync::Arc<[u8]>),
    Photo(FileHandle),
}

impl App {
    /// The word after a slash at the caret, and where the slash is.
    fn typed_command(&self) -> Option<(usize, String)> {
        let field = &self.chats.draft.text;
        let at = caret(field).filter(|_| field.focused)?;
        let text = typed(field);
        let (slash, word) = slash_word(&text, at)?;
        Some((slash, word.to_owned()))
    }

    /// Commands for what is typed after a slash, and the chosen one.
    pub fn suggestions(&self) -> Option<(Vec<&Command>, usize)> {
        let (_, typed) = self.typed_command()?;
        let s = &self.chats.suggest;
        let same = s.typed == typed;
        if same && s.closed {
            return None;
        }
        let mut found = self.conversation()?.model.info.matching_commands(&typed);
        found.truncate(MOST);
        (!found.is_empty()).then_some((found, if same { s.chosen } else { 0 }))
    }

    fn set_suggest(&mut self, chosen: usize, closed: bool) {
        if let Some((_, typed)) = self.typed_command() {
            self.chats.suggest = Suggest {
                typed,
                chosen,
                closed,
            };
        }
    }

    /// Goes `step` further in the suggestions; false when there are none.
    pub fn move_suggestion(&mut self, step: isize) -> bool {
        let Some((found, at)) = self.suggestions() else {
            return false;
        };
        let n = found.len() as isize;
        self.set_suggest((at as isize + step).rem_euclid(n) as usize, false);
        true
    }

    pub fn close_suggestions(&mut self) -> bool {
        let open = self.suggestions().is_some();
        if open {
            self.set_suggest(0, true);
        }
        open
    }

    /// Writes the chosen command, or the `n`th, in place of what is typed.
    pub fn take_command(&mut self, n: Option<usize>) -> bool {
        let Some((found, chosen)) = self.suggestions() else {
            return false;
        };
        let Some(name) = found.get(n.unwrap_or(chosen)).map(|c| c.name.clone()) else {
            return false;
        };
        let Some((start, typed)) = self.typed_command() else {
            return false;
        };
        let end = start + 1 + typed.len();
        let field = &mut self.chats.draft.text;
        field.finish_composition();
        let after = field.text[end..].starts_with(' ');
        field.set_selection(start, end + usize::from(after));
        field.insert(&format!("/{name} "));
        true
    }

    /// Ctrl+X then Ctrl+S, as in the CLI: take the waiting messages now.
    pub fn send_now_chord(&mut self, key: &str, clock: f64) -> bool {
        let field = &self.chats.draft.text;
        let cuts = !field.selected().is_empty();
        let begun = std::mem::take(&mut self.chats.chord);
        match key {
            "x" if !cuts => self.chats.chord = Some(clock),
            "s" if begun.is_some_and(|at| clock - at < CHORD) => {
                let waits = |c: &Conversation| !c.model.queued.is_empty();
                if self.conversation().is_some_and(waits) {
                    self.send_now(None);
                } else {
                    self.say("Nothing is waiting to be sent".into());
                }
                return true;
            }
            _ => {}
        }
        false
    }

    /// Pictures and files from the clipboard; text pastes as usual.
    pub fn paste(&mut self, content: &ClipboardContent) -> bool {
        let files = Held::all(content);
        // Some programs copy a picture of the text along with it, which a page gets as a file.
        if !files.is_empty() && (!content.files().is_empty() || content.text().is_empty()) {
            self.add_files(files);
            return true;
        }
        match content.image() {
            Some(picture) if content.text().is_empty() => {
                self.add(vec![Source::Picture(picture.png().into())]);
                true
            }
            _ => false,
        }
    }

    pub fn drop_files(&mut self, files: &[FileHandle], tx: &mut Tx) {
        self.dropping = None;
        let files: Vec<_> = files.iter().cloned().map(Held::File).collect();
        if self.terminal().is_some() {
            self.files_in_terminal(files);
            return self.focus_main(tx);
        }
        self.add_files(files);
        self.focus_main(tx);
    }

    pub fn pick_files(&mut self, tx: &mut Tx) {
        let options = rune::FileDialogOptions {
            title: "Add to the message".into(),
            ..Default::default()
        };
        // Android only gives files without a path.
        tx.pick_files(options, |a: &mut App, picked, tx| match picked {
            Ok(Some(files)) => {
                a.add_files(files.into_iter().map(Held::File).collect());
                a.focus_main(tx);
            }
            Ok(None) => {}
            Err(e) => a.say_trouble(format!("Can't add files: {e}")),
        });
    }

    pub fn pick_photos(&mut self, tx: &mut Tx) {
        let options = PhotoPickerOptions::new().unlimited();
        tx.pick_photos(options, |a: &mut App, picked, _| match picked {
            Ok(photos) => {
                let photos = photos.into_iter().flatten();
                a.add(photos.map(Source::Photo).collect());
            }
            Err(e) => a.say_trouble(format!("Can't add photos: {e}")),
        });
    }

    pub(super) fn add_files(&mut self, files: Vec<Held>) {
        self.add(files.into_iter().map(Source::File).collect());
    }

    fn add(&mut self, sources: Vec<Source>) {
        if let Some(at) = self.current.clone() {
            self.add_to(at, sources);
        }
    }

    /// Makes these ready off the window's thread: `Msg::Added` brings them back.
    pub(super) fn add_to(&mut self, at: SessionRef, sources: Vec<Source>) {
        let number = self.begin_adding(&at);
        let (link, api) = (self.link.clone(), self.link.api.clone());
        crate::task::run(async move || {
            let mut added = Added::default();
            for source in sources {
                let picture = match source {
                    Source::Picture(png) => Ok(prepare(&png)),
                    Source::Photo(photo) => Ok(photo
                        .read()
                        .await
                        .map_err(Into::into)
                        .and_then(|bytes| prepare(&bytes))),
                    Source::File(file) => match file.ready().await {
                        Ok(file) => Err(file),
                        Err(e) => {
                            added.failed.push(format!("Can't add a file: {e:#}"));
                            continue;
                        }
                    },
                };
                let file = match picture {
                    Ok(Ok(picture)) => {
                        added.images.push(picture);
                        continue;
                    }
                    Ok(Err(e)) => {
                        added.failed.push(format!("Can't add the picture: {e:#}"));
                        continue;
                    }
                    Err(file) => file,
                };
                let picture = match pictured(&file) {
                    true => file.read().await.ok(),
                    false => None,
                };
                let picture = picture.and_then(|bytes| prepare(&bytes).ok());
                if let Some(picture) = picture {
                    added.images.push(picture);
                    continue;
                }
                let there = match &api {
                    Some(api) => api.place_file(at.place.machine.as_ref(), &file).await,
                    None => Ok(match file.path() {
                        Some(path) => path.to_string_lossy().into_owned(),
                        None => file.name().to_owned(),
                    }),
                };
                match there {
                    Ok(path) => added.files.push(path),
                    Err(e) => added
                        .failed
                        .push(format!("Can't add {}: {e:#}", file.name())),
                }
            }
            link.post(Msg::Added(number, added));
        });
    }

    fn begin_adding(&mut self, at: &SessionRef) -> u64 {
        self.chats.adds += 1;
        self.chats.adding.push((self.chats.adds, at.clone()));
        self.chats.adds
    }

    pub(super) fn added(&mut self, number: u64, added: Added) {
        let adding = &mut self.chats.adding;
        let Some(i) = adding.iter().position(|(n, _)| *n == number) else {
            return;
        };
        let (_, at) = adding.remove(i);
        self.say_failed(&at, &added.failed);
        let pictures = self.pictures.clone();
        let draft = self.draft_for(at.clone());
        draft.images.extend(added.images);
        draft.files.extend(added.files);
        draft.decode(pictures.as_deref());
        self.send_waiting(&at, !added.failed.is_empty());
    }

    pub fn remove_file(&mut self, i: usize) {
        if i < self.chats.draft.files.len() {
            self.chats.draft.files.remove(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;
    use std::time::{Duration, Instant};

    use rune::{Env, Runtime, TextEdit};
    use serde_json::json;

    use super::*;
    use crate::api::{Api, tests::answering};
    use crate::conversation::Draft;
    use crate::demo;

    const OK: &str = "200 OK\r\nContent-Length: 4\r\n\r\nnull";

    /// A window with `text` in the box of an idle session, and what its Mandor hears.
    fn window(text: &str) -> (Runtime<App>, SessionRef, Receiver<String>) {
        let (base, heard) = answering(&[OK; 12]);
        let mut app = demo::app();
        app.link.api = Some(Api::new(base, "t".into(), false));
        let at = demo::here("stream");
        app.open(at.clone());
        app.chats.open.get_mut(&at).unwrap().model.busy = false;
        app.chats.draft.text = TextEdit::new(text);
        let mut rt = Runtime::new(
            app,
            crate::views::root,
            (1240.0, 1500.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.frame(0.02);
        (rt, at, heard)
    }

    fn press_send(rt: &mut Runtime<App>) {
        rt.invalidate();
        rt.frame(0.02);
        rt.click("send");
        rt.frame(0.02);
    }

    fn file(path: &str) -> Added {
        Added {
            files: vec![path.into()],
            ..Added::default()
        }
    }

    /// The next thing sent to a chat within this time.
    fn to_chat(heard: &Receiver<String>, wait: u64) -> Option<String> {
        let until = Instant::now() + Duration::from_millis(wait);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let asked = heard.recv_timeout(left).ok()?;
            let looks = asked.starts_with("post /api/invoke/chat_location");
            if asked.starts_with("post /api/invoke/chat_") && !looks {
                return Some(asked);
            }
        }
    }

    fn sent(heard: &Receiver<String>) -> String {
        to_chat(heard, 5000).expect("something was sent")
    }

    fn nothing_sent(heard: &Receiver<String>) -> bool {
        to_chat(heard, 200).is_none()
    }

    #[test]
    fn a_message_waits_for_everything_that_is_added_to_it() {
        let (mut rt, at, heard) = window("look");
        let first = rt.state.begin_adding(&at);
        let second = rt.state.begin_adding(&at);
        press_send(&mut rt);
        assert!(rt.find("waits").is_some() && rt.find("send").is_none());
        assert_eq!(rt.state.chats.draft.text.text, "look");
        rt.state.added(second, file("/b"));
        assert!(rt.state.waits_to_send(&at));
        assert!(nothing_sent(&heard));
        rt.state.added(first, file("/a"));
        let sent = sent(&heard);
        assert!(sent.starts_with("post /api/invoke/chat_send"), "{sent}");
        assert!(sent.contains("look") && sent.contains("/a") && sent.contains("/b"));
        assert!(rt.state.chats.draft.is_empty());
        assert!(nothing_sent(&heard), "only once");
    }

    #[test]
    fn a_message_stays_when_adding_to_it_fails() {
        let (mut rt, at, heard) = window("look");
        let first = rt.state.begin_adding(&at);
        let second = rt.state.begin_adding(&at);
        press_send(&mut rt);
        let failed = vec!["Can't add a: gone".to_owned()];
        rt.state.added(
            first,
            Added {
                failed,
                ..Added::default()
            },
        );
        assert!(!rt.state.waits_to_send(&at));
        rt.state.added(second, file("/b"));
        assert!(nothing_sent(&heard));
        let draft = &rt.state.chats.draft;
        assert_eq!((draft.text.text.as_str(), draft.files.len()), ("look", 1));
        let told = &rt.state.chats.open[&at].model.entries;
        let told = format!(
            "{:?}",
            told.iter()
                .rev()
                .take(2)
                .map(|e| &e.kind)
                .collect::<Vec<_>>()
        );
        assert!(
            told.contains("Can't add a: gone") && told.contains("wasn't sent"),
            "{told}"
        );
    }

    #[test]
    fn a_message_waits_in_the_session_it_was_written_in() {
        let (mut rt, at, heard) = window("look");
        let number = rt.state.begin_adding(&at);
        press_send(&mut rt);
        rt.state.open(demo::here("config"));
        rt.state.chats.draft.text = TextEdit::new("other");
        rt.state.reconnect_chats(&|_| true);
        rt.state.added(number, file("/a"));
        let sent = sent(&heard);
        assert!(
            sent.contains(r#""id":"stream""#) && sent.contains("look"),
            "{sent}"
        );
        assert_eq!(rt.state.chats.draft.text.text, "other");
        assert!(rt.state.chats.draft_of(&at).is_none_or(Draft::is_empty));
    }

    #[test]
    fn a_message_changed_while_it_waits_is_not_sent_by_itself() {
        let (mut rt, at, heard) = window("look");
        let number = rt.state.begin_adding(&at);
        press_send(&mut rt);
        rt.state.chats.draft.text = TextEdit::new("look at");
        rt.invalidate();
        rt.frame(0.02);
        assert!(rt.find("send").is_some() && rt.find("waits").is_none());
        rt.state.added(number, file("/a"));
        assert!(nothing_sent(&heard));
        assert_eq!(rt.state.chats.draft.files, ["/a"]);
    }

    #[test]
    fn a_waiting_message_answers_only_what_was_asked_when_send_was_pressed() {
        let ask = json!({"seq": 900, "type": "control_request", "request_id": "late", "request": {
            "subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "ls"}}});
        let (mut rt, at, heard) = window("look");
        let number = rt.state.begin_adding(&at);
        press_send(&mut rt);
        let c = rt.state.chats.open.get_mut(&at).unwrap();
        c.receive(std::slice::from_ref(&ask), 0);
        assert_eq!(c.model.asks.len(), 1);
        rt.state.added(number, file("/a"));
        assert!(sent(&heard).starts_with("post /api/invoke/chat_send"));

        let (mut rt, at, heard) = window("no, look");
        let c = rt.state.chats.open.get_mut(&at).unwrap();
        c.receive(&[ask], 0);
        let number = rt.state.begin_adding(&at);
        press_send(&mut rt);
        rt.state.chats.open.get_mut(&at).unwrap().model.asks.clear();
        rt.state.added(number, file("/a"));
        assert!(nothing_sent(&heard));
        assert_eq!(rt.state.chats.draft.text.text, "no, look");
    }
}
