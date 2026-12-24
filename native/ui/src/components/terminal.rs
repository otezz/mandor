use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use rune::{
    El, GridRow, Icon, ImePurpose, Span, TextDecoration, TextStyle, col, el, grid, row, text,
};

use super::icons::icon;
use crate::style::{Ui, radius, solid, space};
use crate::term::{At, Cell, Colors, CursorShape, Frame, flags};

/// Between the panel's edge and the first cell.
const EDGE: f32 = space::S3;

/// The width and height of a cell.
fn cell_size(style: TextStyle) -> (f32, f32) {
    // Measured over several, as a single advance may be rounded.
    let wide = rune::text::advance("MMMMMMMMMM", style) / 10.0;
    (wide.max(1.0), style.line_height)
}

/// How many columns and rows fit in a screen this large.
pub fn fit(style: TextStyle, w: f32, h: f32) -> (usize, usize) {
    let (cell_w, cell_h) = cell_size(style);
    let count = |space: f32, cell: f32| ((space - 2.0 * EDGE) / cell).floor().max(2.0) as usize;
    (count(w, cell_w), count(h, cell_h))
}

/// The cell under a point of the screen, or the nearest one.
pub fn cell_at(style: TextStyle, size: (usize, usize), x: f32, y: f32) -> At {
    let (cell_w, cell_h) = cell_size(style);
    let (x, y) = ((x - EDGE) / cell_w, (y - EDGE) / cell_h);
    let near = |v: f32, n: usize| (v.max(0.0) as usize).min(n.saturating_sub(1));
    At {
        row: near(y, size.1),
        col: near(x, size.0),
        right_half: x >= size.0 as f32 || (x > 0.0 && x.fract() > 0.5),
    }
}

/// How many lines a scroll of `dy` is.
pub fn lines(style: TextStyle, dy: f32) -> f32 {
    dy / style.line_height
}

/// Rows made earlier, drawn again as long as they stay the same.
#[derive(Default)]
pub struct Rows {
    made: Vec<(u64, Rc<GridRow>)>,
}

impl Rows {
    fn update(&mut self, frame: &Frame, colors: &Colors, style: TextStyle) -> Vec<Rc<GridRow>> {
        self.made.truncate(frame.rows);
        let rows = 0..frame.rows;
        rows.map(|r| {
            let cells = frame.row(r);
            let mut hash = DefaultHasher::new();
            (cells, colors, style).hash(&mut hash);
            let hash = hash.finish();
            match self.made.get(r) {
                Some((same, row)) if *same == hash => return row.clone(),
                _ => {}
            }
            let row = Rc::new(made_row(cells, colors, style));
            let made = (hash, row.clone());
            match self.made.get_mut(r) {
                Some(old) => *old = made,
                None => self.made.push(made),
            }
            row
        })
        .collect()
    }
}

fn made_row(cells: &[Cell], colors: &Colors, style: TextStyle) -> GridRow {
    let look = |c: &Cell| {
        let color = solid(c.fg);
        let dim = c.flags & flags::DIM != 0;
        (if dim { color.alpha(0.66) } else { color }, c.flags)
    };
    let mut line = String::with_capacity(cells.len());
    let mut spans: Vec<Span> = Vec::new();
    // Glyphs whose width another font decides get a cell of their own, so that they can't
    // push the rest of the row off the grid.
    let mut alone = Vec::new();
    let mut last = None;
    for (i, c) in cells.iter().enumerate() {
        let at = line.len();
        let plain = c.c.is_ascii() && c.more.is_none() && c.flags & flags::WIDE == 0;
        if !plain || c.flags & flags::SPACER != 0 {
            if !plain && c.flags & flags::SPACER == 0 {
                alone.push((i, c));
            }
            line.push(' ');
            continue;
        }
        line.push(c.c);
        let (color, f) = look(c);
        let key = (c.fg, f & (flags::BOLD | flags::ITALIC | flags::DIM));
        match spans.last_mut() {
            Some(span) if last == Some(key) && span.end as usize == at => {
                span.end = line.len() as u32;
            }
            _ => {
                let mut span = Span::new(at, line.len()).color(color);
                span.weight = (f & flags::BOLD != 0).then_some(700.0);
                span.italic = f & flags::ITALIC != 0;
                spans.push(span);
                last = Some(key);
            }
        }
    }
    // The line has one byte per column.
    let mut row = GridRow::new(line, spans, style).byte_order(true);
    for (run, c) in runs(cells, |c| match c.flags & flags::SELECTED {
        0 => c.bg,
        _ => colors.selection,
    }) {
        if c != colors.bg {
            row = row.fill(run.start as u16, run.end as u16, solid(c));
        }
    }
    for (flag, line) in [
        (flags::UNDERLINE, TextDecoration::underline as fn(_) -> _),
        (flags::STRIKE, TextDecoration::strikethrough),
    ] {
        for (run, fg) in runs(cells, |c| (c.flags & flag != 0).then_some(c.fg)) {
            if let Some(fg) = fg {
                row = row.text_decoration(line(run).color(solid(fg)));
            }
        }
    }
    for (i, c) in alone {
        let (color, f) = look(c);
        let mut style = style;
        if f & flags::BOLD != 0 {
            style.weight = 700.0;
        }
        let glyph = format!("{}{}", c.c, c.more.as_deref().unwrap_or_default());
        let wide = if f & flags::WIDE != 0 { 2 } else { 1 };
        row = row.cell(i as u16, wide, glyph, style, color);
    }
    row
}

/// The stretches of cells for which `what` is the same.
fn runs<T: PartialEq>(
    cells: &[Cell],
    what: impl Fn(&Cell) -> T,
) -> Vec<(std::ops::Range<usize>, T)> {
    let mut found: Vec<(std::ops::Range<usize>, T)> = Vec::new();
    for (i, c) in cells.iter().enumerate() {
        let value = what(c);
        match found.last_mut() {
            Some((run, same)) if *same == value => run.end = i + 1,
            _ => found.push((i..i + 1, value)),
        }
    }
    found
}

/// A terminal's screen, filling its place. `composing` is what the input method is writing.
pub fn terminal_screen(
    ui: &Ui,
    colors: &Colors,
    points: f32,
    frame: &Frame,
    rows: &mut Rows,
    focused: bool,
    composing: &str,
) -> El {
    let style = ui.terminal(points);
    let (cell_w, cell_h) = cell_size(style);
    let mut cells = grid(
        frame.cols as u16,
        cell_w,
        cell_h,
        rows.update(frame, colors, style),
    )
    .key("terminal-grid")
    .absolute(EDGE, EDGE);
    let screen = el()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .clip_rounded(0.0)
        .fill(solid(colors.bg));
    let Some((r, c, shape)) = frame.cursor else {
        return screen.child(cells);
    };
    if focused {
        cells = cells
            .grid_caret(c as u16, r as u16)
            .ime_cursor()
            .ime_purpose(ImePurpose::Terminal);
    }
    let wide = frame
        .row(r)
        .get(c)
        .is_some_and(|c| c.flags & flags::WIDE != 0);
    let w = if wide { 2.0 * cell_w } else { cell_w };
    let (x, y) = (EDGE + c as f32 * cell_w, EDGE + r as f32 * cell_h);
    let ink = solid(colors.cursor);
    let cursor = el().key("cursor").instant_changes();
    let cursor = match shape {
        CursorShape::Hidden => None,
        _ if !focused => Some(cursor.absolute(x, y).size(w, cell_h).border(1.0, ink)),
        CursorShape::Block => Some(cursor.absolute(x, y).size(w, cell_h).fill(ink.alpha(0.55))),
        CursorShape::Beam => Some(cursor.absolute(x, y).size(2.0, cell_h).fill(ink)),
        CursorShape::Underline => Some(cursor.absolute(x, y + cell_h - 2.0).size(w, 2.0).fill(ink)),
    };
    let composed = (!composing.is_empty()).then(|| {
        text(composing)
            .key("composing")
            .absolute(x, y)
            .font(style)
            .color(solid(colors.fg))
            .fill(solid(colors.selection))
    });
    screen.child(cells).children(cursor).children(composed)
}

/// What a key says: a word, or an icon with the name it has.
pub enum Cap {
    Word(&'static str),
    Icon(&'static Icon, &'static str),
}

/// A key that a phone's keyboard doesn't have. Pressing it leaves the keyboard as it is.
pub fn extra_key(ui: &Ui, cap: Cap) -> El {
    let (name, shown) = match cap {
        Cap::Word(word) => (word, text(word).font(ui.small()).color(ui.c.text)),
        Cap::Icon(i, name) => (name, icon(i, ui.c.text)),
    };
    row()
        .h(40.0)
        .min_w(44.0)
        .px(space::S2)
        .center()
        .radius(radius::SMALL)
        .fill(ui.c.control)
        .press_brightness(1.3)
        .preserve_focus_on_press(true)
        .role("button")
        .label(name)
        .child(shown)
}

/// The keys under a terminal, more of them to the side, with the `last` ones always in reach.
pub fn key_bar(
    ui: &Ui,
    keys: impl IntoIterator<Item = El>,
    last: impl IntoIterator<Item = El>,
) -> El {
    let keys = row().gap(space::S1).children(keys);
    row()
        .key("key-bar")
        .w_full()
        .padding(space::S1)
        .gap(space::S1)
        .center_y()
        .fill(ui.c.raised)
        .preserve_focus_on_press(true)
        .child(
            row()
                .key("keys")
                .grow(1.0)
                .min_w(0.0)
                .scroll_x()
                .child(keys),
        )
        .children(last)
}

/// Says something about the terminal under it, with a button to do about it.
pub fn terminal_note(ui: &Ui, words: &str, button: Option<El>) -> El {
    row()
        .key("terminal-note")
        .w_full()
        .px(space::S4)
        .py(space::S2)
        .gap(space::S3)
        .center_y()
        .fill(ui.c.raised)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(text(words).font(ui.body()).color(ui.c.quiet)),
        )
        .children(button)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::Emulator;
    use crate::theme::{DEFAULT_THEME, builtin};

    fn ui() -> Ui {
        Ui::new(&builtin()[DEFAULT_THEME], 1000.0)
    }

    #[test]
    fn points_find_their_cell() {
        let style = ui().terminal(11.0);
        let (w, h) = cell_size(style);
        let size = fit(style, 2.0 * EDGE + 10.5 * w, 2.0 * EDGE + 4.2 * h);
        assert_eq!(size, (10, 4));
        let at = |x: f32, y: f32| {
            let at = cell_at(style, size, EDGE + x * w, EDGE + y * h);
            (at.row, at.col, at.right_half)
        };
        assert_eq!(at(3.2, 1.5), (1, 3, false));
        assert_eq!(at(3.7, 1.5), (1, 3, true));
        assert_eq!(at(-2.0, -9.0), (0, 0, false));
        assert_eq!(at(99.0, 99.0), (3, 9, true));
    }

    #[test]
    fn only_rows_that_changed_are_made_again() {
        let colors = Colors::new(&builtin()[DEFAULT_THEME].term);
        let style = ui().terminal(11.0);
        let mut emulator = Emulator::new(12, 3, colors);
        emulator.write("one\r\n\x1b[1mtwo\x1b[0m \u{65e5}\r\n".as_bytes());
        let (mut frame, mut rows) = (Frame::default(), Rows::default());
        emulator.snapshot(&mut frame);
        let before = rows.update(&frame, &colors, style);
        assert_eq!(before[1].text().trim_end(), "two");
        assert_eq!(before[1].cell_count(), 1);
        emulator.write(b"three");
        emulator.snapshot(&mut frame);
        let after = rows.update(&frame, &colors, style);
        let same = |r: usize| Rc::ptr_eq(&before[r], &after[r]);
        assert_eq!([same(0), same(1), same(2)], [true, true, false]);
    }
}
