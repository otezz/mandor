use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode, viewport_to_point};
use alacritty_terminal::vte::ansi::{
    Color, CursorShape as ACursor, NamedColor, Processor, StdSyncHandler,
};

use super::{
    CURSOR, Cell, CursorShape, DEFAULT_BG, DEFAULT_FG, Emulator, Frame, Modes, Rgb, SelectKind,
    flags, palette,
};

const SCROLLBACK: usize = 10_000;

#[derive(Clone, Default)]
struct Listener(Arc<Mutex<ListenerState>>);

#[derive(Default)]
struct ListenerState {
    reply: Vec<u8>,
    title: Option<String>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let mut s = self.0.lock().unwrap();
        match event {
            Event::PtyWrite(text) => s.reply.extend_from_slice(text.as_bytes()),
            Event::Title(t) => s.title = Some(t),
            Event::ResetTitle => s.title = None,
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

pub struct Alacritty {
    term: Term<Listener>,
    parser: Processor<StdSyncHandler>,
    listener: Listener,
}

impl Alacritty {
    pub fn new(cols: usize, rows: usize) -> Self {
        let listener = Listener::default();
        let config = Config {
            scrolling_history: SCROLLBACK,
            ..Config::default()
        };
        Self {
            term: Term::new(config, &Size { cols, rows }, listener.clone()),
            parser: Processor::new(),
            listener,
        }
    }

    fn point(&self, row: usize, col: usize) -> Point {
        let offset = self.term.grid().display_offset();
        viewport_to_point(offset, Point::new(row, Column(col)))
    }
}

fn rgb(color: Color, colors: &alacritty_terminal::term::color::Colors, fg: bool) -> Rgb {
    match color {
        Color::Spec(c) => [c.r, c.g, c.b],
        Color::Indexed(i) => match colors[i as usize] {
            Some(c) => [c.r, c.g, c.b],
            None => palette(i),
        },
        Color::Named(n) => {
            if let Some(c) = colors[n] {
                return [c.r, c.g, c.b];
            }
            match n {
                NamedColor::Foreground | NamedColor::BrightForeground => DEFAULT_FG,
                NamedColor::Background => DEFAULT_BG,
                NamedColor::Cursor => CURSOR,
                NamedColor::DimForeground => [0x9a, 0x9a, 0x9a],
                n if (n as usize) < 16 => palette(n as u8),
                n if (n as usize) >= NamedColor::DimBlack as usize => {
                    let base = palette((n as usize - NamedColor::DimBlack as usize) as u8);
                    base.map(|v| (v as u16 * 2 / 3) as u8)
                }
                _ if fg => DEFAULT_FG,
                _ => DEFAULT_BG,
            }
        }
    }
}

impl Emulator for Alacritty {
    fn name(&self) -> &'static str {
        "alacritty_terminal 0.26"
    }

    fn write(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.parser.advance(&mut self.term, bytes);
        std::mem::take(&mut self.listener.0.lock().unwrap().reply)
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        self.term.resize(Size { cols, rows });
    }

    fn snapshot(&self, frame: &mut Frame) {
        let content = self.term.renderable_content();
        let cols = self.term.columns();
        let rows = self.term.screen_lines();
        frame.cols = cols;
        frame.rows = rows;
        frame.default_bg = DEFAULT_BG;
        frame.default_fg = DEFAULT_FG;
        frame.cells.clear();
        frame.cells.resize(cols * rows, Cell::default());
        let offset = content.display_offset as i32;
        let selection = content.selection;
        for item in content.display_iter {
            let row = item.point.line.0 + offset;
            if row < 0 || row as usize >= rows {
                continue;
            }
            let col = item.point.column.0;
            let c = item.cell;
            let mut fg = rgb(c.fg, content.colors, true);
            let mut bg = rgb(c.bg, content.colors, false);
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
            let mut text = String::new();
            if !c.flags.contains(Flags::HIDDEN) {
                text.push(c.c);
                if let Some(extra) = c.zerowidth() {
                    text.extend(extra);
                }
            }
            frame.cells[row as usize * cols + col] = Cell {
                text,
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

    fn modes(&self) -> Modes {
        let m = self.term.mode();
        Modes {
            bracketed_paste: m.contains(TermMode::BRACKETED_PASTE),
            app_cursor: m.contains(TermMode::APP_CURSOR),
            mouse_tracking: m.intersects(TermMode::MOUSE_MODE),
            sgr_mouse: m.contains(TermMode::SGR_MOUSE),
            alt_screen: m.contains(TermMode::ALT_SCREEN),
        }
    }

    fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    fn select_start(&mut self, row: usize, col: usize, right_half: bool, kind: SelectKind) {
        let ty = match kind {
            SelectKind::Simple => SelectionType::Simple,
            SelectKind::Word => SelectionType::Semantic,
            SelectKind::Line => SelectionType::Lines,
        };
        let side = if right_half { Side::Right } else { Side::Left };
        self.term.selection = Some(Selection::new(ty, self.point(row, col), side));
    }

    fn select_update(&mut self, row: usize, col: usize, right_half: bool) {
        let point = self.point(row, col);
        let side = if right_half { Side::Right } else { Side::Left };
        if let Some(sel) = self.term.selection.as_mut() {
            sel.update(point, side);
        }
    }

    fn select_clear(&mut self) {
        self.term.selection = None;
    }

    fn selection_text(&self) -> Option<String> {
        self.term.selection_to_string().filter(|s| !s.is_empty())
    }

    fn title(&self) -> Option<String> {
        self.listener.0.lock().unwrap().title.clone()
    }
}

#[cfg(test)]
mod tests {
    super::super::emulator_tests!(super::Alacritty::new);
}
