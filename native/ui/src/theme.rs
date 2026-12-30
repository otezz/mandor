//! The interface's colours by role, derived from a theme. The built-in ones are in
//! `assets/themes.json`.

use std::collections::BTreeMap;

use serde::Deserialize;

pub const DEFAULT_THEME: &str = "neutral-dark";
pub(crate) const MIN_CONTRAST: f64 = 4.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Rgba(pub [u8; 4]);

impl Rgba {
    pub const WHITE: Self = Self([255; 4]);
    pub const BLACK: Self = Self([0, 0, 0, 255]);

    fn with_alpha(self, a: u8) -> Self {
        Self([self.0[0], self.0[1], self.0[2], a])
    }

    /// What it looks like on a solid background.
    pub fn over(self, background: Self) -> [u8; 3] {
        let [r, g, b, _] = background.mix(self, f64::from(self.0[3]) / 255.).0;
        [r, g, b]
    }

    fn mix(self, other: Self, t: f64) -> Self {
        let mut out = [255; 4];
        for (i, v) in out.iter_mut().take(3).enumerate() {
            let (a, b) = (f64::from(self.0[i]), f64::from(other.0[i]));
            // Rounds halves up, as JavaScript's Math.round does.
            *v = (a + (b - a) * t + 0.5).floor().clamp(0., 255.) as u8;
        }
        Self(out)
    }

    fn luminance(self) -> f64 {
        let channel = |i: usize| {
            let v = f64::from(self.0[i]) / 255.;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(0) + 0.7152 * channel(1) + 0.0722 * channel(2)
    }

    pub fn contrast(self, other: Self) -> f64 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    pub fn is_dark(self) -> bool {
        self.luminance() < 0.5
    }
}

impl TryFrom<String> for Rgba {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        let bad = || format!("bad colour {s:?}");
        let hex = s.strip_prefix('#').ok_or_else(bad)?;
        if !matches!(hex.len(), 6 | 8) || !hex.is_ascii() {
            return Err(bad());
        }
        let mut out = [255; 4];
        for (i, v) in out.iter_mut().take(hex.len() / 2).enumerate() {
            *v = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| bad())?;
        }
        Ok(Self(out))
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Theme {
    #[serde(default)]
    pub label: String,
    /// Themes made from a terminal palette have none; it is derived from `term`.
    chrome: Option<Chrome>,
    #[serde(default)]
    roles: OwnRoles,
    pub term: TermColors,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chrome {
    bg: Rgba,
    fg: Rgba,
    fg_dim: Rgba,
    accent: Rgba,
    red: Rgba,
    titlebar: Rgba,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct OwnRoles {
    raised: Option<Rgba>,
    selected: Option<Rgba>,
    control: Option<Rgba>,
    r#box: Option<Rgba>,
    line: Option<Rgba>,
    faint: Option<Rgba>,
    add: Option<Rgba>,
    del: Option<Rgba>,
    button_text: Option<Rgba>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TermColors {
    pub background: Rgba,
    pub foreground: Rgba,
    pub cursor: Rgba,
    pub selection_background: Rgba,
    pub selection_foreground: Option<Rgba>,
    pub ansi: [Rgba; 16],
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Roles {
    pub canvas: Rgba,
    pub surface: Rgba,
    pub raised: Rgba,
    pub selected: Rgba,
    pub control: Rgba,
    pub r#box: Rgba,
    pub line: Rgba,
    pub text: Rgba,
    pub quiet: Rgba,
    pub faint: Rgba,
    pub needs: Rgba,
    pub warns: Rgba,
    pub done: Rgba,
    pub add: Rgba,
    pub del: Rgba,
    pub button: Rgba,
    pub button_text: Rgba,
}

/// `color`, moved toward black or white only as far as it takes to read as text on every
/// one of `backgrounds`.
fn readable(color: Rgba, backgrounds: &[Rgba], toward: Rgba) -> Rgba {
    let mut t = 0.;
    while t < 1. {
        let c = color.mix(toward, t);
        if backgrounds.iter().all(|bg| c.contrast(*bg) >= MIN_CONTRAST) {
            return c;
        }
        t += 0.04;
    }
    toward
}

impl Theme {
    pub fn is_dark(&self) -> bool {
        self.chrome().bg.is_dark()
    }

    fn chrome(&self) -> Chrome {
        self.chrome.unwrap_or_else(|| {
            let (bg, fg) = (self.term.background, self.term.foreground);
            Chrome {
                bg,
                fg,
                fg_dim: fg.mix(bg, 0.4),
                accent: self.term.ansi[12],
                red: self.term.ansi[9],
                titlebar: if bg.is_dark() {
                    bg.mix(Rgba::BLACK, 0.55)
                } else {
                    bg.mix(Rgba::BLACK, 0.04)
                },
            }
        })
    }

    pub fn roles(&self) -> Roles {
        let (c, own) = (self.chrome(), &self.roles);
        let dark = self.is_dark();
        let (toward, against) = if dark {
            (Rgba::WHITE, Rgba::BLACK)
        } else {
            (Rgba::BLACK, Rgba::WHITE)
        };
        let (canvas, surface) = (c.titlebar, c.bg);
        let raised = own.raised.unwrap_or_else(|| surface.mix(c.fg, 0.07));
        let or_raised = |light: Rgba| if dark { raised } else { light };
        let selected = own
            .selected
            .unwrap_or_else(|| or_raised(canvas.mix(c.fg, 0.09)));
        let r#box = own
            .r#box
            .unwrap_or_else(|| or_raised(surface.mix(Rgba::WHITE, 0.6)));
        let reading = [surface, raised, r#box];
        let everywhere = [surface, raised, r#box, canvas, selected];
        let faint = own.faint.unwrap_or_else(|| c.fg_dim.mix(surface, 0.06));
        Roles {
            canvas,
            surface,
            raised,
            selected,
            control: own.control.unwrap_or_else(|| surface.mix(c.fg, 0.17)),
            r#box,
            line: own.line.unwrap_or_else(|| c.fg.with_alpha(0x1f)),
            text: c.fg,
            quiet: readable(c.fg_dim, &everywhere, toward),
            faint: readable(faint, &everywhere, toward),
            needs: readable(c.red, &everywhere, toward),
            warns: readable(self.term.ansi[11], &everywhere, toward),
            done: readable(c.accent, &reading, toward),
            add: readable(own.add.unwrap_or(self.term.ansi[2]), &reading, toward),
            del: readable(own.del.unwrap_or(c.red), &reading, toward),
            button: c.fg,
            button_text: own
                .button_text
                .unwrap_or_else(|| readable(canvas, &[c.fg], against)),
        }
    }
}

pub fn builtin() -> BTreeMap<String, Theme> {
    serde_json::from_str(include_str!("../assets/themes.json")).expect("bundled themes parse")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_match_the_web_interface() {
        let expected: BTreeMap<String, Roles> =
            serde_json::from_str(include_str!("../tests/fixtures/theme-roles.json")).unwrap();
        let themes = builtin();
        assert_eq!(themes.len(), expected.len());
        for (id, theme) in &themes {
            assert_eq!(theme.roles(), expected[id], "{id}");
        }
    }

    #[test]
    fn the_default_theme_is_built_in() {
        assert!(builtin().contains_key(DEFAULT_THEME));
    }

    #[test]
    fn malformed_colours_are_refused() {
        for s in ["", "#", "161616", "#12345", "#gggggg", "#ééé"] {
            assert!(Rgba::try_from(s.to_owned()).is_err(), "{s}");
        }
    }
}
