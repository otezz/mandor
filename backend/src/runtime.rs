//! Backend-owned runtime state for a live session: its status (working, idle,
//! needs-attention), its terminal title, and a plain-text view of what it shows.
//!
//! Terminal sessions feed their PTY output through a `vt100` screen model
//! (`PtyRuntime`); chat sessions derive the same from stream-json events (see
//! `chat.rs`). Both sit behind `SessionRuntime`, so callers such as the session
//! tools (`mcp.rs`) don't care which kind a session is.
//!
//! Status changes go out to every client as `session-status` events.

use std::collections::HashMap;
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::app::App;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Working,
    Idle,
    NeedsAttention,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Working => "working",
            Status::Idle => "idle",
            Status::NeedsAttention => "needs-attention",
        }
    }
}

pub trait SessionRuntime: Send {
    fn status(&mut self, now: Instant) -> Status;
    fn title(&self) -> Option<String>;
    /// The last `lines` lines the session shows, as plain text.
    fn text(&mut self, lines: usize) -> String;
    /// The user has seen the session: clear its needs-attention state.
    fn ack_attention(&mut self, now: Instant);
    /// Claude is blocked on a prompt (a permission, a question) the user must answer.
    fn waiting(&mut self) -> bool;
    /// What it last asked the user is still open.
    fn unanswered(&mut self) -> bool;
    /// What claude started and left running; a terminal doesn't say.
    fn background_tasks(&self) -> usize {
        0
    }
}

pub type RuntimeHandle = Arc<Mutex<dyn SessionRuntime>>;

/// The runtime of a live session of either kind.
pub fn lookup(app: &App, id: &str) -> Option<RuntimeHandle> {
    app.state::<crate::pty::PtyState>()
        .runtime(id)
        .or_else(|| app.state::<crate::chat::ChatState>().runtime(id))
}

// The fallback heuristic for a terminal whose title carries no status glyph.
const WORK_ATTENTION: Duration = Duration::from_millis(1500);
const WORK_ATTENTION_BYTES: usize = 1024;
const NOTIFY_QUIET: Duration = Duration::from_millis(2500);
const WORKING_QUIET: Duration = Duration::from_millis(900);
pub const BELL_WARMUP: Duration = Duration::from_secs(8);
const SCROLLBACK: usize = 400;

enum ScreenEvent {
    Title(String),
    Bell,
}

#[derive(Default)]
struct Recorder(Vec<ScreenEvent>);

impl vt100::Callbacks for Recorder {
    fn audible_bell(&mut self, _: &mut vt100::Screen) {
        self.0.push(ScreenEvent::Bell);
    }

    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.0.push(ScreenEvent::Title(
            String::from_utf8_lossy(title).into_owned(),
        ));
    }
}

/// What claude's title glyph says: `Some(true)` working, `Some(false)` idle,
/// `None` when the title carries no glyph we know (fall back to the heuristic).
/// claude titles itself `<glyph> <task>`: `✳` at rest, a spinner while working.
fn title_signal(title: &str) -> Option<bool> {
    let mut chars = title.chars();
    let glyph = chars.next()?;
    if chars.next() != Some(' ') {
        return None;
    }
    match glyph {
        '✳' => Some(false),
        '◐' | '◓' | '◑' | '◒' | '\u{2800}'..='\u{28ff}' => Some(true),
        _ => None,
    }
}

fn dims(cols: u16, rows: u16) -> (NonZeroU16, NonZeroU16) {
    (
        NonZeroU16::new(rows).unwrap_or(NonZeroU16::MIN),
        NonZeroU16::new(cols).unwrap_or(NonZeroU16::MIN),
    )
}

pub struct PtyRuntime {
    parser: vt100::Parser<Recorder>,
    title: Option<String>,
    // The last title's glyph signal (see `title_signal`).
    signal: Option<bool>,
    attention: bool,
    warm_until: Option<Instant>,
    last_output: Option<Instant>,
    turn_start: Option<Instant>,
    turn_bytes: usize,
}

impl PtyRuntime {
    /// `warm_until`: ignore turn ends and bells until then, because a resumed
    /// session replays its transcript first.
    pub fn new(cols: u16, rows: u16, warm_until: Option<Instant>) -> Self {
        let (rows, cols) = dims(cols, rows);
        Self {
            parser: vt100::Parser::new_with_callbacks(rows, cols, SCROLLBACK, Recorder::default()),
            title: None,
            signal: None,
            attention: false,
            warm_until,
            last_output: None,
            turn_start: None,
            turn_bytes: 0,
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (rows, cols) = dims(cols, rows);
        self.parser.screen_mut().set_size(rows, cols);
    }

    fn warming(&self, at: Instant) -> bool {
        self.warm_until.is_some_and(|w| at < w)
    }

    /// Returns whether claude rang its bell to ask for input, outside the warmup.
    pub fn feed(&mut self, bytes: &[u8], now: Instant) -> bool {
        self.advance(now);
        let mut asked = false;
        let resumed = self
            .last_output
            .is_none_or(|t| now.duration_since(t) >= WORKING_QUIET);
        if resumed && self.signal.is_none() {
            self.attention = false;
        }
        if self.turn_start.is_none() {
            self.turn_start = Some(now);
            self.turn_bytes = 0;
        }
        self.turn_bytes += bytes.len();
        self.last_output = Some(now);

        self.parser.process(bytes);
        let events = std::mem::take(&mut self.parser.callbacks_mut().0);
        for ev in events {
            match ev {
                ScreenEvent::Title(title) => {
                    let signal = title_signal(&title);
                    match (self.signal, signal) {
                        (Some(true), Some(false)) => {
                            if !self.warming(now) {
                                self.attention = true;
                            }
                        }
                        (old, Some(true)) if old != Some(true) => self.attention = false,
                        _ => {}
                    }
                    self.signal = signal;
                    self.title = Some(title);
                }
                ScreenEvent::Bell => {
                    // The bell is the precise end of a turn, like onBell.
                    self.turn_start = None;
                    self.last_output = None;
                    if !self.warming(now) {
                        self.attention = true;
                        asked = true;
                    }
                }
            }
        }
        asked
    }

    /// Whether claude turned on bracketed paste, so a paste can be marked as one.
    pub fn bracketed_paste(&self) -> bool {
        self.parser.screen().bracketed_paste()
    }

    /// Settle a heuristic turn whose quiet period has passed by `now`.
    fn advance(&mut self, now: Instant) {
        let (Some(start), Some(last)) = (self.turn_start, self.last_output) else {
            return;
        };
        let end = last + NOTIFY_QUIET;
        if now < end {
            return;
        }
        // Measured up to the end of the quiet period, as markWorking does.
        let substantial =
            end.duration_since(start) >= WORK_ATTENTION && self.turn_bytes >= WORK_ATTENTION_BYTES;
        self.turn_start = None;
        if substantial && !self.warming(end) && self.signal.is_none() {
            self.attention = true;
        }
    }
}

impl SessionRuntime for PtyRuntime {
    fn status(&mut self, now: Instant) -> Status {
        self.advance(now);
        if self.attention {
            return Status::NeedsAttention;
        }
        let working = match self.signal {
            Some(w) => w,
            None => self
                .last_output
                .is_some_and(|t| now.duration_since(t) < WORKING_QUIET),
        };
        if working {
            Status::Working
        } else {
            Status::Idle
        }
    }

    fn title(&self) -> Option<String> {
        self.title.clone()
    }

    /// Scrollback plus screen, trailing blank rows dropped.
    fn text(&mut self, lines: usize) -> String {
        let screen = self.parser.screen_mut();
        let (rows, cols) = screen.size();
        let rows = usize::from(rows.get());
        let history = screen.scrollback_len();
        let total = history + rows;
        let mut all = Vec::with_capacity(total);
        while all.len() < total {
            // Scrolled back by `offset`, the view starts at row history - offset.
            let offset = history.saturating_sub(all.len());
            screen.set_scrollback(offset);
            let start = history - offset;
            let skip = all.len() - start;
            all.extend(screen.rows(0, cols.get()).skip(skip));
        }
        screen.set_scrollback(0);
        let end = all
            .iter()
            .rposition(|l| !l.trim().is_empty())
            .map_or(0, |i| i + 1);
        all[end.saturating_sub(lines)..end]
            .iter()
            .map(|l| l.trim_end())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn ack_attention(&mut self, now: Instant) {
        // A turn that already ended must not raise attention after this ack.
        self.advance(now);
        self.attention = false;
    }

    /// One of claude's prompts is on screen: they all offer "Esc to cancel".
    /// Only the screen is scanned, never the scrollback: a prompt is always on
    /// it, and this runs for every live session on the status tick.
    fn waiting(&mut self) -> bool {
        let screen = self.parser.screen_mut();
        screen.set_scrollback(0);
        let cols = screen.size().1.get();
        screen.rows(0, cols).any(|l| l.contains("Esc to cancel"))
    }

    /// Its bell doesn't tell a question from the end of a turn: both are open until looked at.
    fn unanswered(&mut self) -> bool {
        self.attention || self.waiting()
    }
}

pub fn ack_attention(app: App, id: String) {
    if let Some(rt) = lookup(&app, &id) {
        if let Ok(mut rt) = rt.lock() {
            rt.ack_attention(Instant::now());
        }
    }
    publish(&app);
}

// --- status events: every client renders the backend's status ---

const STATUS_TICK: Duration = Duration::from_millis(250);

/// A session's status, whether it waits for the user, and its background tasks.
type Shown = (Status, bool, usize);

/// What was last published for each live session.
#[derive(Default)]
pub struct Published(Mutex<HashMap<String, Shown>>);

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionStatus {
    id: String,
    status: Status,
    /// Blocked on a prompt the user must answer. Clients that don't own the
    /// session (another machine's sidebar) have no other way to know.
    waiting: bool,
    background_tasks: usize,
}

pub fn spawn_status_ticker(app: App) {
    std::thread::spawn(move || loop {
        std::thread::sleep(STATUS_TICK);
        publish(&app);
    });
}

/// Emit `session-status` for each live session whose status changed since the
/// last call (or that is new).
pub fn publish(app: &App) {
    let now = Instant::now();
    let mut runtimes = app.state::<crate::pty::PtyState>().runtimes();
    runtimes.extend(app.state::<crate::chat::ChatState>().runtimes());
    let current: Vec<(String, Shown)> = runtimes
        .into_iter()
        .filter_map(|(id, rt)| {
            let mut rt = rt.lock().ok()?;
            Some((id, (rt.status(now), rt.waiting(), rt.background_tasks())))
        })
        .collect();
    let (ended, changes) = match app.state::<Published>().0.lock() {
        Ok(mut published) => (
            turns_ended(&published, &current),
            changed(&mut published, current),
        ),
        Err(_) => return,
    };
    // One may have opened a pull request.
    crate::pull_requests::check_soon(app, ended);
    for (id, (status, waiting, background_tasks)) in changes {
        if status == Status::Working {
            app.state::<crate::outbox::Outbox>().works_again(&id);
        }
        app.emit(
            "session-status",
            SessionStatus {
                id,
                status,
                waiting,
                background_tasks,
            },
        );
    }
}

fn turns_ended(published: &HashMap<String, Shown>, current: &[(String, Shown)]) -> Vec<String> {
    let worked = |id: &String| published.get(id).is_some_and(|s| s.0 == Status::Working);
    let ended = current
        .iter()
        .filter(|(id, now)| now.0 != Status::Working && worked(id));
    ended.map(|(id, _)| id.clone()).collect()
}

/// Record `current` as published, returning what is new or changed. Sessions
/// no longer live are forgotten.
fn changed(
    published: &mut HashMap<String, Shown>,
    current: Vec<(String, Shown)>,
) -> Vec<(String, Shown)> {
    let live: std::collections::HashSet<&str> = current.iter().map(|(id, _)| id.as_str()).collect();
    published.retain(|id, _| live.contains(id.as_str()));
    current
        .into_iter()
        .filter(|(id, state)| published.insert(id.clone(), *state) != Some(*state))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TURN: &[u8] = include_bytes!("../tests/fixtures/claude-turn.bin");
    const PERMISSION: &[u8] = include_bytes!("../tests/fixtures/claude-permission.bin");

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Feed a capture in small chunks, recording each new title.
    fn replay(rt: &mut PtyRuntime, bytes: &[u8], at: Instant) -> Vec<String> {
        let mut titles = Vec::new();
        for chunk in bytes.chunks(512) {
            rt.feed(chunk, at);
            if let Some(t) = rt.title().filter(|t| titles.last() != Some(t)) {
                titles.push(t);
            }
        }
        titles
    }

    #[test]
    fn glyphs_map_to_working_idle_or_no_signal() {
        assert_eq!(title_signal("✳ Pong reply"), Some(false));
        assert_eq!(title_signal("◐ Pong reply"), Some(true));
        assert_eq!(title_signal("◒ x"), Some(true));
        assert_eq!(title_signal("⠋ x"), Some(true));
        assert_eq!(title_signal("Claude Code"), None);
        assert_eq!(title_signal("★ unknown"), None);
        assert_eq!(title_signal("✳"), None);
        assert_eq!(title_signal(""), None);
    }

    #[test]
    fn a_captured_turn_ends_idle_with_attention_and_its_reply_on_screen() {
        let t0 = Instant::now();
        let mut rt = PtyRuntime::new(120, 40, None);
        let titles = replay(&mut rt, TURN, t0);
        assert_eq!(titles.first().map(String::as_str), Some("✳ Claude Code"));
        assert!(titles.iter().any(|t| t.starts_with('◐')));
        assert_eq!(titles.last().map(String::as_str), Some("✳ Pong reply"));
        // The title went from working to idle: the turn ended.
        assert_eq!(rt.status(t0), Status::NeedsAttention);
        rt.ack_attention(t0);
        assert_eq!(rt.status(t0), Status::Idle);
        assert!(rt.text(400).to_lowercase().contains("pong"));
    }

    #[test]
    fn a_permission_prompt_rings_once_and_needs_attention() {
        let t0 = Instant::now();
        let mut rt = PtyRuntime::new(120, 40, None);
        let mut bells = 0;
        for chunk in PERMISSION.chunks(512) {
            rt.parser.process(chunk);
            for ev in std::mem::take(&mut rt.parser.callbacks_mut().0) {
                if matches!(ev, ScreenEvent::Bell) {
                    bells += 1;
                }
            }
        }
        // The BELs ending OSC sequences don't count.
        assert_eq!(bells, 1);

        let mut rt = PtyRuntime::new(120, 40, None);
        let titles = replay(&mut rt, PERMISSION, t0);
        assert_eq!(
            titles.last().map(String::as_str),
            Some("✳ Write perm-test.txt file")
        );
        assert_eq!(rt.status(t0), Status::NeedsAttention);
    }

    #[test]
    fn warmup_ignores_a_replayed_turn() {
        let t0 = Instant::now();
        let mut rt = PtyRuntime::new(120, 40, Some(t0 + BELL_WARMUP));
        replay(&mut rt, PERMISSION, t0);
        assert_eq!(rt.status(t0 + ms(100)), Status::Idle);
    }

    #[test]
    fn heuristic_marks_a_long_busy_burst_without_a_title() {
        let t0 = Instant::now();
        let mut rt = PtyRuntime::new(80, 24, None);
        rt.feed(&[b'x'; 600], t0);
        assert_eq!(rt.status(t0 + ms(100)), Status::Working);
        rt.feed(&[b'y'; 600], t0 + ms(1600));
        assert_eq!(rt.status(t0 + ms(2600)), Status::Idle);
        // Quiet for NOTIFY_QUIET after a 1.2 KB turn: it ended.
        assert_eq!(rt.status(t0 + ms(4099)), Status::Idle);
        assert_eq!(rt.status(t0 + ms(4100)), Status::NeedsAttention);
        // New output after a quiet spell clears it, as markWorking does.
        rt.feed(b"z", t0 + ms(5000));
        assert_eq!(rt.status(t0 + ms(5000)), Status::Working);
    }

    #[test]
    fn heuristic_skips_small_bursts() {
        let t0 = Instant::now();
        let mut rt = PtyRuntime::new(80, 24, None);
        rt.feed(&[b'x'; 1000], t0);
        assert_eq!(rt.status(t0 + ms(3000)), Status::Idle);
        rt.feed(b"tick", t0 + ms(10_000));
        rt.feed(b"tick", t0 + ms(12_000));
        assert_eq!(rt.status(t0 + ms(15_000)), Status::Idle);
    }

    #[test]
    fn heuristic_turns_during_warmup_stay_quiet() {
        let t0 = Instant::now();
        let mut rt = PtyRuntime::new(80, 24, Some(t0 + BELL_WARMUP));
        rt.feed(&[b'x'; 2000], t0);
        rt.feed(&[b'x'; 2000], t0 + ms(2000));
        assert_eq!(rt.status(t0 + ms(5000)), Status::Idle);
    }

    #[test]
    fn a_title_signal_overrides_the_heuristic() {
        let t0 = Instant::now();
        let mut rt = PtyRuntime::new(80, 24, None);
        rt.feed(b"\x1b]0;\xe2\x9c\xb3 Idle\x07", t0);
        // Heartbeat-like output under an idle title: no false dot, not working.
        rt.feed(&[b'x'; 3000], t0 + ms(10));
        rt.feed(&[b'x'; 3000], t0 + ms(2000));
        assert_eq!(rt.status(t0 + ms(2100)), Status::Idle);
        assert_eq!(rt.status(t0 + ms(6000)), Status::Idle);
        rt.feed("\x1b]0;◐ Task\x07".as_bytes(), t0 + ms(7000));
        assert_eq!(rt.status(t0 + ms(20_000)), Status::Working);
        rt.feed("\x1b]0;✳ Task\x07".as_bytes(), t0 + ms(21_000));
        assert_eq!(rt.status(t0 + ms(21_000)), Status::NeedsAttention);
        rt.feed("\x1b]0;◑ Task\x07".as_bytes(), t0 + ms(22_000));
        assert_eq!(rt.status(t0 + ms(22_000)), Status::Working);
    }

    #[test]
    fn only_a_bell_after_the_warmup_asks() {
        let t0 = Instant::now();
        let mut rt = PtyRuntime::new(80, 24, Some(t0 + BELL_WARMUP));
        assert!(!rt.feed(b"replayed\x07", t0));
        assert!(!rt.feed(&[b'x'; 2000], t0 + BELL_WARMUP));
        assert!(rt.feed(b"asks\x07", t0 + BELL_WARMUP));
    }

    #[test]
    fn a_bell_needs_attention_until_acked() {
        let t0 = Instant::now();
        let mut rt = PtyRuntime::new(80, 24, None);
        rt.feed(b"done\x07", t0);
        assert_eq!(rt.status(t0), Status::NeedsAttention);
        rt.ack_attention(t0);
        assert_eq!(rt.status(t0), Status::Idle);
    }

    #[test]
    fn an_ack_after_a_turn_ended_settles_it_first() {
        let t0 = Instant::now();
        let mut rt = PtyRuntime::new(80, 24, None);
        rt.feed(&[b'x'; 2000], t0);
        // Nothing polled the status between the turn's end and the ack.
        rt.ack_attention(t0 + ms(3000));
        assert_eq!(rt.status(t0 + ms(3100)), Status::Idle);
    }

    #[test]
    fn text_spans_scrollback_and_drops_trailing_blank_rows() {
        let mut rt = PtyRuntime::new(20, 5, None);
        let out: String = (1..=12).map(|i| format!("line {i}\r\n")).collect();
        rt.feed(out.as_bytes(), Instant::now());
        let all = rt.text(400);
        let expected: Vec<String> = (1..=12).map(|i| format!("line {i}")).collect();
        assert_eq!(all, expected.join("\n"));
        assert_eq!(rt.text(2), "line 11\nline 12");
        // The view is left at the live screen.
        assert_eq!(rt.parser.screen().scrollback(), 0);
    }

    #[test]
    fn resize_keeps_the_screen_usable() {
        let mut rt = PtyRuntime::new(20, 5, None);
        rt.feed(b"hello", Instant::now());
        rt.resize(40, 10);
        assert_eq!(rt.text(10), "hello");
        rt.resize(0, 0);
        assert!(rt.text(10).starts_with('h'));
    }

    #[test]
    fn only_new_or_changed_statuses_are_published() {
        let mut published = HashMap::new();
        let all = |v: &[(&str, Status)]| {
            v.iter()
                .map(|(i, s)| (i.to_string(), (*s, false, 0)))
                .collect::<Vec<_>>()
        };
        let first = changed(
            &mut published,
            all(&[("a", Status::Idle), ("b", Status::Working)]),
        );
        assert_eq!(first.len(), 2);
        assert!(changed(
            &mut published,
            all(&[("a", Status::Idle), ("b", Status::Working)])
        )
        .is_empty());
        assert_eq!(
            changed(
                &mut published,
                all(&[("a", Status::NeedsAttention), ("b", Status::Working)])
            ),
            all(&[("a", Status::NeedsAttention)])
        );
        // b exited: forgotten, so a later session reusing the id is new again.
        assert!(changed(&mut published, all(&[("a", Status::NeedsAttention)])).is_empty());
        assert_eq!(published.len(), 1);
        assert_eq!(
            changed(
                &mut published,
                all(&[("a", Status::NeedsAttention), ("b", Status::Working)])
            ),
            all(&[("b", Status::Working)])
        );
        // A prompt coming up changes nothing but `waiting`, and still goes out.
        assert_eq!(
            changed(
                &mut published,
                vec![
                    ("a".into(), (Status::NeedsAttention, true, 0)),
                    ("b".into(), (Status::Working, false, 0)),
                ]
            ),
            vec![("a".to_string(), (Status::NeedsAttention, true, 0))]
        );
        // So does a task that goes on in the background.
        let now = vec![
            ("a".to_string(), (Status::NeedsAttention, true, 1)),
            ("b".to_string(), (Status::Working, false, 0)),
        ];
        assert_eq!(changed(&mut published, now.clone()), now[..1]);
        assert!(turns_ended(&published, &now).is_empty());
        let then = all(&[("a", Status::Idle), ("b", Status::NeedsAttention)]);
        assert_eq!(turns_ended(&published, &then), ["b"]);
    }

    #[test]
    fn a_prompt_on_screen_counts_as_waiting() {
        let t0 = Instant::now();
        let mut rt = PtyRuntime::new(120, 40, None);
        assert!(!rt.waiting());
        replay(&mut rt, PERMISSION, t0);
        assert!(rt.waiting());
        // Scrolled back, the prompt is still what the session shows.
        rt.parser.screen_mut().set_scrollback(5);
        assert!(rt.waiting());
        // A screen without a prompt isn't waiting, even with one in scrollback.
        rt.feed(&[b'\n'; 60], t0);
        assert!(!rt.waiting());
    }
}
