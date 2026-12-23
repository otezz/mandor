//! Finding words in a conversation.

use std::ops::Range;
use std::rc::Rc;

use rune::edit::TextEdit;

use crate::chat::tools::Detail;
use crate::chat::{Call, Entry, Kind, Step};

/// Rows to unfold, each with how it starts out.
pub type Folds = Rc<[(String, bool)]>;

/// One place where the words are.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub entry: u64,
    /// Where in the entry, by a name that stays the same.
    pub part: Rc<str>,
    pub nth: usize,
    pub folds: Folds,
}

#[derive(Default)]
pub struct Find {
    pub text: TextEdit,
    /// What `hits` are of.
    pub searched: String,
    pub hits: Vec<Hit>,
    pub at: usize,
}

impl Find {
    pub fn hit(&self) -> Option<&Hit> {
        self.hits.get(self.at)
    }

    pub fn step(&mut self, back: bool) {
        let n = self.hits.len();
        if n > 0 {
            self.at = (self.at + if back { n - 1 } else { 1 }) % n;
        }
    }

    /// Takes what is found now, staying where it was if that is still there.
    pub fn refresh(&mut self, hits: Vec<Hit>) {
        let same = self.hit().and_then(|h| hits.iter().position(|x| x == h));
        self.at = same.unwrap_or(self.at.min(hits.len().saturating_sub(1)));
        self.hits = hits;
    }

    /// "2 of 14".
    pub fn count(&self) -> String {
        match self.hits.len() {
            _ if self.searched.is_empty() => String::new(),
            0 => "Not found".into(),
            n => format!("{} of {n}", self.at + 1),
        }
    }
}

/// Where `query` is in `text`, in bytes, whatever the case.
pub fn ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    let lower = |c: char| c.to_lowercase();
    let wanted: Vec<char> = query.chars().flat_map(lower).collect();
    let mut found = Vec::new();
    let mut from = 0;
    while !wanted.is_empty() && from < text.len() {
        let mut left = wanted.as_slice();
        let mut end = from;
        for c in text[from..].chars() {
            let same = lower(c).all(|c| {
                let same = left.first() == Some(&c);
                left = left.get(1..).unwrap_or_default();
                same
            });
            if !same {
                break;
            }
            end += c.len_utf8();
            if left.is_empty() {
                found.push(from..end);
                break;
            }
        }
        let matched = found.last().is_some_and(|r| r.start == from);
        from = match matched {
            true => end,
            false => from + text[from..].chars().next().map_or(1, char::len_utf8),
        };
    }
    found
}

/// Text without what Markdown marks it up with, so words around the marks still meet.
fn plain(text: &str) -> String {
    let marks = ['*', '`', '_', '~', '[', ']', '\\'];
    let kept = text.chars().filter(|c| !marks.contains(c));
    kept.flat_map(char::to_lowercase).collect()
}

/// Whether `query` may be in an entry; only then is it worth laying out to look.
pub struct Sieve(String);

impl Sieve {
    pub fn new(query: &str) -> Self {
        Self(plain(query))
    }

    pub fn lets_through(&self, e: &Entry) -> bool {
        match &e.kind {
            Kind::User { text, .. } | Kind::Note { text, .. } | Kind::Output(text) => {
                self.has(text)
            }
            Kind::Answers(pairs) => pairs.iter().any(|(q, a)| self.has(q) || self.has(a)),
            Kind::Peer { from, body } => self.has(from) || self.has(body),
            Kind::Reply { text, .. } => self.has(text),
            Kind::Thought(t) => self.has(&t.text),
            Kind::Work(steps) => steps.iter().any(|s| match s {
                Step::Thought(t) => self.has(&t.text),
                Step::Call(call) => self.in_call(call),
            }),
        }
    }

    fn has(&self, text: &str) -> bool {
        plain(text).contains(&self.0)
    }

    fn in_call(&self, call: &Call) -> bool {
        self.has(&call.arg)
            || self.has(&call.result)
            || call.sub.iter().any(|s| self.has(s))
            || match &call.detail {
                Detail::None => false,
                Detail::Diff(d) => d.lines.iter().any(|(_, l)| self.has(l)),
                Detail::Text(t) => self.has(t),
                Detail::Todos(todos) => todos.iter().any(|(_, t)| self.has(t)),
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(entry: u64, nth: usize) -> Hit {
        Hit {
            entry,
            part: "entry".into(),
            nth,
            folds: [].into(),
        }
    }

    #[test]
    fn steps_go_around() {
        let mut f = Find {
            hits: vec![hit(1, 0), hit(1, 1), hit(4, 0)],
            searched: "a".into(),
            ..Find::default()
        };
        f.step(true);
        assert_eq!(f.count(), "3 of 3");
        f.step(false);
        assert_eq!(f.count(), "1 of 3");
        Find::default().step(false);
    }

    #[test]
    fn more_found_keeps_the_place() {
        let mut f = Find {
            hits: vec![hit(1, 0), hit(4, 0)],
            at: 1,
            ..Find::default()
        };
        f.refresh(vec![hit(1, 0), hit(2, 0), hit(4, 0)]);
        assert_eq!(f.at, 2);
        f.refresh(vec![hit(1, 0)]);
        assert_eq!(f.at, 0);
        f.refresh(Vec::new());
        assert_eq!((f.at, f.hit()), (0, None));
    }

    #[test]
    fn case_and_accents_do_not_break_the_ranges() {
        assert_eq!(ranges("The other, the", "THE"), [0..3, 5..8, 11..14]);
        assert_eq!(ranges("aaaa", "aa"), [0..2, 2..4]);
        assert_eq!(ranges("CAFÉ café", "é"), [3..5, 9..11]);
        assert!(ranges("abc", "").is_empty() && ranges("ab", "abc").is_empty());
    }

    #[test]
    fn the_sieve_looks_through_markup() {
        let e = |text: &str| Entry {
            id: 1,
            at: None,
            kind: Kind::Reply {
                text: text.into(),
                streaming: false,
            },
        };
        let s = Sieve::new("The quiet_ms");
        assert!(s.lets_through(&e("so **the** `QUIET_MS` constant")));
        assert!(!s.lets_through(&e("the loud one")));
    }
}
