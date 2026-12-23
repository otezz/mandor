//! What helps to write a message: pictures and files, and suggestions for commands.

use std::path::PathBuf;

use rune::{ClipboardContent, Tx};

use super::chats::COMPOSER;
use super::terminals::TERMINAL;
use super::{App, Msg};
use crate::chat::info::{Command, slash_word};
use crate::conversation::Attachment;
use crate::pictures::{is_picture, prepare};
use crate::sessions::SessionRef;

/// The most suggestions shown at once.
const MOST: usize = 8;
/// How long after Ctrl+X a Ctrl+S still belongs to it, in seconds.
const CHORD: f64 = 1.5;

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

enum Source {
    File(PathBuf),
    Picture(std::sync::Arc<[u8]>),
}

impl App {
    /// The word after a slash at the caret, and where the slash is.
    fn typed_command(&self) -> Option<(usize, &str)> {
        let field = &self.chats.draft.text;
        let (from, to) = field.range();
        (field.focused && from == to)
            .then(|| slash_word(&field.text, to))
            .flatten()
    }

    /// Commands for what is typed after a slash, and the chosen one.
    pub fn suggestions(&self) -> Option<(Vec<&Command>, usize)> {
        let (_, typed) = self.typed_command()?;
        let s = &self.chats.suggest;
        let same = s.typed == typed;
        if same && s.closed {
            return None;
        }
        let mut found = self.conversation()?.model.info.matching_commands(typed);
        found.truncate(MOST);
        (!found.is_empty()).then_some((found, if same { s.chosen } else { 0 }))
    }

    fn set_suggest(&mut self, chosen: usize, closed: bool) {
        if let Some((_, typed)) = self.typed_command() {
            let typed = typed.to_owned();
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
                self.send_now(None);
                return true;
            }
            _ => {}
        }
        false
    }

    /// Pictures and files from the clipboard; text pastes as usual.
    pub fn paste(&mut self, content: &ClipboardContent) -> bool {
        if !content.files().is_empty() {
            self.add_files(content.files());
            return true;
        }
        match content.image() {
            // Some programs copy a picture of the text along with it.
            Some(picture) if content.text().is_empty() => {
                self.add(vec![Source::Picture(picture.png().into())]);
                true
            }
            _ => false,
        }
    }

    pub fn drop_files(&mut self, paths: &[PathBuf], tx: &mut Tx) {
        self.dropping = false;
        if self.terminal().is_some() {
            self.files_in_terminal(paths);
            return tx.focus(TERMINAL, false);
        }
        self.add_files(paths);
        tx.focus(COMPOSER, false);
    }

    pub fn pick_files(&mut self, tx: &mut Tx) {
        let options = rune::FileDialogOptions {
            title: "Add to the message".into(),
            ..Default::default()
        };
        tx.open_files(options, |a: &mut App, picked, tx| match picked {
            Ok(Some(paths)) => {
                a.add_files(&paths);
                tx.focus(COMPOSER, false);
            }
            Ok(None) => {}
            Err(e) => log::warn!("{e}"),
        });
    }

    fn add_files(&mut self, paths: &[PathBuf]) {
        self.add(paths.iter().cloned().map(Source::File).collect());
    }

    /// Makes these ready off the window's thread: `Msg::Added` brings them back.
    fn add(&mut self, sources: Vec<Source>) {
        let at = self.current.clone();
        let place = match &at {
            Some(at) => at.place.clone(),
            None => self.start.place.clone(),
        };
        let (link, api) = (self.link.clone(), self.link.api.clone());
        std::thread::spawn(move || {
            let mut added = Added::default();
            for source in sources {
                let path = match source {
                    Source::Picture(png) => {
                        match prepare(&png) {
                            Ok(picture) => added.images.push(picture),
                            Err(e) => added.failed.push(format!("Can't add the picture: {e:#}")),
                        }
                        continue;
                    }
                    Source::File(path) => path,
                };
                let picture = is_picture(&path)
                    .then(|| std::fs::read(&path).ok())
                    .flatten()
                    .and_then(|bytes| prepare(&bytes).ok());
                if let Some(picture) = picture {
                    added.images.push(picture);
                    continue;
                }
                let there = match &api {
                    Some(api) => api.place_file(place.machine.as_ref(), &path),
                    None => Ok(path.to_string_lossy().into_owned()),
                };
                match there {
                    Ok(path) => added.files.push(path),
                    Err(e) => added
                        .failed
                        .push(format!("Can't add {}: {e:#}", path.display())),
                }
            }
            link.post(Msg::Added(at, added));
        });
    }

    /// `at` is `None` for the session to be.
    pub(super) fn added(&mut self, at: Option<SessionRef>, added: Added) {
        match &at {
            Some(at) => self.say_failed(at, &added.failed),
            None => self.start.trouble = added.failed.join("\n"),
        }
        let draft = match at {
            at if at == self.current => &mut self.chats.draft,
            Some(at) => self.chats.drafts.entry(at).or_default(),
            None => self.chats.new_draft.get_or_insert_default(),
        };
        draft.images.extend(added.images);
        draft.files.extend(added.files);
        draft.decode(self.pictures.as_deref());
    }

    pub fn remove_file(&mut self, i: usize) {
        if i < self.chats.draft.files.len() {
            self.chats.draft.files.remove(i);
        }
    }
}
