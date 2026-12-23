//! One terminal session as the interface keeps it: its screen, and what the pointer and the
//! input method are doing on it.

use std::cell::RefCell;

use crate::components::terminal::Rows;
use crate::term::keys::{Mouse, mouse};
use crate::term::{At, Colors, Emulator, Frame, SelectKind};

/// What a press on the screen turned into.
#[derive(Clone, Copy, PartialEq)]
enum Press {
    Selects,
    /// The program hears of it; where it last heard from.
    Reports(At),
}

/// The screen as last drawn.
#[derive(Default)]
pub struct Drawn {
    pub frame: Frame,
    pub rows: Rows,
}

pub struct Terminal {
    emulator: Emulator,
    pub size: (usize, usize),
    /// The server sends its output.
    pub shown: bool,
    pub running: bool,
    /// The size is on its way to the server.
    pub telling: bool,
    /// Tell the size once more, so that the program draws everything again.
    pub redraw: bool,
    /// Ask for this size over that of other windows, once.
    pub claim: bool,
    pub trouble: Option<String>,
    /// What the input method is composing.
    pub composing: String,
    pub any_output: bool,
    press: Option<Press>,
    wheel: f32,
    changed: std::cell::Cell<bool>,
    drawn: RefCell<Drawn>,
}

impl Terminal {
    pub fn new(colors: Colors) -> Self {
        // Until its place on the screen is known.
        let size = (80, 24);
        Self {
            emulator: Emulator::new(size.0, size.1, colors),
            size,
            shown: false,
            running: true,
            telling: false,
            redraw: true,
            claim: false,
            trouble: None,
            composing: String::new(),
            any_output: false,
            press: None,
            wheel: 0.0,
            changed: true.into(),
            drawn: RefCell::default(),
        }
    }

    /// The program started again, so what it wrote before is gone.
    pub fn restart(&mut self, colors: Colors) {
        self.emulator = Emulator::new(self.size.0, self.size.1, colors);
        self.changed.set(true);
        self.shown = false;
        self.running = true;
        self.redraw = true;
        self.trouble = None;
        self.composing.clear();
        self.any_output = false;
        self.press = None;
    }

    /// The screen, up to date. Drawing it again costs nothing while nothing changed.
    pub fn draw<R>(&self, with: impl FnOnce(&mut Drawn) -> R) -> R {
        let mut drawn = self.drawn.borrow_mut();
        if self.changed.replace(false) {
            self.emulator.snapshot(&mut drawn.frame);
        }
        with(&mut drawn)
    }

    fn edit<R>(&mut self, with: impl FnOnce(&mut Emulator) -> R) -> R {
        self.changed.set(true);
        with(&mut self.emulator)
    }

    pub fn emulator(&self) -> &Emulator {
        &self.emulator
    }

    pub fn set_colors(&mut self, colors: Colors) {
        self.edit(|e| e.set_colors(colors));
    }

    /// Takes output and returns the terminal's own answers to it.
    pub fn write(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.any_output = true;
        self.edit(|e| e.write(bytes))
    }

    pub fn take_copied(&mut self) -> Option<String> {
        self.emulator.take_copied()
    }

    /// Returns whether that is another size.
    pub fn resize(&mut self, size: (usize, usize)) -> bool {
        let other = size != self.size;
        if other {
            self.size = size;
            self.edit(|e| e.resize(size.0, size.1));
        }
        other
    }

    /// Before something is typed: back to the end, with nothing selected.
    pub fn typing(&mut self) {
        self.edit(|e| {
            e.scroll_to_bottom();
            e.select_clear();
        });
    }

    pub fn take_selection(&mut self) -> Option<String> {
        let text = self.emulator.selection_text()?;
        self.edit(Emulator::select_clear);
        Some(text)
    }

    pub fn scroll_to_bottom(&mut self) {
        self.edit(Emulator::scroll_to_bottom);
    }

    /// The button went down for the `clicks`th time in a row. `select` keeps it from the
    /// program. Returns what to send.
    pub fn press(&mut self, at: At, clicks: u32, select: bool) -> Option<String> {
        if self.emulator.modes().mouse && !select {
            self.press = Some(Press::Reports(at));
            return Some(mouse(Mouse::Down, at));
        }
        self.press = Some(Press::Selects);
        let kind = match clicks {
            0 | 1 => SelectKind::Simple,
            2 => SelectKind::Word,
            _ => SelectKind::Line,
        };
        self.edit(|e| e.select_start(at, kind));
        None
    }

    /// The pointer moved with the button down; `beyond` is how it left the screen: up is
    /// positive.
    pub fn drag(&mut self, at: At, beyond: i32) -> Option<String> {
        match self.press? {
            Press::Selects => {
                self.edit(|e| {
                    if beyond != 0 {
                        e.scroll(beyond);
                    }
                    e.select_update(at);
                });
                None
            }
            Press::Reports(last) => {
                let moved = (last.row, last.col) != (at.row, at.col);
                if !moved || !self.emulator.modes().mouse_drag {
                    return None;
                }
                self.press = Some(Press::Reports(at));
                Some(mouse(Mouse::Drag, at))
            }
        }
    }

    pub fn release(&mut self, at: At) -> Option<String> {
        match self.press.take()? {
            Press::Selects => None,
            Press::Reports(_) => Some(mouse(Mouse::Up, at)),
        }
    }

    /// The wheel turned by this many lines, up being positive. Returns what to send.
    pub fn scroll(&mut self, lines: f32, at: At) -> Option<String> {
        // What is left of a turn doesn't count against one the other way.
        if self.wheel * lines < 0.0 {
            self.wheel = 0.0;
        }
        self.wheel += lines;
        let whole = self.wheel.trunc();
        self.wheel -= whole;
        let (up, n) = (whole > 0.0, whole.abs() as usize);
        if n == 0 {
            return None;
        }
        let modes = self.emulator.modes();
        if modes.mouse {
            let wheel = if up { Mouse::WheelUp } else { Mouse::WheelDown };
            return Some(mouse(wheel, at).repeat(n));
        }
        if modes.alt_screen {
            return Some(if up { "\x1b[A" } else { "\x1b[B" }.repeat(n));
        }
        self.edit(|e| e.scroll(whole as i32));
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{DEFAULT_THEME, builtin};

    fn terminal(output: &str) -> Terminal {
        let mut t = Terminal::new(Colors::new(&builtin()[DEFAULT_THEME].term));
        t.resize((20, 3));
        t.write(output.as_bytes());
        t
    }

    fn at(row: usize, col: usize) -> At {
        At {
            row,
            col,
            right_half: true,
        }
    }

    #[test]
    fn dragging_selects_unless_the_program_has_the_mouse() {
        let mut t = terminal("alpha beta");
        assert_eq!(t.press(at(0, 0), 2, false), None);
        assert_eq!(t.release(at(0, 0)), None);
        assert_eq!(t.take_selection().as_deref(), Some("alpha"));
        assert_eq!(t.take_selection(), None);

        t.write(b"\x1b[?1002h\x1b[?1006h");
        assert_eq!(t.press(at(0, 1), 1, false).as_deref(), Some("\x1b[<0;2;1M"));
        assert_eq!(t.drag(at(0, 1), 0), None, "still in the same cell");
        assert_eq!(t.drag(at(1, 1), 0).as_deref(), Some("\x1b[<32;2;2M"));
        assert_eq!(t.release(at(1, 1)).as_deref(), Some("\x1b[<0;2;2m"));
        assert_eq!(t.press(at(0, 0), 2, true), None, "Shift selects anyway");
        assert_eq!(t.take_selection().as_deref(), Some("alpha"));
    }

    #[test]
    fn the_wheel_goes_where_it_is_wanted() {
        let mut t = terminal("1\r\n2\r\n3\r\n4\r\n5");
        assert_eq!(t.scroll(0.6, at(0, 0)), None);
        assert!(!t.emulator().scrolled_back(), "not a whole line yet");
        assert_eq!(t.scroll(0.6, at(0, 0)), None);
        assert!(t.emulator().scrolled_back());
        t.typing();
        assert!(!t.emulator().scrolled_back());
        t.write(b"\x1b[?1049h");
        assert_eq!(t.scroll(-2.0, at(0, 0)).as_deref(), Some("\x1b[B\x1b[B"));
        t.write(b"\x1b[?1000h\x1b[?1006h");
        assert_eq!(t.scroll(1.0, at(1, 2)).as_deref(), Some("\x1b[<64;3;2M"));
    }

    #[test]
    fn a_restart_forgets_the_screen() {
        let mut t = terminal("old");
        t.shown = true;
        t.restart(Colors::new(&builtin()[DEFAULT_THEME].term));
        assert_eq!(t.size, (20, 3));
        assert!(t.redraw && !t.shown);
        t.draw(|d| assert_eq!(d.frame.cells[0].c, ' '));
    }
}
