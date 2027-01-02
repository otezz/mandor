//! Notifications for devices that wait to be sent: "finished" ones, as the session may go on at
//! once, and those that a push service refused. Only kept in memory, so a restart loses them.

use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::notifier::Kind;

/// How long a "finished" one waits for its session to go on.
const HOLD: u64 = 60_000;
/// Those that are due this soon after the first go along with it.
const TOGETHER: u64 = 15_000;
/// How many refused ones wait for each device.
const MOST_KEPT: usize = 20;
/// How many sessions are named in one.
const MOST_NAMED: usize = 8;
const NAME_MAX: usize = 60;

/// What a notification is about, which tells whether it still matters.
#[derive(Clone, Debug, PartialEq)]
pub enum About {
    /// A session, which finished or waits for an answer.
    Session(String),
    /// Something that happened to a session, until it works again.
    News(String),
    /// A session tool's question, by its id.
    Approval(u64),
}

impl About {
    /// The one that a newer one takes the place of.
    fn same(&self, other: &Self) -> bool {
        match (self.session(), other.session()) {
            (Some(a), Some(b)) => a == b,
            _ => self == other,
        }
    }

    pub fn session(&self) -> Option<&str> {
        match self {
            Self::Session(id) | Self::News(id) => Some(id),
            Self::Approval(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub kind: Kind,
    pub about: About,
    pub profile: Option<String>,
    pub title: String,
    pub body: String,
    /// When it came up, in ms since 1970.
    pub at: u64,
}

impl Message {
    pub fn payload(&self) -> Vec<u8> {
        serde_json::json!({
            "title": self.title, "body": self.body, "sessionId": self.about.session(),
            "kind": self.kind.as_str(),
        })
        .to_string()
        .into_bytes()
    }
}

struct Kept {
    message: Message,
    endpoint: String,
    until: u64,
}

/// Whether `at` is still to come. One further away than `most` is from before the clock changed.
pub fn ahead(at: u64, now: u64, most: u64) -> bool {
    now < at && at <= now.saturating_add(most)
}

#[derive(Default)]
struct Queue {
    held: Vec<Message>,
    /// One for each device, oldest first.
    kept: Vec<Kept>,
    wake: Option<u64>,
    /// Somebody sends the kept ones, and looks again afterwards.
    resending: bool,
}

#[derive(Default)]
pub struct Outbox(Mutex<Queue>);

/// The only one who may take what is kept, until it is dropped.
pub struct Resending<'a>(&'a Outbox);

impl Resending<'_> {
    /// The newest of those whose service may take notifications again, with where it goes.
    pub fn take_kept(&self, now: u64) -> Option<(Message, Vec<String>)> {
        let mut q = self.0.queue();
        let ready = |k: &Kept| !ahead(k.until, now, crate::push::LONGEST_PAUSE);
        let message = q.kept.iter().rfind(|k| ready(k))?.message.clone();
        let to = q
            .kept
            .extract_if(.., |k| ready(k) && k.message == message)
            .map(|k| k.endpoint)
            .collect();
        Some((message, to))
    }
}

impl Drop for Resending<'_> {
    fn drop(&mut self) {
        self.0.queue().resending = false;
    }
}

impl Outbox {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes in that a session finished.
    pub fn hold(&self, message: Message) {
        let mut q = self.queue();
        q.held.retain(|m| !m.about.same(&message.about));
        q.held.push(message);
    }

    /// Something newer is sent about the same.
    pub fn replaced(&self, about: &About) {
        let mut q = self.queue();
        q.held.retain(|m| !m.about.same(about));
        q.kept.retain(|k| !k.message.about.same(about));
    }

    /// The session works again. Whether it still asks something is only looked at later.
    pub fn works_again(&self, id: &str) {
        let mut q = self.queue();
        q.held.retain(|m| m.about.session() != Some(id));
        q.kept
            .retain(|k| !matches!(&k.message.about, About::News(s) if s == id));
    }

    pub fn holds_any(&self) -> bool {
        !self.queue().held.is_empty()
    }

    /// Drops the "finished" ones that `which` tells.
    pub fn drop_held(&self, which: impl Fn(&Message) -> bool) {
        self.queue().held.retain(|m| !which(m));
    }

    /// The "finished" ones to send now, oldest first.
    pub fn take_finished(&self, now: u64) -> Vec<Message> {
        let mut q = self.queue();
        if !q.held.iter().any(|m| !ahead(m.at + HOLD, now, HOLD)) {
            return Vec::new();
        }
        let due = |m: &mut Message| !ahead(m.at + HOLD, now + TOGETHER, HOLD - TOGETHER);
        q.held.extract_if(.., due).collect()
    }

    /// Keeps one that a service refused until then.
    pub fn keep(&self, message: &Message, refused: Vec<(String, u64)>) {
        let mut q = self.queue();
        for (endpoint, until) in refused {
            let same = |k: &Kept| k.endpoint == endpoint && k.message.about.same(&message.about);
            if q.kept.iter().any(|k| same(k) && k.message.at > message.at) {
                continue;
            }
            q.kept.retain(|k| !same(k));
            let after = q.kept.partition_point(|k| k.message.at <= message.at);
            let kept = Kept {
                message: message.clone(),
                endpoint: endpoint.clone(),
                until,
            };
            q.kept.insert(after, kept);
            let own = |k: &Kept| k.endpoint == endpoint;
            if q.kept.iter().filter(|k| own(k)).count() > MOST_KEPT {
                let oldest = q.kept.iter().position(own);
                oldest.map(|i| q.kept.remove(i));
            }
        }
    }

    /// The device doesn't want them any more.
    pub fn forget_device(&self, endpoint: &str) {
        self.queue().kept.retain(|k| k.endpoint != endpoint);
    }

    /// `None` while somebody else does it.
    pub fn resend(&self) -> Option<Resending<'_>> {
        let before = std::mem::replace(&mut self.queue().resending, true);
        (!before).then(|| Resending(self))
    }

    /// When to look again, if nothing else will by then.
    pub fn wake_at(&self) -> Option<u64> {
        let mut q = self.queue();
        let held = q.held.iter().map(|m| m.at + HOLD);
        let kept = q.kept.iter().filter(|_| !q.resending).map(|k| k.until);
        let next = held.chain(kept).min()?;
        if q.wake.is_some_and(|w| w <= next) {
            return None;
        }
        q.wake = Some(next);
        Some(next)
    }

    /// Whether the look that was due at `at` is still the next one. Then there is none any more.
    pub fn woke(&self, at: u64) -> bool {
        let mut q = self.queue();
        let next = q.wake == Some(at);
        if next {
            q.wake = None;
        }
        next
    }
}

/// One message for all of them. Pressing it opens the session that finished last, and a phone
/// files it under that one.
pub fn together(mut all: Vec<Message>) -> Option<Message> {
    let count = all.len();
    let last = all.pop()?;
    if count == 1 {
        return Some(last);
    }
    let mut names: Vec<String> = all
        .iter()
        .chain([&last])
        .map(|m| crate::chat::clip(&m.title, NAME_MAX))
        .collect();
    if count > MOST_NAMED {
        names.truncate(MOST_NAMED - 1);
        names.push(format!("{} more", count - names.len()));
    }
    let end = names.pop().unwrap_or_default();
    Some(Message {
        title: format!("{count} sessions finished"),
        body: format!("{} and {end}", names.join(", ")),
        ..last
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_800_000_000_000;

    fn message(kind: Kind, about: About, at: u64) -> Message {
        Message {
            kind,
            title: about.session().unwrap_or("Mandor").to_uppercase(),
            about,
            profile: None,
            body: "text".into(),
            at,
        }
    }

    fn done(id: &str, at: u64) -> Message {
        message(Kind::Done, About::Session(id.into()), at)
    }

    fn asks(id: &str, at: u64) -> Message {
        message(Kind::Question, About::Session(id.into()), at)
    }

    fn names(all: &[Message]) -> Vec<&str> {
        all.iter().map(|m| m.title.as_str()).collect()
    }

    fn take_kept(out: &Outbox, now: u64) -> Option<(Message, Vec<String>)> {
        out.resend().unwrap().take_kept(now)
    }

    fn refused(endpoint: &str, until: u64) -> Vec<(String, u64)> {
        vec![(endpoint.into(), until)]
    }

    #[test]
    fn finished_ones_wait_a_minute_and_go_together() {
        let out = Outbox::default();
        out.hold(done("a", T));
        out.hold(done("b", T + 10_000));
        out.hold(done("c", T + 40_000));
        assert!(out.take_finished(T + HOLD - 1).is_empty());
        assert_eq!(names(&out.take_finished(T + HOLD)), ["A", "B"]);
        assert!(out.take_finished(T + HOLD).is_empty());
        assert_eq!(names(&out.take_finished(T + HOLD + 40_000)), ["C"]);
    }

    #[test]
    fn one_that_works_again_or_asks_is_dropped() {
        let out = Outbox::default();
        out.hold(done("a", T));
        out.hold(done("b", T));
        out.hold(done("c", T));
        out.works_again("a");
        out.replaced(&About::Session("b".into()));
        assert_eq!(names(&out.take_finished(T + HOLD)), ["C"]);
    }

    #[test]
    fn finishing_again_starts_the_wait_again() {
        let out = Outbox::default();
        out.hold(done("a", T));
        out.hold(done("a", T + 30_000));
        assert!(out.take_finished(T + HOLD).is_empty());
        assert_eq!(out.take_finished(T + 30_000 + HOLD).len(), 1);
    }

    #[test]
    fn a_clock_that_was_set_back_holds_nothing_up() {
        let out = Outbox::default();
        out.hold(done("a", T));
        out.keep(&asks("b", T), refused("x", T + 1000));
        let before = T - 3 * crate::push::LONGEST_PAUSE;
        assert_eq!(out.take_finished(before).len(), 1);
        assert!(take_kept(&out, before).is_some());
    }

    #[test]
    fn together_they_name_the_sessions() {
        let one = together(vec![done("a", T)]).unwrap();
        assert_eq!(one, done("a", T));
        let three = together(["a", "b", "c"].map(|id| done(id, T)).to_vec()).unwrap();
        assert_eq!(three.title, "3 sessions finished");
        assert_eq!(three.body, "A, B and C");
        assert_eq!(three.about.session(), Some("c"));
        let many: Vec<_> = (0..10).map(|i| done(&format!("s{i}"), T)).collect();
        let many = together(many).unwrap();
        assert_eq!(many.title, "10 sessions finished");
        assert_eq!(many.body, "S0, S1, S2, S3, S4, S5, S6 and 3 more");
        assert_eq!(together(Vec::new()), None);
    }

    #[test]
    fn many_long_names_still_fit_in_a_push() {
        let long = |i: u64| Message {
            title: format!("{i}{}", "語".repeat(500)),
            ..done(&i.to_string(), T)
        };
        let payload = together((0..50).map(long).collect()).unwrap().payload();
        assert!(payload.len() < 3000, "{}", payload.len());
    }

    #[test]
    fn refused_ones_come_back_newest_first_after_the_pause() {
        let out = Outbox::default();
        out.keep(&asks("a", T), refused("x", T + 1000));
        out.keep(&asks("b", T + 1), refused("x", T + 1000));
        out.keep(&asks("a", T + 2), refused("x", T + 1000));
        out.keep(&asks("c", T + 3), refused("y", T + 9000));
        assert_eq!(take_kept(&out, T + 999), None);
        let (first, to) = take_kept(&out, T + 1000).unwrap();
        assert_eq!((first.at, to), (T + 2, vec!["x".to_owned()]));
        assert_eq!(take_kept(&out, T + 1000).unwrap().0.title, "B");
        assert_eq!(take_kept(&out, T + 1000), None, "the other service's waits");
        assert_eq!(take_kept(&out, T + 9000).unwrap().0.title, "C");
    }

    #[test]
    fn an_old_one_doesnt_take_the_place_of_a_newer_one() {
        let out = Outbox::default();
        out.keep(&asks("a", T + 5), refused("x", T));
        out.keep(&asks("a", T), refused("x", T));
        assert_eq!(take_kept(&out, T).unwrap().0.at, T + 5);
        assert_eq!(take_kept(&out, T), None);
    }

    #[test]
    fn a_device_keeps_the_newest_few() {
        let out = Outbox::default();
        let all = MOST_KEPT as u64 + 5;
        for i in 0..all {
            out.keep(&asks(&i.to_string(), T + i), refused("x", T));
        }
        out.keep(&asks("other", T), refused("y", T));
        let mut left = Vec::new();
        while let Some((m, to)) = take_kept(&out, T) {
            left.extend(to.contains(&"x".to_owned()).then_some(m.at - T));
        }
        assert_eq!(left.len(), MOST_KEPT);
        assert_eq!((left[0], left[MOST_KEPT - 1]), (all - 1, 5));
    }

    #[test]
    fn a_removed_device_has_nothing_kept() {
        let out = Outbox::default();
        let both = [refused("x", T), refused("y", T)].concat();
        out.keep(&asks("a", T), both);
        out.forget_device("x");
        assert_eq!(take_kept(&out, T).unwrap().1, ["y"]);
    }

    #[test]
    fn news_is_old_once_the_session_works_and_approvals_stand_apart() {
        let out = Outbox::default();
        let news = message(Kind::Question, About::News("a".into()), T);
        out.keep(&news, refused("x", T));
        for id in [1, 2] {
            let approval = message(Kind::Approval, About::Approval(id), T + id);
            out.keep(&approval, refused("x", T));
        }
        out.works_again("a");
        let left: Vec<_> = std::iter::from_fn(|| take_kept(&out, T)).collect();
        let about: Vec<_> = left.iter().map(|(m, _)| m.about.clone()).collect();
        assert_eq!(about, [About::Approval(2), About::Approval(1)]);
    }

    #[test]
    fn only_the_earliest_look_is_set() {
        let out = Outbox::default();
        assert_eq!(out.wake_at(), None);
        out.keep(&asks("a", T), refused("x", T + 500_000));
        assert_eq!(out.wake_at(), Some(T + 500_000));
        assert_eq!(out.wake_at(), None, "it is set already");
        out.hold(done("b", T));
        assert_eq!(out.wake_at(), Some(T + HOLD));
        assert!(!out.woke(T + 500_000));
        assert!(out.woke(T + HOLD));
        out.take_finished(T + HOLD);
        assert_eq!(out.wake_at(), Some(T + 500_000));
    }

    #[test]
    fn one_at_a_time_sends_what_was_kept() {
        let out = Outbox::default();
        out.keep(&asks("a", T), refused("x", T));
        let first = out.resend().unwrap();
        assert!(out.resend().is_none());
        assert_eq!(out.wake_at(), None, "the first looks again at its end");
        out.hold(done("b", T));
        assert_eq!(out.wake_at(), Some(T + HOLD));
        drop(first);
        assert_eq!(out.wake_at(), Some(T));
        assert!(out.resend().is_some());
    }
}
