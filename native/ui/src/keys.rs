//! Keystrokes that the text input path doesn't cover, as the bytes a terminal expects.

use gpui::Keystroke;

use crate::term::Modes;

/// `None` lets the keystroke reach the platform input handler as text (which is how
/// plain characters, dead keys and IME composition arrive).
pub fn to_bytes(k: &Keystroke, modes: Modes) -> Option<Vec<u8>> {
    let m = &k.modifiers;
    if m.platform {
        return None;
    }
    let csi_mod = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let cursor = |c: u8| -> Vec<u8> {
        if csi_mod > 1 {
            format!("\x1b[1;{csi_mod}{}", c as char).into_bytes()
        } else if modes.app_cursor {
            vec![0x1b, b'O', c]
        } else {
            vec![0x1b, b'[', c]
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if csi_mod > 1 {
            format!("\x1b[{n};{csi_mod}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };
    let named = match k.key.as_str() {
        "enter" => Some(if m.alt {
            b"\x1b\r".to_vec()
        } else {
            b"\r".to_vec()
        }),
        "backspace" => Some(if m.alt {
            b"\x1b\x7f".to_vec()
        } else if m.control {
            vec![0x08]
        } else {
            vec![0x7f]
        }),
        "tab" => Some(if m.shift {
            b"\x1b[Z".to_vec()
        } else {
            b"\t".to_vec()
        }),
        "escape" => Some(vec![0x1b]),
        "up" => Some(cursor(b'A')),
        "down" => Some(cursor(b'B')),
        "right" => Some(cursor(b'C')),
        "left" => Some(cursor(b'D')),
        "home" => Some(cursor(b'H')),
        "end" => Some(cursor(b'F')),
        "insert" => Some(tilde(2)),
        "delete" => Some(tilde(3)),
        "pageup" => Some(tilde(5)),
        "pagedown" => Some(tilde(6)),
        "f1" => Some(b"\x1bOP".to_vec()),
        "f2" => Some(b"\x1bOQ".to_vec()),
        "f3" => Some(b"\x1bOR".to_vec()),
        "f4" => Some(b"\x1bOS".to_vec()),
        "f5" => Some(tilde(15)),
        "f6" => Some(tilde(17)),
        "f7" => Some(tilde(18)),
        "f8" => Some(tilde(19)),
        "f9" => Some(tilde(20)),
        "f10" => Some(tilde(21)),
        "f11" => Some(tilde(23)),
        "f12" => Some(tilde(24)),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    let key = if k.key == "space" {
        " "
    } else {
        k.key.as_str()
    };
    let mut chars = key.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    if m.control {
        let b = match c.to_ascii_lowercase() {
            c @ 'a'..='z' => c as u8 - b'a' + 1,
            ' ' | '2' | '@' => 0,
            '[' | '3' => 0x1b,
            '\\' | '4' => 0x1c,
            ']' | '5' => 0x1d,
            '6' | '^' => 0x1e,
            '-' | '7' | '_' => 0x1f,
            '8' | '?' => 0x7f,
            _ => return None,
        };
        return Some(if m.alt { vec![0x1b, b] } else { vec![b] });
    }
    if m.alt {
        let text = k.key_char.clone().unwrap_or_else(|| key.to_owned());
        let mut out = vec![0x1b];
        out.extend_from_slice(text.as_bytes());
        return Some(out);
    }
    None
}

pub fn bracket_paste(text: &str, modes: Modes) -> String {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if modes.bracketed_paste {
        let clean = text.replace("\x1b[201~", "");
        format!("\x1b[200~{clean}\x1b[201~")
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(s: &'static str) -> Keystroke {
        Keystroke::parse(s).unwrap()
    }

    #[test]
    fn control_and_named_keys() {
        let m = Modes::default();
        assert_eq!(to_bytes(&ks("ctrl-c"), m), Some(vec![3]));
        assert_eq!(to_bytes(&ks("enter"), m), Some(b"\r".to_vec()));
        assert_eq!(to_bytes(&ks("up"), m), Some(b"\x1b[A".to_vec()));
        assert_eq!(to_bytes(&ks("shift-tab"), m), Some(b"\x1b[Z".to_vec()));
        assert_eq!(
            to_bytes(&ks("a"), m),
            None,
            "plain text goes through the input handler"
        );
    }

    #[test]
    fn app_cursor_mode_changes_arrows() {
        let m = Modes {
            app_cursor: true,
            ..Modes::default()
        };
        assert_eq!(to_bytes(&ks("up"), m), Some(b"\x1bOA".to_vec()));
    }

    #[test]
    fn paste_is_bracketed_only_when_asked() {
        let on = Modes {
            bracketed_paste: true,
            ..Modes::default()
        };
        assert_eq!(bracket_paste("a\nb", Modes::default()), "a\rb");
        assert_eq!(bracket_paste("a\nb", on), "\x1b[200~a\rb\x1b[201~");
        assert_eq!(bracket_paste("x\x1b[201~y", on), "\x1b[200~xy\x1b[201~");
    }
}
