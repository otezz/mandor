//! Keys as the bytes a terminal sends for them.

use rune::{Key, KeyEvent, Mods};

use super::{At, Modes};

/// What a key does besides typing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clipboard {
    Copy,
    Paste,
}

/// Whether the key copies or pastes. Ctrl+C is `Copy` too: it interrupts when nothing is
/// selected.
pub fn clipboard(ev: &KeyEvent) -> Option<Clipboard> {
    let m = ev.mods;
    match ev.key {
        _ if m.alt => None,
        Key::Command('c') => Some(Clipboard::Copy),
        Key::Command('v') => Some(Clipboard::Paste),
        Key::Insert if m.shift && !m.ctrl => Some(Clipboard::Paste),
        Key::Insert if m.ctrl && !m.shift => Some(Clipboard::Copy),
        _ => None,
    }
}

/// `None` for a key that isn't the terminal's.
pub fn to_bytes(ev: &KeyEvent, modes: Modes) -> Option<Vec<u8>> {
    let m = ev.mods;
    // Command on the Mac belongs to the app.
    if m.logo {
        return None;
    }
    let modifiers = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
    let cursor = |c: char| match (modifiers, modes.app_cursor) {
        (2.., _) => format!("\x1b[1;{modifiers}{c}"),
        (_, true) => format!("\x1bO{c}"),
        (_, false) => format!("\x1b[{c}"),
    };
    let tilde = |n: u8| match modifiers {
        2.. => format!("\x1b[{n};{modifiers}~"),
        _ => format!("\x1b[{n}~"),
    };
    let escaped = |s: &str| format!("{}{s}", if m.alt { "\x1b" } else { "" });
    let bytes = match &ev.key {
        // Terminals send the same for Enter with Shift, but claude takes a line feed, which is
        // what Ctrl+J sends, as a new line.
        Key::Enter if m.shift && !m.ctrl && !m.alt => "\n".into(),
        Key::Enter => escaped("\r"),
        Key::Backspace => escaped(if m.ctrl { "\x08" } else { "\x7f" }),
        Key::Tab if m.shift => "\x1b[Z".into(),
        Key::Tab => "\t".into(),
        Key::Escape => "\x1b".into(),
        Key::Up => cursor('A'),
        Key::Down => cursor('B'),
        Key::Right => cursor('C'),
        Key::Left => cursor('D'),
        Key::Home => cursor('H'),
        Key::End => cursor('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::Function(n @ 1..=4) => {
            let c = char::from(b'P' + n - 1);
            match modifiers {
                2.. => format!("\x1b[1;{modifiers}{c}"),
                _ => format!("\x1bO{c}"),
            }
        }
        Key::Function(n @ 5..=12) => tilde([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)]),
        Key::Command(c) => return control(*c, m),
        Key::Text(t) if m.ctrl && !m.alt => {
            let mut chars = t.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return None;
            };
            return control(c, m);
        }
        // Ctrl with Alt is AltGr, which types.
        Key::Text(t) if m.ctrl => t.clone(),
        Key::Text(t) => escaped(t),
        _ => return None,
    };
    Some(bytes.into_bytes())
}

fn control(c: char, m: Mods) -> Option<Vec<u8>> {
    let b = match c.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 - b'a' + 1,
        ' ' | '2' | '@' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '6' | '^' => 0x1e,
        '-' | '7' | '_' | '/' => 0x1f,
        '8' | '?' => 0x7f,
        _ => return None,
    };
    Some(if m.alt { vec![0x1b, b] } else { vec![b] })
}

pub fn paste(text: &str, modes: Modes) -> String {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if !modes.bracketed_paste {
        return text;
    }
    // Text that ends the paste early could type commands.
    let clean = text.replace("\x1b[201~", "");
    format!("\x1b[200~{clean}\x1b[201~")
}

/// The mouse as the program hears it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mouse {
    Down,
    Drag,
    Up,
    WheelUp,
    WheelDown,
}

pub fn mouse(what: Mouse, at: At) -> String {
    let (button, end) = match what {
        Mouse::Down => (0, 'M'),
        Mouse::Drag => (32, 'M'),
        Mouse::Up => (0, 'm'),
        Mouse::WheelUp => (64, 'M'),
        Mouse::WheelDown => (65, 'M'),
    };
    format!("\x1b[<{button};{};{}{end}", at.col + 1, at.row + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Mods = Mods::CTRL.union(Mods::CMD);

    fn sent(key: Key, mods: Mods) -> String {
        let bytes = to_bytes(&KeyEvent { key, mods }, Modes::default());
        bytes.map_or("nothing".into(), |b| String::from_utf8(b).unwrap())
    }

    fn text(t: &str) -> Key {
        Key::Text(t.into())
    }

    #[test]
    fn typing_and_control_keys() {
        assert_eq!(sent(text("é"), Mods::NONE), "é");
        assert_eq!(sent(text("b"), Mods::ALT), "\x1bb");
        assert_eq!(sent(text("@"), CTRL.union(Mods::ALT)), "@", "AltGr");
        assert_eq!(sent(Key::Command('c'), CTRL), "\x03");
        assert_eq!(sent(text("r"), Mods::CTRL), "\x12", "on the Mac");
        assert_eq!(sent(text(" "), CTRL), "\0");
        assert_eq!(
            sent(Key::Command('t'), Mods::CMD.union(Mods::LOGO)),
            "nothing"
        );
    }

    #[test]
    fn named_keys() {
        assert_eq!(sent(Key::Enter, Mods::NONE), "\r");
        assert_eq!(sent(Key::Enter, Mods::SHIFT), "\n");
        assert_eq!(sent(Key::Tab, Mods::SHIFT), "\x1b[Z");
        assert_eq!(sent(Key::Up, Mods::NONE), "\x1b[A");
        assert_eq!(sent(Key::Left, CTRL), "\x1b[1;5D");
        assert_eq!(sent(Key::Function(5), Mods::NONE), "\x1b[15~");
        assert_eq!(sent(Key::Function(1), Mods::SHIFT), "\x1b[1;2P");
        let app = Modes {
            app_cursor: true,
            ..Modes::default()
        };
        let up = KeyEvent::from(Key::Up);
        assert_eq!(to_bytes(&up, app).unwrap(), b"\x1bOA");
    }

    #[test]
    fn copy_and_paste_keys() {
        let is = |key, mods| clipboard(&KeyEvent { key, mods });
        assert_eq!(is(Key::Command('c'), CTRL), Some(Clipboard::Copy));
        let shifted = CTRL.union(Mods::SHIFT);
        assert_eq!(is(Key::Command('v'), shifted), Some(Clipboard::Paste));
        assert_eq!(is(Key::Insert, Mods::SHIFT), Some(Clipboard::Paste));
        // Control isn't Command there.
        assert_eq!(is(text("v"), Mods::CTRL), None);
    }

    #[test]
    fn paste_is_bracketed_only_when_asked() {
        let on = Modes {
            bracketed_paste: true,
            ..Modes::default()
        };
        assert_eq!(paste("a\nb", Modes::default()), "a\rb");
        assert_eq!(paste("a\nb", on), "\x1b[200~a\rb\x1b[201~");
        assert_eq!(paste("x\x1b[201~y", on), "\x1b[200~xy\x1b[201~");
    }

    #[test]
    fn mouse_reports_count_from_one() {
        let at = At {
            row: 2,
            col: 4,
            right_half: false,
        };
        assert_eq!(mouse(Mouse::Down, at), "\x1b[<0;5;3M");
        assert_eq!(mouse(Mouse::Up, at), "\x1b[<0;5;3m");
        assert_eq!(mouse(Mouse::WheelDown, at), "\x1b[<65;5;3M");
    }
}
