//! In a browser there is no emulator: a terminal only says so.

use super::{At, Cell, Colors, Frame, Modes, SelectKind};

const WORDS: [&str; 3] = [
    "The terminal view doesn't work in the browser yet.",
    "Switch this session to the chat view in its menu,",
    "or open it in the desktop window.",
];

pub struct Emulator {
    size: (usize, usize),
    colors: Colors,
}

impl Emulator {
    pub fn new(cols: usize, rows: usize, colors: Colors) -> Self {
        Self {
            size: (cols, rows),
            colors,
        }
    }

    pub fn set_colors(&mut self, colors: Colors) {
        self.colors = colors;
    }

    pub fn write(&mut self, _: &[u8]) -> Vec<u8> {
        Vec::new()
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.size = (cols, rows);
    }

    pub fn snapshot(&self, frame: &mut Frame) {
        (frame.cols, frame.rows) = self.size;
        frame.cursor = None;
        let cell = |c| Cell {
            c,
            more: None,
            fg: self.colors.fg,
            bg: self.colors.bg,
            flags: 0,
        };
        frame.cells.clear();
        for row in 0..frame.rows {
            let words = WORDS.get(row).copied().unwrap_or_default().chars();
            let line = words.chain(std::iter::repeat(' ')).take(frame.cols);
            frame.cells.extend(line.map(cell));
        }
    }

    pub fn modes(&self) -> Modes {
        Modes::default()
    }

    pub fn scroll(&mut self, _: i32) {}

    pub fn scroll_to_bottom(&mut self) {}

    pub fn scrolled_back(&self) -> bool {
        false
    }

    pub fn select_start(&mut self, _: At, _: SelectKind) {}

    pub fn select_update(&mut self, _: At) {}

    pub fn select_clear(&mut self) {}

    pub fn selection_text(&self) -> Option<String> {
        None
    }

    pub fn take_copied(&mut self) -> Option<String> {
        None
    }
}
