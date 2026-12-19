//! A terminal session view: the emulator's grid drawn with GPUI, input sent over the API.

use std::cell::Cell as StdCell;
use std::collections::VecDeque;
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedSender;
use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle,
    Focusable, Font, FontFallbacks, FontStyle, FontWeight, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, Render, ScrollEvent, SharedString,
    StrikethroughStyle, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div,
    fill, font, point, prelude::*, px, size,
};

use crate::api::Api;
use crate::keys;
use crate::term::{self, CursorShape, Emulator, Frame, Rgb, SelectKind, flags};

const PAD: f32 = 6.0;

/// Shared between the socket thread (which parses output) and the view (which draws).
pub struct Shared {
    pub emu: Mutex<Box<dyn Emulator>>,
    dirty: AtomicBool,
    last_output: Mutex<Option<Instant>>,
    /// Set when the socket (re)connects: the server drops a client's size claim
    /// when its socket closes, so the view claims again.
    reclaim: AtomicBool,
    wake: UnboundedSender<()>,
}

impl Shared {
    pub fn new(emu: Box<dyn Emulator>, wake: UnboundedSender<()>) -> Arc<Self> {
        Arc::new(Self {
            emu: Mutex::new(emu),
            dirty: AtomicBool::new(false),
            last_output: Mutex::new(None),
            reclaim: AtomicBool::new(false),
            wake,
        })
    }

    /// Socket thread: parse output, answer the terminal's own queries, wake the view
    /// at most once per frame.
    pub fn feed(&self, bytes: &[u8], api: &Api, id: &str) {
        let reply = self.emu.lock().unwrap().write(bytes);
        if !reply.is_empty() {
            api.send_input(id, &String::from_utf8_lossy(&reply));
        }
        *self.last_output.lock().unwrap() = Some(Instant::now());
        if !self.dirty.swap(true, Ordering::AcqRel) {
            let _ = self.wake.unbounded_send(());
        }
    }

    pub fn connected(&self) {
        self.reclaim.store(true, Ordering::Release);
        let _ = self.wake.unbounded_send(());
    }
}

struct Metrics {
    font: Font,
    font_size: Pixels,
    cell_w: Pixels,
    line_h: Pixels,
}

#[derive(Default)]
struct Latency {
    pending: Option<Instant>,
    samples: Vec<f32>,
}

pub struct TermView {
    api: Api,
    id: String,
    shared: Arc<Shared>,
    focus: FocusHandle,
    frame: Rc<Frame>,
    metrics: Rc<Metrics>,
    bounds: Rc<StdCell<Bounds<Pixels>>>,
    grid: (usize, usize),
    claimed: bool,
    marked: Option<String>,
    selecting: bool,
    scroll_acc: f32,
    latency: Latency,
    frame_times: VecDeque<Instant>,
}

impl TermView {
    pub fn new(
        api: Api,
        id: String,
        shared: Arc<Shared>,
        mut wake: futures::channel::mpsc::UnboundedReceiver<()>,
        cx: &mut Context<Self>,
    ) -> Self {
        let family = std::env::var("MANDOR_TERM_FONT").unwrap_or("JetBrains Mono".into());
        let mut f = font(SharedString::from(family));
        f.fallbacks = Some(FontFallbacks::from_fonts(vec![
            "Menlo".into(),
            "Noto Sans Mono".into(),
            "DejaVu Sans Mono".into(),
            "Noto Color Emoji".into(),
            "Apple Color Emoji".into(),
        ]));
        // 11 pt, as Mandor's xterm default.
        let font_size = px(11.0 * 96.0 / 72.0);
        let ts = cx.text_system();
        let font_id = ts.resolve_font(&f);
        let cell_w = ts
            .advance(font_id, font_size, 'M')
            .map(|s| s.width)
            .unwrap_or(font_size * 0.6);
        let line_h = (font_size * 1.2).round();
        cx.spawn(async move |this, cx| {
            while wake.next().await.is_some() {
                let woke = this.update(cx, |view, cx| {
                    if view.shared.reclaim.swap(false, Ordering::AcqRel) {
                        view.claimed = false;
                        view.grid = (0, 0);
                        view.fit(cx);
                    }
                    cx.notify()
                });
                if woke.is_err() {
                    break;
                }
            }
        })
        .detach();
        spawn_test_hooks(cx);
        Self {
            api,
            id,
            shared,
            focus: cx.focus_handle(),
            frame: Rc::new(Frame::default()),
            metrics: Rc::new(Metrics {
                font: f,
                font_size,
                cell_w,
                line_h,
            }),
            bounds: Rc::new(StdCell::new(Bounds::default())),
            grid: (0, 0),
            claimed: false,
            marked: None,
            selecting: false,
            scroll_acc: 0.,
            latency: Latency::default(),
            frame_times: VecDeque::new(),
        }
    }

    fn send(&mut self, data: &str) {
        self.latency.pending.get_or_insert_with(Instant::now);
        self.shared.emu.lock().unwrap().scroll_to_bottom();
        self.api.send_input(&self.id, data);
    }

    fn fit(&mut self, cx: &mut Context<Self>) {
        let b = self.bounds.get();
        let m = &self.metrics;
        let cols = ((b.size.width - px(2. * PAD)) / m.cell_w).floor() as usize;
        let rows = ((b.size.height - px(2. * PAD)) / m.line_h).floor() as usize;
        if cols < 2 || rows < 2 || (cols, rows) == self.grid {
            return;
        }
        self.grid = (cols, rows);
        self.shared.emu.lock().unwrap().resize(cols, rows);
        if self.api.readonly() {
            return;
        }
        let (api, id, claim) = (self.api.clone(), self.id.clone(), !self.claimed);
        self.claimed = true;
        cx.background_spawn(async move {
            let client = api.client_id().to_owned();
            if claim
                && let Err(e) = api.invoke(
                    "claim_control",
                    serde_json::json!({ "id": id, "clientId": client }),
                )
            {
                log::warn!("{e:#}");
            }
            if let Err(e) = api.invoke(
                "resize_pty",
                serde_json::json!({ "id": id, "cols": cols, "rows": rows, "clientId": client }),
            ) {
                log::warn!("{e:#}");
            }
        })
        .detach();
    }

    fn cell_at(&self, pos: Point<Pixels>) -> (usize, usize, bool) {
        let b = self.bounds.get();
        let m = &self.metrics;
        let x = ((pos.x - b.origin.x - px(PAD)) / m.cell_w).max(0.);
        let y = ((pos.y - b.origin.y - px(PAD)) / m.line_h).max(0.);
        let col = (x as usize).min(self.grid.0.saturating_sub(1));
        let row = (y as usize).min(self.grid.1.saturating_sub(1));
        (row, col, x.fract() > 0.5)
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.shared.emu.lock().unwrap().selection_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return;
        };
        let modes = self.shared.emu.lock().unwrap().modes();
        self.send(&keys::bracket_paste(&text, modes));
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = k.modifiers;
        let copy_combo = (m.platform && k.key == "c") || (m.control && m.shift && k.key == "c");
        let paste_combo = (m.platform && k.key == "v") || (m.control && m.shift && k.key == "v");
        if copy_combo {
            self.copy(cx);
        } else if paste_combo {
            self.paste(cx);
        } else if let Some(bytes) = {
            let modes = self.shared.emu.lock().unwrap().modes();
            keys::to_bytes(k, modes)
        } {
            self.shared.emu.lock().unwrap().select_clear();
            self.send(&String::from_utf8_lossy(&bytes));
        } else {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let (row, col, right) = self.cell_at(ev.position);
        let kind = match ev.click_count {
            2 => SelectKind::Word,
            n if n >= 3 => SelectKind::Line,
            _ => SelectKind::Simple,
        };
        self.shared
            .emu
            .lock()
            .unwrap()
            .select_start(row, col, right, kind);
        self.selecting = true;
        cx.notify();
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || ev.pressed_button != Some(MouseButton::Left) {
            self.selecting = false;
            return;
        }
        let (row, col, right) = self.cell_at(ev.position);
        self.shared
            .emu
            .lock()
            .unwrap()
            .select_update(row, col, right);
        cx.notify();
    }

    fn on_scroll(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let dy = ev.delta.pixel_delta(self.metrics.line_h).y;
        self.scroll_acc += dy / self.metrics.line_h;
        let lines = self.scroll_acc.trunc() as i32;
        if lines == 0 {
            return;
        }
        self.scroll_acc -= lines as f32;
        let modes = self.shared.emu.lock().unwrap().modes();
        if modes.mouse_tracking && modes.sgr_mouse {
            let (row, col, _) = self.cell_at(ev.position);
            let button = if lines > 0 { 64 } else { 65 };
            let seq = format!("\x1b[<{button};{};{}M", col + 1, row + 1)
                .repeat(lines.unsigned_abs() as usize);
            self.api.send_input(&self.id, &seq);
        } else if modes.alt_screen {
            let key = if lines > 0 { "\x1b[A" } else { "\x1b[B" };
            self.api
                .send_input(&self.id, &key.repeat(lines.unsigned_abs() as usize));
        } else {
            self.shared.emu.lock().unwrap().scroll(lines);
            cx.notify();
        }
    }

    fn record_latency(&mut self) {
        let Some(sent) = self.latency.pending else {
            return;
        };
        let Some(out) = *self.shared.last_output.lock().unwrap() else {
            return;
        };
        if out < sent {
            return;
        }
        self.latency.pending = None;
        self.latency
            .samples
            .push(sent.elapsed().as_secs_f32() * 1000.);
        if self.latency.samples.len() % 20 == 0 {
            let mut s = self.latency.samples.clone();
            s.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let p = |q: f32| s[((s.len() as f32 * q) as usize).min(s.len() - 1)];
            println!(
                "LATENCY n {} p50 {:.1} ms p95 {:.1} ms max {:.1} ms (key to render, via the Mandor backend)",
                s.len(),
                p(0.5),
                p(0.95),
                s[s.len() - 1]
            );
        }
    }
}

impl Focusable for TermView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn hsla(c: Rgb) -> Hsla {
    gpui::rgb(u32::from_be_bytes([0, c[0], c[1], c[2]])).into()
}

fn run_font(base: &Font, f: u16) -> Font {
    let mut font = base.clone();
    if f & flags::BOLD != 0 {
        font.weight = FontWeight::BOLD;
    }
    if f & flags::ITALIC != 0 {
        font.style = FontStyle::Italic;
    }
    font
}

const STYLE_FLAGS: u16 =
    flags::BOLD | flags::ITALIC | flags::UNDERLINE | flags::STRIKE | flags::DIM;

fn paint_grid(
    frame: &Frame,
    m: &Metrics,
    marked: Option<&str>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    window.paint_quad(fill(bounds, hsla(frame.default_bg)));
    let origin = bounds.origin + point(px(PAD), px(PAD));
    let cell = |row: usize, col: usize, w: usize| {
        Bounds::new(
            origin + point(m.cell_w * col as f32, m.line_h * row as f32),
            size(m.cell_w * w as f32, m.line_h),
        )
    };
    let cols = frame.cols;
    for row in 0..frame.rows {
        let cells = &frame.cells[row * cols..(row + 1) * cols];
        // Background spans.
        let mut col = 0;
        while col < cols {
            let bg = |c: &term::Cell| {
                if c.flags & flags::SELECTED != 0 {
                    term::SELECTION_BG
                } else {
                    c.bg
                }
            };
            let color = bg(&cells[col]);
            let start = col;
            while col < cols && bg(&cells[col]) == color {
                col += 1;
            }
            if color != frame.default_bg {
                window.paint_quad(fill(cell(row, start, col - start), hsla(color)));
            }
        }
        // Text runs: break on style, and give every wide or non-ASCII glyph its own run so
        // a fallback font's advance can't push the rest of the row off the grid.
        let mut col = 0;
        while col < cols {
            let c = &cells[col];
            if c.flags & flags::SPACER != 0 || c.text.is_empty() || c.text == " " {
                col += 1;
                continue;
            }
            let lone = c.flags & flags::WIDE != 0 || !c.text.is_ascii();
            let start = col;
            let mut text = c.text.clone();
            col += 1;
            if !lone {
                while col < cols {
                    let n = &cells[col];
                    let same = n.fg == c.fg && (n.flags & STYLE_FLAGS) == (c.flags & STYLE_FLAGS);
                    if !same || n.flags & (flags::WIDE | flags::SPACER) != 0 || !n.text.is_ascii() {
                        break;
                    }
                    text.push_str(if n.text.is_empty() { " " } else { &n.text });
                    col += 1;
                }
            }
            let mut color = hsla(c.fg);
            if c.flags & flags::DIM != 0 {
                color.a *= 0.66;
            }
            let run = TextRun {
                len: text.len(),
                font: run_font(&m.font, c.flags),
                color,
                background_color: None,
                underline: (c.flags & flags::UNDERLINE != 0).then(|| UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color),
                    wavy: false,
                }),
                strikethrough: (c.flags & flags::STRIKE != 0).then(|| StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(color),
                }),
            };
            let line = window
                .text_system()
                .shape_line(text.into(), m.font_size, &[run], None);
            let at = cell(row, start, 1).origin;
            let _ = line.paint(at, m.line_h, TextAlign::Left, None, window, cx);
        }
    }
    if let Some((row, col, shape)) = frame.cursor {
        let wide = frame
            .cells
            .get(row * cols + col)
            .is_some_and(|c| c.flags & flags::WIDE != 0);
        let b = cell(row, col, if wide { 2 } else { 1 });
        let color = hsla(term::CURSOR);
        match shape {
            CursorShape::Block => {
                let mut c = color;
                c.a = 0.55;
                window.paint_quad(fill(b, c));
            }
            CursorShape::Beam => window.paint_quad(fill(
                Bounds::new(b.origin, size(px(2.), b.size.height)),
                color,
            )),
            CursorShape::Underline => window.paint_quad(fill(
                Bounds::new(
                    b.origin + point(px(0.), b.size.height - px(2.)),
                    size(b.size.width, px(2.)),
                ),
                color,
            )),
            CursorShape::Hidden => {}
        }
        if let Some(text) = marked.filter(|t| !t.is_empty()) {
            let run = TextRun {
                len: text.len(),
                font: m.font.clone(),
                color: hsla(frame.default_fg),
                background_color: Some(hsla(frame.default_bg)),
                underline: Some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(hsla(frame.default_fg)),
                    wavy: false,
                }),
                strikethrough: None,
            };
            let line =
                window
                    .text_system()
                    .shape_line(text.to_owned().into(), m.font_size, &[run], None);
            let _ = line.paint(b.origin, m.line_h, TextAlign::Left, None, window, cx);
        }
    }
}

impl Render for TermView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fit(cx);
        self.shared.dirty.store(false, Ordering::Release);
        {
            let mut frame = Frame::default();
            if let Some(old) = Rc::get_mut(&mut self.frame) {
                std::mem::swap(old, &mut frame);
            }
            self.shared.emu.lock().unwrap().snapshot(&mut frame);
            self.frame = Rc::new(frame);
        }
        self.record_latency();
        if std::env::var_os("MANDOR_FPS").is_some() {
            let now = Instant::now();
            self.frame_times.push_back(now);
            while self
                .frame_times
                .front()
                .is_some_and(|t| now - *t > std::time::Duration::from_secs(1))
            {
                self.frame_times.pop_front();
            }
        }

        let frame = self.frame.clone();
        let metrics = self.metrics.clone();
        let bounds_cell = self.bounds.clone();
        let marked = self.marked.clone();
        let entity = cx.entity();
        let focus = self.focus.clone();
        div()
            .size_full()
            .track_focus(&self.focus)
            .key_context("Terminal")
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.selecting = false),
            )
            .on_scroll(cx.listener(Self::on_scroll))
            .child(
                canvas(
                    move |bounds, window, _| {
                        // The grid fits to bounds known only now; draw once more to apply them.
                        if bounds_cell.get() != bounds {
                            bounds_cell.set(bounds);
                            window.refresh();
                        }
                        (bounds, entity)
                    },
                    move |_, (bounds, entity), window, cx| {
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, entity.clone()),
                            cx,
                        );
                        paint_grid(&frame, &metrics, marked.as_deref(), bounds, window, cx);
                    },
                )
                .size_full(),
            )
    }
}

impl EntityInputHandler for TermView {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        _adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let len = self.marked.as_ref().map_or(0, |m| m.encode_utf16().count());
        Some(UTF16Selection {
            range: len..len,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if !text.is_empty() {
            self.shared.emu.lock().unwrap().select_clear();
            self.send(text);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!text.is_empty()).then(|| text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (row, col, _) = self.frame.cursor?;
        let m = &self.metrics;
        Some(Bounds::new(
            element_bounds.origin
                + point(
                    px(PAD) + m.cell_w * col as f32,
                    px(PAD) + m.line_h * row as f32,
                ),
            size(m.cell_w, m.line_h),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// Test hooks for runs nobody watches (GNOME refuses scripted screenshots):
/// MANDOR_AUTOTYPE types a string through the normal input path one key at a time,
/// then erases it, never pressing Enter; MANDOR_DUMP_SECS writes the visible grid to
/// /tmp/mandor-native-dump.txt after that many seconds.
fn spawn_test_hooks(cx: &mut Context<TermView>) {
    if let Ok(text) = std::env::var("MANDOR_AUTOTYPE") {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(6))
                .await;
            let keys: Vec<String> = text
                .chars()
                .map(String::from)
                .chain(std::iter::repeat_n("\x7f".to_owned(), text.chars().count()))
                .collect();
            for k in keys {
                if this.update(cx, |v, _| v.send(&k)).is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
            }
        })
        .detach();
    }
    if let Some(secs) = std::env::var("MANDOR_DUMP_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
    {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(secs))
                .await;
            let _ = this.update(cx, |v, _| {
                let f = &v.frame;
                let mut out = String::new();
                let (mut colored, mut wide, mut nonascii) = (0, 0, 0);
                for row in 0..f.rows {
                    for c in &f.cells[row * f.cols..(row + 1) * f.cols] {
                        if c.flags & flags::SPACER != 0 {
                            continue;
                        }
                        if c.fg != f.default_fg && !c.text.trim().is_empty() {
                            colored += 1;
                        }
                        if c.flags & flags::WIDE != 0 {
                            wide += 1;
                        }
                        if !c.text.is_ascii() {
                            nonascii += 1;
                        }
                        out.push_str(if c.text.is_empty() { " " } else { &c.text });
                    }
                    out.push('\n');
                }
                let _ = std::fs::write("/tmp/mandor-native-dump.txt", &out);
                println!(
                    "DUMP {}x{} cursor {:?} coloured {colored} wide {wide} non-ascii {nonascii}",
                    f.cols, f.rows, f.cursor
                );
            });
        })
        .detach();
    }
}
