use std::cell::RefCell;

use ghostty_vt::render::{CellIterator, CursorVisualStyle, RowIterator};
use ghostty_vt::screen::{CellWide, Screen};
use ghostty_vt::selection::{FormatOptions, SelectLineOptions, SelectWordOptions, Selection};
use ghostty_vt::style::{Palette, RgbColor, Underline};
use ghostty_vt::terminal::{Mode, Point, PointCoordinate, PointSpace, ScrollViewport};
use ghostty_vt::{Event, RenderState, Terminal, TerminalOptions};

use super::{
    CURSOR, Cell, CursorShape, DEFAULT_BG, DEFAULT_FG, Emulator, Frame, Modes, Rgb, SelectKind,
    flags, palette,
};

/// Roughly the 10,000 lines the alacritty core keeps, at 200 columns.
const SCROLLBACK_BYTES: usize = 16 * 1024 * 1024;

pub struct Ghostty {
    term: Terminal,
    render: RefCell<Render>,
    title: Option<String>,
    anchor: Option<(PointCoordinate, SelectKind)>,
}

struct Render {
    state: RenderState,
    rows: RowIterator,
    cells: CellIterator,
}

// libghostty-vt objects are plain heap state with no thread affinity; the view
// only touches them behind a Mutex, one thread at a time.
unsafe impl Send for Ghostty {}

fn rgb(c: Rgb) -> RgbColor {
    RgbColor {
        r: c[0],
        g: c[1],
        b: c[2],
    }
}

fn from_rgb(c: RgbColor) -> Rgb {
    [c.r, c.g, c.b]
}

impl Ghostty {
    pub fn new(cols: usize, rows: usize) -> Self {
        let mut term = Terminal::new(TerminalOptions {
            cols: cols as u16,
            rows: rows as u16,
            max_scrollback: SCROLLBACK_BYTES,
        })
        .expect("create ghostty terminal");
        let pal = Palette(std::array::from_fn(|i| rgb(palette(i as u8))));
        term.set_default_color_palette(Some(pal))
            .and_then(|t| t.set_default_fg_color(Some(rgb(DEFAULT_FG))))
            .and_then(|t| t.set_default_bg_color(Some(rgb(DEFAULT_BG))))
            .and_then(|t| t.set_default_cursor_color(Some(rgb(CURSOR))))
            .expect("configure ghostty colours");
        Self {
            term,
            render: RefCell::new(Render {
                state: RenderState::new().expect("render state"),
                rows: RowIterator::new().expect("row iterator"),
                cells: CellIterator::new().expect("cell iterator"),
            }),
            title: None,
            anchor: None,
        }
    }

    /// A viewport cell in screen coordinates, which stay put while scrolling.
    fn screen_point(&self, row: usize, col: usize) -> Option<PointCoordinate> {
        let at = self
            .term
            .grid_ref(Point::Viewport(PointCoordinate {
                x: col as u16,
                y: row as u32,
            }))
            .ok()?;
        self.term
            .point_from_grid_ref(&at, PointSpace::Screen)
            .ok()
            .flatten()
    }

    /// The span `kind` covers at `p`, as ordered screen points.
    fn span(
        &self,
        p: PointCoordinate,
        kind: SelectKind,
    ) -> Option<(PointCoordinate, PointCoordinate)> {
        let at = self.term.grid_ref(Point::Screen(p)).ok()?;
        let sel = match kind {
            SelectKind::Simple => return Some((p, p)),
            SelectKind::Word => self.term.select_word(SelectWordOptions::new(at)),
            SelectKind::Line => self.term.select_line(SelectLineOptions::new(at)),
        }
        .ok()
        .flatten()?;
        let point = |r| {
            self.term
                .point_from_grid_ref(&r, PointSpace::Screen)
                .ok()
                .flatten()
        };
        Some((point(sel.start())?, point(sel.end())?))
    }

    fn set_selection(&self, from: PointCoordinate, to: PointCoordinate) {
        let (Ok(a), Ok(b)) = (
            self.term.grid_ref(Point::Screen(from)),
            self.term.grid_ref(Point::Screen(to)),
        ) else {
            return;
        };
        let _ = self.term.set_selection(Some(&Selection::new(a, b, false)));
    }
}

fn key(p: PointCoordinate) -> (u32, u16) {
    (p.y, p.x)
}

impl Emulator for Ghostty {
    fn name(&self) -> &'static str {
        "libghostty-vt"
    }

    fn write(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.term.vt_write(bytes);
        let mut reply = Vec::new();
        for event in self.term.events() {
            match event {
                Event::PtyWrite(b) => reply.extend(b),
                Event::TitleChanged(t) => self.title = Some(t),
                _ => {}
            }
        }
        reply
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        let _ = self.term.resize(cols as u16, rows as u16, 1, 1);
    }

    fn snapshot(&self, frame: &mut Frame) {
        let mut guard = self.render.borrow_mut();
        let Render { state, rows, cells } = &mut *guard;
        let Ok(snap) = state.update(&self.term) else {
            return;
        };
        let cols = snap.cols().unwrap_or(0) as usize;
        let nrows = snap.rows().unwrap_or(0) as usize;
        frame.cols = cols;
        frame.rows = nrows;
        frame.default_bg = DEFAULT_BG;
        frame.default_fg = DEFAULT_FG;
        frame.cells.clear();
        frame.cells.resize(cols * nrows, Cell::default());
        let Ok(mut row_iter) = rows.update(&snap) else {
            return;
        };
        let mut row = 0;
        while let Some(r) = row_iter.next() {
            if row >= nrows {
                break;
            }
            let Ok(mut cell_iter) = cells.update(r) else {
                break;
            };
            let mut col = 0;
            while let Some(c) = cell_iter.next() {
                if col >= cols {
                    break;
                }
                let out = &mut frame.cells[row * cols + col];
                col += 1;
                let style = c.style().unwrap_or_default();
                let mut fg = c.fg_color().ok().flatten().map_or(DEFAULT_FG, from_rgb);
                let mut bg = c.bg_color().ok().flatten().map_or(DEFAULT_BG, from_rgb);
                let mut f = 0;
                if style.bold {
                    f |= flags::BOLD;
                }
                if style.italic {
                    f |= flags::ITALIC;
                }
                if style.underline != Underline::None {
                    f |= flags::UNDERLINE;
                }
                if style.strikethrough {
                    f |= flags::STRIKE;
                }
                if style.faint {
                    f |= flags::DIM;
                }
                match c.raw_cell().and_then(|raw| raw.wide()) {
                    Ok(CellWide::Wide) => f |= flags::WIDE,
                    Ok(CellWide::SpacerTail | CellWide::SpacerHead) => f |= flags::SPACER,
                    _ => {}
                }
                if style.inverse {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if c.is_selected().unwrap_or(false) {
                    f |= flags::SELECTED;
                }
                out.text.clear();
                if !style.invisible {
                    let _ = c.graphemes_utf8(&mut out.text);
                }
                out.fg = fg;
                out.bg = bg;
                out.flags = f;
            }
            row += 1;
        }
        let cursor = snap.cursor().ok();
        frame.cursor = cursor.and_then(|c| {
            let at = c.viewport?;
            let shape = if !c.visible {
                CursorShape::Hidden
            } else {
                match c.visual_style {
                    CursorVisualStyle::Bar => CursorShape::Beam,
                    CursorVisualStyle::Underline => CursorShape::Underline,
                    _ => CursorShape::Block,
                }
            };
            Some((at.y as usize, at.x as usize, shape))
        });
        let _ = snap.clean();
    }

    fn modes(&self) -> Modes {
        let on = |m| self.term.mode(m).unwrap_or(false);
        Modes {
            bracketed_paste: on(Mode::BRACKETED_PASTE),
            app_cursor: on(Mode::DECCKM),
            mouse_tracking: self.term.is_mouse_tracking().unwrap_or(false),
            sgr_mouse: on(Mode::SGR_MOUSE),
            alt_screen: self.term.active_screen().ok() == Some(Screen::Alternate),
        }
    }

    fn scroll(&mut self, lines: i32) {
        self.term
            .scroll_viewport(ScrollViewport::Delta(-(lines as isize)));
    }

    fn scroll_to_bottom(&mut self) {
        self.term.scroll_viewport(ScrollViewport::Bottom);
    }

    fn select_start(&mut self, row: usize, col: usize, _right_half: bool, kind: SelectKind) {
        let _ = self.term.set_selection(None);
        self.anchor = self.screen_point(row, col).map(|p| (p, kind));
        if let Some((p, kind @ (SelectKind::Word | SelectKind::Line))) = self.anchor {
            if let Some((a, b)) = self.span(p, kind) {
                self.set_selection(a, b);
            }
        }
    }

    fn select_update(&mut self, row: usize, col: usize, right_half: bool) {
        let (Some((anchor, kind)), Some(head)) = (self.anchor, self.screen_point(row, col)) else {
            return;
        };
        if matches!(kind, SelectKind::Simple) && key(head) == key(anchor) && !right_half {
            let _ = self.term.set_selection(None);
            return;
        }
        let (Some(a), Some(h)) = (self.span(anchor, kind), self.span(head, kind)) else {
            return;
        };
        let from = if key(h.0) < key(a.0) { h.0 } else { a.0 };
        let to = if key(h.1) > key(a.1) { h.1 } else { a.1 };
        self.set_selection(from, to);
    }

    fn select_clear(&mut self) {
        self.anchor = None;
        let _ = self.term.set_selection(None);
    }

    fn selection_text(&self) -> Option<String> {
        let opts = FormatOptions::new().with_unwrap(true).with_trim(true);
        let bytes = self.term.format_selection_alloc(opts).ok().flatten()?;
        Some(String::from_utf8_lossy(&bytes).into_owned()).filter(|s| !s.is_empty())
    }

    fn title(&self) -> Option<String> {
        self.title.clone()
    }
}

#[cfg(test)]
mod tests {
    super::super::emulator_tests!(super::Ghostty::new);
}
