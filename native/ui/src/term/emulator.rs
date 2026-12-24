use std::sync::{Arc, Mutex};
use std::time::Duration;

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors as Changed;
use alacritty_terminal::term::{Config, Term, TermMode, viewport_to_point};
use alacritty_terminal::vte::ansi::{
    Color, CursorShape as ACursor, NamedColor, Processor, Rgb as ARgb, Timeout,
};

use super::{At, Cell, Colors, CursorShape, Frame, Modes, Rgb, SelectKind, flags};

const SCROLLBACK: usize = 10_000;

/// Whether a program holds the screen back until it has drawn all of it. Without a clock, which
/// a browser has none of here: it ends when the program says so or has written too much.
#[derive(Default)]
struct Held(bool);

impl Timeout for Held {
    fn set_timeout(&mut self, _: Duration) {
        self.0 = true;
    }

    fn clear_timeout(&mut self) {
        self.0 = false;
    }

    fn pending_timeout(&self) -> bool {
        self.0
    }
}

#[derive(Clone, Default)]
struct Listener(Arc<Mutex<ListenerState>>);

#[derive(Default)]
struct ListenerState {
    colors: Option<Colors>,
    reply: Vec<u8>,
    copied: Option<String>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let mut s = self.0.lock().unwrap();
        match event {
            Event::PtyWrite(text) => s.reply.extend_from_slice(text.as_bytes()),
            Event::ClipboardStore(_, text) => s.copied = Some(text),
            // Programs ask for the background to tell a dark theme from a light one.
            Event::ColorRequest(i, format) => {
                let Some(colors) = &s.colors else { return };
                let [r, g, b] = match i {
                    256 => colors.fg,
                    257 => colors.bg,
                    258 => colors.cursor,
                    i => colors.indexed(i as u8),
                };
                let answer = format(ARgb { r, g, b });
                s.reply.extend_from_slice(answer.as_bytes());
            }
            _ => {}
        }
    }
}

struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

pub struct Emulator {
    term: Term<Listener>,
    parser: Processor<Held>,
    listener: Listener,
    colors: Colors,
}

fn rgb(color: Color, changed: &Changed, colors: &Colors, fg: bool) -> Rgb {
    let own = match color {
        Color::Spec(c) => return [c.r, c.g, c.b],
        Color::Indexed(i) => changed[usize::from(i)],
        Color::Named(n) => changed[n],
    };
    if let Some(c) = own {
        return [c.r, c.g, c.b];
    }
    let dim = |c: Rgb| c.map(|v| (u16::from(v) * 2 / 3) as u8);
    match color {
        Color::Indexed(i) => colors.indexed(i),
        Color::Named(NamedColor::Background) => colors.bg,
        Color::Named(NamedColor::Cursor) => colors.cursor,
        Color::Named(NamedColor::DimForeground) => dim(colors.fg),
        Color::Named(n) if (n as usize) < 16 => colors.ansi[n as usize],
        Color::Named(n)
            if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize)
                .contains(&(n as usize)) =>
        {
            dim(colors.ansi[n as usize - NamedColor::DimBlack as usize])
        }
        _ if fg => colors.fg,
        _ => colors.bg,
    }
}

impl Emulator {
    pub fn new(cols: usize, rows: usize, colors: Colors) -> Self {
        let listener = Listener::default();
        listener.0.lock().unwrap().colors = Some(colors);
        let config = Config {
            scrolling_history: SCROLLBACK,
            ..Config::default()
        };
        Self {
            term: Term::new(config, &Size { cols, rows }, listener.clone()),
            parser: Processor::new(),
            listener,
            colors,
        }
    }

    pub fn set_colors(&mut self, colors: Colors) {
        self.colors = colors;
        self.listener.0.lock().unwrap().colors = Some(colors);
    }

    fn point(&self, at: At) -> (Point, Side) {
        let offset = self.term.grid().display_offset();
        let point = viewport_to_point(offset, Point::new(at.row, Column(at.col)));
        let side = if at.right_half {
            Side::Right
        } else {
            Side::Left
        };
        (point, side)
    }

    /// Takes output, and returns what the terminal answers to the program: device status
    /// reports, colours.
    pub fn write(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.parser.advance(&mut self.term, bytes);
        std::mem::take(&mut self.listener.0.lock().unwrap().reply)
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.term.resize(Size { cols, rows });
    }

    pub fn snapshot(&self, frame: &mut Frame) {
        let content = self.term.renderable_content();
        let cols = self.term.columns();
        let rows = self.term.screen_lines();
        frame.cols = cols;
        frame.rows = rows;
        let blank = Cell {
            c: ' ',
            more: None,
            fg: self.colors.fg,
            bg: self.colors.bg,
            flags: 0,
        };
        frame.cells.clear();
        frame.cells.resize(cols * rows, blank);
        let offset = content.display_offset as i32;
        let selection = content.selection;
        for item in content.display_iter {
            let row = item.point.line.0 + offset;
            if row < 0 || row as usize >= rows {
                continue;
            }
            let col = item.point.column.0;
            let c = item.cell;
            let mut fg = rgb(c.fg, content.colors, &self.colors, true);
            let mut bg = rgb(c.bg, content.colors, &self.colors, false);
            let mut f = 0;
            if c.flags.contains(Flags::BOLD) {
                f |= flags::BOLD;
            }
            if c.flags.contains(Flags::ITALIC) {
                f |= flags::ITALIC;
            }
            if c.flags.intersects(Flags::ALL_UNDERLINES) {
                f |= flags::UNDERLINE;
            }
            if c.flags.contains(Flags::STRIKEOUT) {
                f |= flags::STRIKE;
            }
            if c.flags.contains(Flags::DIM) {
                f |= flags::DIM;
            }
            if c.flags.contains(Flags::WIDE_CHAR) {
                f |= flags::WIDE;
            }
            if c.flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                f |= flags::SPACER;
            }
            if c.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if selection.is_some_and(|s| s.contains(item.point)) {
                f |= flags::SELECTED;
            }
            let hidden = c.flags.contains(Flags::HIDDEN);
            let more = c.zerowidth().filter(|_| !hidden);
            frame.cells[row as usize * cols + col] = Cell {
                c: if hidden || c.c == '\t' { ' ' } else { c.c },
                more: more.map(|m| m.iter().collect()),
                fg,
                bg,
                flags: f,
            };
        }
        let cursor = content.cursor;
        let crow = cursor.point.line.0 + offset;
        frame.cursor = (crow >= 0 && (crow as usize) < rows).then(|| {
            let shape = match cursor.shape {
                ACursor::Block => CursorShape::Block,
                ACursor::Beam => CursorShape::Beam,
                ACursor::Underline => CursorShape::Underline,
                ACursor::HollowBlock => CursorShape::Block,
                ACursor::Hidden => CursorShape::Hidden,
            };
            (crow as usize, cursor.point.column.0, shape)
        });
    }

    pub fn modes(&self) -> Modes {
        let m = self.term.mode();
        Modes {
            bracketed_paste: m.contains(TermMode::BRACKETED_PASTE),
            app_cursor: m.contains(TermMode::APP_CURSOR),
            mouse: m.intersects(TermMode::MOUSE_MODE) && m.contains(TermMode::SGR_MOUSE),
            mouse_drag: m.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION),
            alt_screen: m.contains(TermMode::ALT_SCREEN),
        }
    }

    /// Up into what scrolled away, or down again when negative.
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    /// Whether older lines are on screen than the last ones.
    pub fn scrolled_back(&self) -> bool {
        self.term.grid().display_offset() > 0
    }

    pub fn select_start(&mut self, at: At, kind: SelectKind) {
        let ty = match kind {
            SelectKind::Simple => SelectionType::Simple,
            SelectKind::Word => SelectionType::Semantic,
            SelectKind::Line => SelectionType::Lines,
        };
        let (point, side) = self.point(at);
        self.term.selection = Some(Selection::new(ty, point, side));
    }

    pub fn select_update(&mut self, at: At) {
        let (point, side) = self.point(at);
        if let Some(sel) = self.term.selection.as_mut() {
            sel.update(point, side);
        }
    }

    pub fn select_clear(&mut self) {
        self.term.selection = None;
    }

    pub fn selection_text(&self) -> Option<String> {
        self.term.selection_to_string().filter(|s| !s.is_empty())
    }

    /// What the program asked to have copied since the last call.
    pub fn take_copied(&mut self) -> Option<String> {
        self.listener.0.lock().unwrap().copied.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLORS: Colors = Colors {
        fg: [200; 3],
        bg: [10; 3],
        cursor: [250; 3],
        selection: [50; 3],
        ansi: [[1; 3]; 16],
    };

    fn new(cols: usize, rows: usize) -> Emulator {
        Emulator::new(cols, rows, COLORS)
    }

    fn at(row: usize, col: usize, right_half: bool) -> At {
        At {
            row,
            col,
            right_half,
        }
    }

    fn row_text(f: &Frame, row: usize) -> String {
        let mut text = String::new();
        for c in f.row(row).iter().filter(|c| c.flags & flags::SPACER == 0) {
            text.push(c.c);
            text.push_str(c.more.as_deref().unwrap_or_default());
        }
        text.trim_end().to_owned()
    }

    fn frame(t: &Emulator) -> Frame {
        let mut f = Frame::default();
        t.snapshot(&mut f);
        f
    }

    #[test]
    fn colours_wide_chars_and_emoji_land_in_the_grid() {
        let mut t = new(20, 3);
        t.write("\x1b[31mred\x1b[0m 日本 👍🏽\r\n".as_bytes());
        let f = frame(&t);
        assert_eq!(f.cells[0].fg, COLORS.ansi[1]);
        assert_eq!(f.cells[4].c, '日');
        assert!(f.cells[4].flags & flags::WIDE != 0);
        assert!(f.cells[5].flags & flags::SPACER != 0);
        assert_eq!(row_text(&f, 0), "red 日本 👍🏽");
    }

    #[test]
    fn a_new_theme_recolours_what_is_there() {
        let mut t = new(5, 1);
        t.write(b"\x1b[31ma\x1b[38;5;196mb");
        t.set_colors(Colors {
            ansi: [[9; 3]; 16],
            ..COLORS
        });
        let f = frame(&t);
        assert_eq!((f.cells[0].fg, f.cells[1].fg), ([9; 3], [255, 0, 0]));
    }

    #[test]
    fn the_program_gets_its_answers() {
        let mut t = new(10, 3);
        assert_eq!(t.write(b"\x1b[6n"), b"\x1b[1;1R");
        let background = t.write(b"\x1b]11;?\x07");
        assert_eq!(background, b"\x1b]11;rgb:0a0a/0a0a/0a0a\x07");
    }

    #[test]
    fn a_program_can_copy_but_not_read_the_clipboard() {
        let mut t = new(10, 3);
        assert!(t.write(b"\x1b]52;c;aGk=\x07\x1b]52;c;?\x07").is_empty());
        assert_eq!(t.take_copied().as_deref(), Some("hi"));
        assert_eq!(t.take_copied(), None);
    }

    #[test]
    fn scrollback_and_selection_copy() {
        let mut t = new(10, 2);
        for i in 0..5 {
            t.write(format!("line{i}\r\n").as_bytes());
        }
        t.scroll(2);
        assert!(t.scrolled_back());
        assert_eq!(row_text(&frame(&t), 0), "line2");
        t.select_start(at(0, 0, false), SelectKind::Simple);
        t.select_update(at(0, 4, true));
        assert_eq!(t.selection_text().as_deref(), Some("line2"));
        assert!(frame(&t).cells[0].flags & flags::SELECTED != 0);
        t.scroll_to_bottom();
        assert!(!t.scrolled_back());
        assert_eq!(row_text(&frame(&t), 1), "");
    }

    #[test]
    fn word_selection_grows_by_words() {
        let mut t = new(30, 2);
        t.write(b"alpha beta gamma");
        t.select_start(at(0, 7, false), SelectKind::Word);
        assert_eq!(t.selection_text().as_deref(), Some("beta"));
        t.select_update(at(0, 12, false));
        assert_eq!(t.selection_text().as_deref(), Some("beta gamma"));
        t.select_clear();
        assert_eq!(t.selection_text(), None);
    }

    #[test]
    fn modes_cursor_and_alt_screen() {
        let mut t = new(10, 3);
        assert!(!t.modes().bracketed_paste && !t.modes().mouse);
        t.write(b"ab\x1b[?2004h\x1b[?1002h\x1b[?1006h\x1b[?1049h\x1b[2;3H");
        let m = t.modes();
        assert!(m.bracketed_paste && m.mouse && m.mouse_drag && m.alt_screen);
        assert_eq!(frame(&t).cursor.map(|c| (c.0, c.1)), Some((1, 2)));
    }
}
