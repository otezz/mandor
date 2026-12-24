//! A terminal's screen: the emulator that keeps it, and what it takes to draw one.

#[cfg(not(target_arch = "wasm32"))]
mod emulator;
#[cfg(target_arch = "wasm32")]
#[path = "none.rs"]
mod emulator;
pub mod keys;

pub use emulator::Emulator;

use crate::theme::{Rgba, TermColors};

/// Whether terminals can be shown and used here.
pub const WORKS: bool = cfg!(not(target_arch = "wasm32"));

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

#[derive(Clone, PartialEq, Hash)]
pub struct Cell {
    pub c: char,
    /// Joiners and combining marks after it.
    pub more: Option<Box<str>>,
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
    /// Row, column and shape.
    pub cursor: Option<(usize, usize, CursorShape)>,
}

impl Frame {
    pub fn row(&self, row: usize) -> &[Cell] {
        &self.cells[row * self.cols..(row + 1) * self.cols]
    }
}

#[derive(Clone, Copy, Default)]
pub struct Modes {
    pub bracketed_paste: bool,
    pub app_cursor: bool,
    /// The program wants to hear of clicks and the wheel, and of moves with a button down.
    pub mouse: bool,
    pub mouse_drag: bool,
    pub alt_screen: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum SelectKind {
    Simple,
    Word,
    Line,
}

/// A place on the screen, and which half of the cell the pointer is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct At {
    pub row: usize,
    pub col: usize,
    pub right_half: bool,
}

/// The colours a terminal starts with; programs can change them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Colors {
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor: Rgb,
    pub selection: Rgb,
    pub ansi: [Rgb; 16],
}

impl Colors {
    pub fn new(t: &TermColors) -> Self {
        let solid = |c: Rgba| c.over(t.background);
        Self {
            fg: solid(t.foreground),
            bg: solid(t.background),
            cursor: solid(t.cursor),
            selection: solid(t.selection_background),
            ansi: t.ansi.map(solid),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    /// xterm's 256 colours, the first 16 from the theme.
    fn indexed(&self, i: u8) -> Rgb {
        match i {
            0..=15 => self.ansi[usize::from(i)],
            16..=231 => {
                let i = i - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                [level(i / 36), level((i / 6) % 6), level(i % 6)]
            }
            _ => [8 + (i - 232) * 10; 3],
        }
    }
}
