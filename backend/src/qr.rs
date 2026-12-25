//! A QR code in a terminal, for a phone's camera.

use qrcodegen::{QrCode, QrCodeEcc};

/// Light around the code, which a camera needs to find it.
const MARGIN: i32 = 2;

/// Two rows of the code in each line, black on white whatever the terminal's colours are.
pub fn in_terminal(words: &str) -> Result<String, String> {
    let code = QrCode::encode_text(words, QrCodeEcc::Low).map_err(|e| e.to_string())?;
    let across = -MARGIN..code.size() + MARGIN;
    let mut lines = String::new();
    for y in across.clone().step_by(2) {
        lines.push_str("\x1b[38;5;16;48;5;231m");
        lines.extend(across.clone().map(|x| {
            match (code.get_module(x, y), code.get_module(x, y + 1)) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            }
        }));
        lines.push_str("\x1b[0m\n");
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_the_code_with_its_margin() {
        let drawn = in_terminal("http://192.168.1.5:7420/?token=abc").unwrap();
        let plain = drawn
            .replace("\x1b[38;5;16;48;5;231m", "")
            .replace("\x1b[0m", "");
        let lines: Vec<Vec<char>> = plain.lines().map(|l| l.chars().collect()).collect();
        let wide = lines[0].len();
        assert_eq!((wide - 4 - 17) % 4, 0, "the size of a QR code");
        assert_eq!(lines.len(), wide.div_ceil(2));
        assert!(lines[0].iter().all(|c| *c == ' '));
        let corner: String = lines[1][2..9].iter().collect();
        assert_eq!(corner, "█▀▀▀▀▀█");
    }
}
