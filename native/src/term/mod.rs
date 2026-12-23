//! Terminal emulation behind one small trait, so the renderer can compare cores.

/// The same behaviour checks for every core; `$new` is its `(cols, rows)` constructor.
#[cfg(test)]
macro_rules! emulator_tests {
    ($new:path) => {
        use crate::term::{Emulator, Frame, SelectKind, flags, palette};

        fn row_text(f: &Frame, row: usize) -> String {
            f.cells[row * f.cols..(row + 1) * f.cols]
                .iter()
                .filter(|c| c.flags & flags::SPACER == 0)
                .map(|c| if c.text.is_empty() { " " } else { &c.text })
                .collect::<String>()
                .trim_end()
                .to_owned()
        }

        #[test]
        fn colours_wide_chars_and_emoji_land_in_the_grid() {
            let mut t = $new(20, 3);
            t.write("\x1b[31mred\x1b[0m 日本 👍🏽\r\n".as_bytes());
            let mut f = Frame::default();
            t.snapshot(&mut f);
            assert_eq!(f.cells[0].fg, palette(1));
            assert_eq!(f.cells[4].text, "日");
            assert!(f.cells[4].flags & flags::WIDE != 0);
            assert!(f.cells[5].flags & flags::SPACER != 0);
            assert_eq!(row_text(&f, 0), "red 日本 👍🏽");
        }

        #[test]
        fn device_status_report_is_answered() {
            let mut t = $new(10, 3);
            assert_eq!(t.write(b"\x1b[6n"), b"\x1b[1;1R");
        }

        #[test]
        fn scrollback_and_selection_copy() {
            let mut t = $new(10, 2);
            for i in 0..5 {
                t.write(format!("line{i}\r\n").as_bytes());
            }
            t.scroll(2);
            let mut f = Frame::default();
            t.snapshot(&mut f);
            assert_eq!(row_text(&f, 0), "line2");
            t.select_start(0, 0, false, SelectKind::Simple);
            t.select_update(0, 4, true);
            assert_eq!(t.selection_text().as_deref(), Some("line2"));
            t.snapshot(&mut f);
            assert!(f.cells[0].flags & flags::SELECTED != 0);
            t.scroll_to_bottom();
            t.snapshot(&mut f);
            assert_eq!(row_text(&f, 1), "");
        }

        #[test]
        fn word_selection_grows_by_words() {
            let mut t = $new(30, 2);
            t.write(b"alpha beta gamma");
            t.select_start(0, 7, false, SelectKind::Word);
            assert_eq!(t.selection_text().as_deref(), Some("beta"));
            t.select_update(0, 12, false);
            assert_eq!(t.selection_text().as_deref(), Some("beta gamma"));
            t.select_clear();
            assert_eq!(t.selection_text(), None);
        }

        #[test]
        fn bracketed_paste_mode_is_reported() {
            let mut t = $new(10, 2);
            assert!(!t.modes().bracketed_paste);
            t.write(b"\x1b[?2004h");
            assert!(t.modes().bracketed_paste);
        }

        #[test]
        fn cursor_and_alt_screen() {
            let mut t = $new(10, 3);
            t.write(b"ab\x1b[?1049h\x1b[2;3H");
            assert!(t.modes().alt_screen);
            let mut f = Frame::default();
            t.snapshot(&mut f);
            assert_eq!(f.cursor.map(|c| (c.0, c.1)), Some((1, 2)));
        }
    };
}
#[cfg(test)]
pub(crate) use emulator_tests;

#[cfg(feature = "alacritty")]
pub mod alacritty;
#[cfg(feature = "ghostty")]
pub mod ghostty;

pub type Rgb = [u8; 3];

pub mod flags {
    pub const BOLD: u16 = 1;
    pub const ITALIC: u16 = 2;
    pub const UNDERLINE: u16 = 4;
    pub const STRIKE: u16 = 8;
    pub const DIM: u16 = 16;
    /// The first half of a double-width glyph; the next cell is its spacer.
    pub const WIDE: u16 = 32;
    /// The second half of a double-width glyph: draw nothing.
    pub const SPACER: u16 = 64;
    pub const SELECTED: u16 = 128;
}

#[derive(Clone, Default, PartialEq)]
pub struct Cell {
    /// The grapheme: a char plus any zero-width joiners or combining marks.
    pub text: String,
    pub fg: Rgb,
    pub bg: Rgb,
    pub flags: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CursorShape {
    Block,
    Beam,
    Underline,
    Hidden,
}

#[derive(Default)]
pub struct Frame {
    pub cols: usize,
    pub rows: usize,
    /// Row-major, `rows * cols`.
    pub cells: Vec<Cell>,
    pub cursor: Option<(usize, usize, CursorShape)>,
    pub default_bg: Rgb,
    pub default_fg: Rgb,
}

#[derive(Clone, Copy, Default)]
pub struct Modes {
    pub bracketed_paste: bool,
    pub app_cursor: bool,
    pub mouse_tracking: bool,
    pub sgr_mouse: bool,
    pub alt_screen: bool,
}

pub trait Emulator: Send {
    fn name(&self) -> &'static str;
    /// Feed output bytes; returns bytes the terminal wants sent back to the PTY
    /// (device status replies and the like).
    fn write(&mut self, bytes: &[u8]) -> Vec<u8>;
    fn resize(&mut self, cols: usize, rows: usize);
    fn snapshot(&self, frame: &mut Frame);
    fn modes(&self) -> Modes;
    /// Positive scrolls back into history.
    fn scroll(&mut self, lines: i32);
    fn scroll_to_bottom(&mut self);
    fn select_start(&mut self, row: usize, col: usize, right_half: bool, kind: SelectKind);
    fn select_update(&mut self, row: usize, col: usize, right_half: bool);
    fn select_clear(&mut self);
    fn selection_text(&self) -> Option<String>;
    fn title(&self) -> Option<String>;
}

#[derive(Clone, Copy)]
pub enum SelectKind {
    Simple,
    Word,
    Line,
}

pub fn new_emulator(cols: usize, rows: usize) -> Box<dyn Emulator> {
    let want = std::env::var("MANDOR_TERM_CORE").unwrap_or_default();
    #[cfg(feature = "ghostty")]
    if want == "ghostty" || !cfg!(feature = "alacritty") {
        return Box::new(ghostty::Ghostty::new(cols, rows));
    }
    let _ = want;
    #[cfg(feature = "alacritty")]
    return Box::new(alacritty::Alacritty::new(cols, rows));
    #[allow(unreachable_code)]
    {
        unreachable!("build with the alacritty or ghostty feature")
    }
}

/// xterm's 256-colour palette with a dark theme for the first 16.
pub fn palette(i: u8) -> Rgb {
    const BASE: [Rgb; 16] = [
        [0x1d, 0x1f, 0x21],
        [0xe0, 0x6c, 0x75],
        [0x98, 0xc3, 0x79],
        [0xe5, 0xc0, 0x7b],
        [0x61, 0xaf, 0xef],
        [0xc6, 0x78, 0xdd],
        [0x56, 0xb6, 0xc2],
        [0xc8, 0xcc, 0xd4],
        [0x5c, 0x63, 0x70],
        [0xef, 0x83, 0x8b],
        [0xb5, 0xdd, 0x96],
        [0xf2, 0xd3, 0x9b],
        [0x84, 0xc4, 0xf7],
        [0xd8, 0x9b, 0xea],
        [0x7f, 0xd0, 0xdb],
        [0xff, 0xff, 0xff],
    ];
    match i {
        0..=15 => BASE[i as usize],
        16..=231 => {
            let i = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            [level(i / 36), level((i / 6) % 6), level(i % 6)]
        }
        _ => {
            let v = 8 + (i - 232) * 10;
            [v, v, v]
        }
    }
}

pub const DEFAULT_FG: Rgb = [0xd4, 0xd4, 0xd4];
pub const DEFAULT_BG: Rgb = [0x16, 0x18, 0x1b];
pub const CURSOR: Rgb = [0xd4, 0xd4, 0xd4];
pub const SELECTION_BG: Rgb = [0x3a, 0x4a, 0x66];
