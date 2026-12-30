//! Which sessions the user has in front of them, which is more than being the current one.

use super::{App, Shown};
use crate::sessions::SessionRef;

impl App {
    /// The sessions on screen. A page covers them on any screen, and the narrow layout shows
    /// either the list or a single one.
    pub(super) fn in_front(&self) -> &[SessionRef] {
        if self.connecting.is_some() || self.on_page() {
            &[]
        } else if !self.is_narrow() {
            self.panes()
        } else if self.shown == Shown::Session || self.only_session() {
            self.current.as_slice()
        } else {
            &[]
        }
    }

    /// The current session while it is in front, where nothing in it stays unseen.
    pub fn seen(&self) -> Option<&SessionRef> {
        let current = self.current.as_ref();
        current.filter(|at| self.in_front().contains(at))
    }

    /// Whatever brought another session to the front or took one away, Mandor is told here.
    pub(super) fn follow_front(&mut self) {
        let (current, all) = &self.was_in_front;
        if current.as_ref() == self.seen() && all == self.in_front() {
            return;
        }
        self.was_in_front = (self.seen().cloned(), self.in_front().to_vec());
        self.see_current();
        self.report_viewing();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    use rune::{Env, Runtime, Tx};
    use serde_json::json;

    use crate::api::Api;
    use crate::api::tests::answering;
    use crate::app::{App, Only, Shown};
    use crate::sessions::{Item, RowState};
    use crate::{demo, views};

    const PHONE: f32 = 390.0;
    const WIDE: f32 = 1240.0;

    /// A window with a Mandor that is told what the window does.
    struct Window {
        rt: Runtime<App>,
        asked: Receiver<String>,
    }

    impl Window {
        /// In which nothing wants a look yet.
        fn new(mut app: App, width: f32) -> Self {
            let (base, asked) = answering(&["200 OK\r\nContent-Length: 4\r\n\r\nnull"; 200]);
            app.link.api = Some(Api::new(base, "t".into(), false));
            for s in app.sections.iter_mut().flat_map(|s| &mut s.list.sessions) {
                s.status = "idle".into();
                s.waiting = false;
            }
            let mut rt = Runtime::new(app, views::root, (width, 800.0), Env::new(true, 1.0));
            rt.poll = Some(App::poll);
            let mut window = Self { rt, asked };
            window.settle();
            window
        }

        fn settle(&mut self) {
            self.rt.invalidate();
            for _ in 0..5 {
                self.rt.frame(0.1);
            }
        }

        fn act(&mut self, what: impl FnOnce(&mut App)) {
            what(&mut self.rt.state);
            self.settle();
        }

        fn click(&mut self, key: &str) {
            assert!(self.rt.find(key).is_some(), "no {key} on screen");
            self.rt.click(key);
            self.settle();
        }

        fn status(&mut self, id: &str, status: &str) {
            let p = json!({ "id": id, "status": status, "waiting": false });
            self.act(|a| assert!(a.on_event(None, "session-status", &p)));
        }

        fn focus(&mut self, on: bool) {
            self.act(|a| a.focus_changed(on, &mut Tx::default()));
        }

        /// The bodies of the calls of `command` since the last look.
        fn calls(&self, command: &str) -> Vec<String> {
            let quiet = Duration::from_millis(400);
            let all = std::iter::from_fn(|| self.asked.recv_timeout(quiet).ok());
            all.filter(|r| r.contains(&format!("/{command} ")))
                .filter_map(|r| r.split_once("\r\n\r\n").map(|(_, body)| body.to_owned()))
                .collect()
        }

        fn acks(&self) -> Vec<String> {
            self.calls("ack_attention")
        }

        fn state(&self, id: &str) -> RowState {
            let rows = self.rt.state.items().into_iter();
            let mut rows = rows.filter_map(|i| match i {
                Item::Session(s) => Some(s),
                _ => None,
            });
            rows.find(|s| s.at == demo::here(id)).unwrap().state
        }

        fn says(&self, words: &str) -> bool {
            let all = self.rt.elements().into_iter();
            all.filter_map(|e| e.text).any(|t| t == words)
        }

        /// It has something for the user, in every place that tells.
        #[track_caller]
        fn is_unseen(&self, id: &str) {
            assert_eq!(self.state(id), RowState::Unseen);
            assert!(self.says("1 session finished"));
            assert_eq!(self.acks(), [""; 0]);
        }

        #[track_caller]
        fn is_seen(&self, id: &str) {
            assert_eq!(self.state(id), RowState::Idle);
            assert!(!self.says("1 session finished"));
            assert_eq!(self.acks(), [json!({ "id": id }).to_string()]);
        }
    }

    /// The session was opened and left again, and finishes then.
    fn left_for_the_list() -> Window {
        let mut w = Window::new(demo::app(), PHONE);
        w.click("session---stream");
        w.status("stream", "working");
        w.click("back");
        assert_eq!(w.rt.state.shown, Shown::List);
        w.status("stream", "needs-attention");
        w
    }

    #[test]
    fn one_that_finishes_behind_the_list_is_unseen_until_it_is_opened() {
        let mut w = left_for_the_list();
        w.is_unseen("stream");
        w.focus(false);
        w.focus(true);
        w.is_unseen("stream");
        w.click("session---stream");
        w.is_seen("stream");
    }

    #[test]
    fn it_is_seen_whatever_way_leads_back_to_it() {
        let ways: [fn(&mut App); 3] = [
            |a| a.open_told("stream"),
            |a| a.open_chosen(demo::here("stream")),
            |a| a.shown = Shown::Session,
        ];
        for way in ways {
            let mut w = left_for_the_list();
            assert_eq!(w.acks(), [""; 0]);
            w.act(way);
            w.is_seen("stream");
        }
    }

    #[test]
    fn one_on_a_phones_screen_is_seen_at_once() {
        let mut w = Window::new(demo::app(), PHONE);
        w.click("session---stream");
        w.status("stream", "needs-attention");
        w.is_seen("stream");
    }

    #[test]
    fn one_that_finishes_in_the_background_is_seen_on_coming_back_to_it() {
        let mut w = Window::new(demo::app(), PHONE);
        w.click("session---stream");
        w.focus(false);
        w.status("stream", "needs-attention");
        assert_eq!(w.acks(), [""; 0]);
        w.focus(true);
        w.is_seen("stream");
    }

    #[test]
    fn the_session_of_the_last_time_is_behind_the_list() {
        for several in [false, true] {
            let mut app = demo::app();
            app.current = None;
            let mut w = Window::new(app, PHONE);
            w.status("stream", "needs-attention");
            w.act(|a| {
                a.current_before = Some(demo::here("stream"));
                if several {
                    a.split_before = ["stream", "titles"].map(demo::here).into();
                    a.restore_split();
                }
                a.restore_current();
            });
            assert_eq!(w.rt.state.current, Some(demo::here("stream")));
            w.is_unseen("stream");
        }
    }

    #[test]
    fn beside_the_list_it_is_seen_at_once() {
        let mut w = Window::new(demo::app(), WIDE);
        assert_eq!(w.rt.state.shown, Shown::List);
        w.status("stream", "needs-attention");
        w.is_seen("stream");
    }

    #[test]
    fn of_several_side_by_side_the_current_one_is_seen() {
        let mut w = Window::new(demo::split(2), WIDE);
        w.status("stream", "needs-attention");
        w.is_seen("stream");
        w.status("stream", "idle");
        w.status("titles", "needs-attention");
        w.is_unseen("titles");
        w.act(|a| assert!(a.focus_pane(&demo::here("titles"))));
        w.is_seen("titles");
    }

    #[test]
    fn a_wider_window_shows_it_and_a_narrower_one_hides_it() {
        let mut w = left_for_the_list();
        w.is_unseen("stream");
        w.rt.set_viewport((WIDE, 800.0), 1.0);
        w.settle();
        w.is_seen("stream");
        w.status("stream", "working");
        w.rt.set_viewport((PHONE, 800.0), 1.0);
        w.settle();
        w.status("stream", "needs-attention");
        w.is_unseen("stream");
    }

    #[test]
    fn a_window_that_turns_asks_for_a_poll() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let app = demo::app();
        let woken = Arc::new(AtomicUsize::new(0));
        let count = woken.clone();
        let wake = move || {
            count.fetch_add(1, Ordering::Relaxed);
        };
        assert!(app.link.waker.set(Arc::new(wake)).is_ok());
        for (width, times) in [(WIDE, 0), (PHONE, 1), (PHONE - 10.0, 1), (WIDE, 2)] {
            app.saw_window((width, 800.0), false);
            assert_eq!(woken.load(Ordering::Relaxed), times);
        }
    }

    #[test]
    fn a_page_in_its_place_hides_it_on_any_screen() {
        for width in [PHONE, WIDE] {
            let mut w = Window::new(demo::app(), width);
            w.act(|a| a.open(demo::here("stream")));
            w.act(App::open_settings);
            w.status("stream", "needs-attention");
            assert_eq!(w.state("stream"), RowState::Unseen);
            assert_eq!(w.acks(), [""; 0]);
            w.act(App::close_settings);
            match width == WIDE {
                true => w.is_seen("stream"),
                false => w.is_unseen("stream"),
            }
        }
    }

    #[test]
    fn a_window_about_one_session_always_shows_it() {
        let mut app = demo::app();
        app.limit_to(Only::Session(demo::here("stream")));
        app.shown = Shown::List;
        let mut w = Window::new(app, PHONE);
        w.status("stream", "needs-attention");
        assert_eq!(w.acks(), [r#"{"id":"stream"}"#]);
    }

    #[test]
    fn a_question_stays_whether_it_is_in_front_or_not() {
        let mut w = Window::new(demo::app(), PHONE);
        let p = json!({ "id": "stream", "status": "working", "waiting": true });
        w.act(|a| assert!(a.on_event(None, "session-status", &p)));
        assert_eq!(w.state("stream"), RowState::Asks);
        w.click("session---stream");
        assert_eq!(w.state("stream"), RowState::Asks);
    }

    #[test]
    fn mandor_is_told_what_is_in_front() {
        let mut app = demo::split(2);
        app.shown = Shown::List;
        let mut w = Window::new(app, PHONE);
        let ids = |w: &Window| {
            let told = w.calls("set_viewing").pop().expect("a report");
            let told: serde_json::Value = serde_json::from_str(&told).unwrap();
            told["ids"].clone()
        };
        assert_eq!(ids(&w), json!([]));
        w.click("session---stream");
        assert_eq!(ids(&w), json!(["stream"]), "the other one isn't drawn");
        w.click("back");
        assert_eq!(ids(&w), json!([]));
        w.rt.set_viewport((WIDE, 800.0), 1.0);
        w.settle();
        assert_eq!(ids(&w), json!(["stream", "titles"]));
    }

    #[test]
    fn the_bell_rings_for_one_behind_the_list() {
        let w = left_for_the_list();
        assert!(w.rt.state.rung.contains(&demo::here("stream")));
    }
}
