//! Backend-owned runtime state for a live session: its status (working, idle,
//! needs-attention), its terminal title, and a plain-text view of what it shows.
//!
//! Terminal sessions feed their PTY output through a `vt100` screen model
//! (`PtyRuntime`); chat sessions derive the same from stream-json events (see
//! `chat.rs`). Both sit behind `SessionRuntime`, so callers such as the session
//! tools (`mcp.rs`) don't care which kind a session is.
//!
//! For now this runs in shadow: the frontend still decides what it shows, and
//! reports its own status through `shadow_status` so lasting disagreements get
//! logged (`status-shadow.log` in the cache dir).

use std::collections::HashMap;
use std::io::Write;
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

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
}

pub type RuntimeHandle = Arc<Mutex<dyn SessionRuntime>>;

/// The runtime of a live session of either kind.
pub fn lookup(app: &AppHandle, id: &str) -> Option<RuntimeHandle> {
    app.state::<crate::pty::PtyState>()
        .runtime(id)
        .or_else(|| app.state::<crate::chat::ChatState>().runtime(id))
}

// Mirrors the frontend's markWorking/onBell timings (ui/app.js), so the
// fallback heuristic agrees with what the sidebar shows today.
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

    /// Scrollback plus screen, trailing blank rows dropped, like the frontend's
    /// screenText over xterm's buffer.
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
    fn waiting(&mut self) -> bool {
        self.text(25).contains("Esc to cancel")
    }
}

#[tauri::command]
pub fn ack_attention(app: AppHandle, id: String) {
    if let Some(rt) = lookup(&app, &id) {
        if let Ok(mut rt) = rt.lock() {
            rt.ack_attention(Instant::now());
        }
    }
}

// --- shadow comparison against the frontend's status ---

const SHADOW_GRACE: Duration = Duration::from_secs(5);
const SHADOW_LOG_CAP: u64 = 1024 * 1024;

struct Report {
    frontend: String,
    mismatch_since: Option<Instant>,
    logged: bool,
}

#[derive(Default)]
pub struct ShadowState {
    reports: Mutex<HashMap<String, Report>>,
}

/// The frontend's current status for a live session, compared each second
/// against the backend's own.
#[tauri::command]
pub fn shadow_status(state: State<ShadowState>, id: String, status: String) {
    if let Ok(mut reports) = state.reports.lock() {
        let report = reports.entry(id).or_insert(Report {
            frontend: String::new(),
            mismatch_since: None,
            logged: false,
        });
        report.frontend = status;
    }
}

pub fn spawn_shadow_ticker(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        shadow_tick(&app, Instant::now());
    });
}

fn shadow_tick(app: &AppHandle, now: Instant) {
    let reported: Vec<(String, String)> = match app.state::<ShadowState>().reports.lock() {
        Ok(r) => r
            .iter()
            .map(|(id, r)| (id.clone(), r.frontend.clone()))
            .collect(),
        Err(_) => return,
    };
    let mut backend = HashMap::new();
    for (id, _) in &reported {
        if let Some(rt) = lookup(app, id) {
            if let Ok(mut rt) = rt.lock() {
                backend.insert(id.clone(), (rt.status(now), rt.title()));
            }
        }
    }
    let shadow = app.state::<ShadowState>();
    let Ok(mut reports) = shadow.reports.lock() else {
        return;
    };
    let mut lines = Vec::new();
    reports.retain(|id, report| {
        let Some((status, title)) = backend.get(id) else {
            return false; // no longer live
        };
        compare(id, report, *status, title.as_deref(), now, &mut lines);
        true
    });
    drop(reports);
    for line in lines {
        shadow_log(&line);
    }
}

fn compare(
    id: &str,
    report: &mut Report,
    backend: Status,
    title: Option<&str>,
    now: Instant,
    lines: &mut Vec<String>,
) {
    if report.frontend == backend.as_str() {
        if report.logged {
            let lasted = report
                .mismatch_since
                .map_or(0, |t| now.duration_since(t).as_secs());
            lines.push(format!(
                "{id}: agree again on {} after {lasted}s",
                backend.as_str()
            ));
        }
        report.mismatch_since = None;
        report.logged = false;
        return;
    }
    let since = *report.mismatch_since.get_or_insert(now);
    if !report.logged && now.duration_since(since) >= SHADOW_GRACE {
        report.logged = true;
        lines.push(format!(
            "{id}: frontend {} but backend {} (title {:?})",
            report.frontend,
            backend.as_str(),
            title.unwrap_or("")
        ));
    }
}

fn shadow_log(line: &str) {
    eprintln!("[mandor] status shadow: {line}");
    let Some(dir) = crate::pty::mandor_cache_dir() else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("status-shadow.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > SHADOW_LOG_CAP) {
        let _ = std::fs::rename(&path, dir.join("status-shadow.log.old"));
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{stamp} {line}");
    }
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
            let t = rt.title();
            if t.is_some() && titles.last() != t.as_ref() {
                titles.push(t.unwrap());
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
    fn mismatches_are_logged_after_the_grace_and_once_resolved() {
        let t0 = Instant::now();
        let mut report = Report {
            frontend: "idle".into(),
            mismatch_since: None,
            logged: false,
        };
        let mut lines = Vec::new();
        compare("s1", &mut report, Status::Working, None, t0, &mut lines);
        compare(
            "s1",
            &mut report,
            Status::Working,
            None,
            t0 + ms(4000),
            &mut lines,
        );
        assert!(lines.is_empty());
        compare(
            "s1",
            &mut report,
            Status::Working,
            Some("◐ x"),
            t0 + ms(5000),
            &mut lines,
        );
        compare(
            "s1",
            &mut report,
            Status::Working,
            None,
            t0 + ms(6000),
            &mut lines,
        );
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("frontend idle but backend working"));
        compare(
            "s1",
            &mut report,
            Status::Idle,
            None,
            t0 + ms(9000),
            &mut lines,
        );
        assert_eq!(lines.len(), 2);
        assert!(lines[1].contains("agree again on idle after 9s"));
        // A brief disagreement is never logged.
        compare(
            "s1",
            &mut report,
            Status::Working,
            None,
            t0 + ms(10_000),
            &mut lines,
        );
        compare(
            "s1",
            &mut report,
            Status::Idle,
            None,
            t0 + ms(11_000),
            &mut lines,
        );
        assert_eq!(lines.len(), 2);
    }
}
