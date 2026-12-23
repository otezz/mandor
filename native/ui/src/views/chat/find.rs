//! Marks what is being looked for, and counts it.

use std::cell::RefCell;
use std::rc::Rc;

use rune::{El, Tx};

use super::entry;
use crate::app::{App, FIND};
use crate::components::{Seek, find_bar, mark_found, nothing};
use crate::conversation::Conversation;
use crate::find::{Find, Folds, Hit, Sieve};
use crate::sessions::SessionRef;
use crate::style::Ui;

/// Goes along while an entry is put together.
#[derive(Default)]
pub struct Marks<'a> {
    query: &'a str,
    entry: u64,
    now: Option<&'a Hit>,
    /// Collects instead: everything unfolded, to be counted and thrown away.
    into: Option<&'a RefCell<Vec<Hit>>>,
}

impl<'a> Marks<'a> {
    pub fn of(app: &'a App, at: &SessionRef, entry: u64) -> Self {
        let find = app.find.as_ref();
        let Some(find) = find.filter(|_| app.current.as_ref() == Some(at)) else {
            return Self::default();
        };
        Self {
            query: &find.searched,
            entry,
            now: find.hit().filter(|h| h.entry == entry),
            into: None,
        }
    }

    pub fn open(&self, c: &Conversation, row: &str, at_first: bool) -> bool {
        self.into.is_some() || c.is_open(row, at_first)
    }

    fn seek(&self, part: &str) -> Seek<'a> {
        let now = self.now.filter(|h| &*h.part == part);
        Seek {
            query: self.query,
            now: now.map(|h| h.nth),
        }
    }

    /// Marks the words in `part` of the entry, which is behind `folds`.
    pub fn on(&self, ui: &Ui, el: El, part: &str, folds: &[(&str, bool)]) -> El {
        if self.query.is_empty() {
            return el;
        }
        let (el, found) = mark_found(ui, el, self.seek(part));
        self.count(found, part, folds);
        el
    }

    /// The same for Markdown, which marks its own words while it is drawn.
    pub fn in_prose(
        &self,
        source: &str,
        part: &str,
        folds: &[(&str, bool)],
        draw: impl FnOnce(Seek) -> El,
    ) -> El {
        let seek = self.seek(part);
        if self.into.is_none() {
            return draw(seek);
        }
        self.count(seek.count(source), part, folds);
        nothing()
    }

    fn count(&self, found: usize, part: &str, folds: &[(&str, bool)]) {
        let Some(into) = self.into.filter(|_| found > 0) else {
            return;
        };
        let part: Rc<str> = part.into();
        let folds: Folds = folds.iter().map(|(r, f)| ((*r).to_owned(), *f)).collect();
        into.borrow_mut().extend((0..found).map(|nth| Hit {
            entry: self.entry,
            part: part.clone(),
            nth,
            folds: folds.clone(),
        }));
    }
}

/// Every place where `query` is in the conversation on screen, folded away or not.
pub fn hits(app: &App, ui: &Ui, query: &str) -> Vec<Hit> {
    let found = RefCell::default();
    if let Some(c) = app.conversation().filter(|_| !query.is_empty()) {
        let sieve = Sieve::new(query);
        for e in c.model.entries.iter().filter(|e| sieve.lets_through(e)) {
            let marks = Marks {
                query,
                entry: e.id,
                now: None,
                into: Some(&found),
            };
            drop(entry::view(app, ui, c, e, &marks, false));
        }
    }
    found.into_inner()
}

pub fn bar(ui: &Ui, find: &Find) -> El {
    find_bar(
        ui,
        FIND,
        &find.text,
        &find.count(),
        App::find_text,
        |a: &mut App, back, tx: &mut Tx| a.find_next(back, tx),
        App::close_find,
    )
}
