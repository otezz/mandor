//! What a field says while a word is still being composed. A phone's keyboard composes every word,
//! and `TextEdit::text` has it only once it is finished.

use std::borrow::Cow;

use rune::edit::TextEdit;

/// The text as it is on screen.
pub fn typed(field: &TextEdit) -> Cow<'_, str> {
    if field.is_composing() {
        Cow::Owned(field.display().0)
    } else {
        Cow::Borrowed(&field.text)
    }
}

/// The caret in `typed`; `None` while something is selected.
pub fn caret(field: &TextEdit) -> Option<usize> {
    let (from, to) = field.range();
    match field.preedit() {
        Some((word, _)) => Some(from + word.len()),
        None => (from == to).then_some(to),
    }
}
