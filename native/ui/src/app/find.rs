//! Finding words in the conversation on screen.

use rune::Tx;
use rune::edit::TextEdit;

use super::{App, transcript_key};
use crate::components::FOUND;
use crate::find::Find;
use crate::views;

/// Names the field to look with.
pub const FIND: &str = "find";

impl App {
    pub fn open_find(&mut self, tx: &mut Tx) {
        if self.conversation().is_some() {
            self.find.get_or_insert_default();
            tx.focus_when_shown(FIND, false);
        }
    }

    pub fn close_find(&mut self, tx: &mut Tx) {
        self.find = None;
        // The keyboard of a phone would come up again.
        match self.phone {
            true => tx.blur(),
            false => self.focus_main(tx),
        }
    }

    pub fn find_text(&mut self) -> &mut TextEdit {
        match &mut self.find {
            Some(find) => &mut find.text,
            None => &mut self.query,
        }
    }

    pub fn find_next(&mut self, back: bool, tx: &mut Tx) {
        if let Some(find) = &mut self.find {
            find.step(back);
            self.show_found(tx);
        }
    }

    /// Looks again when other words are asked for, or the conversation went on.
    pub(super) fn keep_finding(&mut self, went_on: bool, tx: &mut Tx) -> bool {
        let Some(find) = &self.find else {
            return false;
        };
        let query = crate::typing::typed(&find.text).into_owned();
        let other = query != find.searched;
        if !other && (!went_on || query.is_empty()) {
            return false;
        }
        let hits = views::hits(self, &self.ui(crate::style::NARROW), &query);
        let first = self.first_in_view();
        let find = self.find.as_mut().expect("it was there");
        if !other {
            find.refresh(hits);
            return true;
        }
        find.at = hits
            .iter()
            .position(|h| Some(h.entry) >= first)
            .unwrap_or(0);
        find.hits = hits;
        find.searched = query;
        self.show_found(tx);
        true
    }

    /// The entry at the top of the view.
    fn first_in_view(&self) -> Option<u64> {
        let c = self.conversation()?;
        Some(c.model.entries.get(c.first_row)?.id)
    }

    fn show_found(&mut self, tx: &mut Tx) {
        let Some(hit) = self.find.as_ref().and_then(Find::hit).cloned() else {
            return;
        };
        if let Some(c) = self.conversation_mut() {
            for (row, at_first) in hit.folds.iter() {
                if !c.is_open(row, *at_first) {
                    c.toggle(row);
                }
            }
        }
        let row = format!("entry-{}", hit.entry);
        if let Some(at) = &self.current {
            tx.scroll_center_highlight_unless_visible_in(transcript_key(at), row, FOUND);
        }
    }
}
