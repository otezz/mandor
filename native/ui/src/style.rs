//! The design's sizes, text styles and colours (`design/README.md`), in one place.

use rune::{Color, Family, TextStyle};

use crate::sessions::TILE_COLORS;
use crate::theme::{Rgba, Theme};

/// Spacing steps.
pub mod space {
    pub const S1: f32 = 4.0;
    pub const S2: f32 = 8.0;
    pub const S3: f32 = 12.0;
    pub const S4: f32 = 16.0;
    pub const S5: f32 = 24.0;
    pub const S6: f32 = 40.0;
}

pub mod radius {
    pub const SMALL: f32 = 6.0;
    pub const CARD: f32 = 10.0;
    pub const BOX: f32 = 16.0;
}

/// Below this width the window shows the list or the conversation, not both.
pub const NARROW: f32 = 700.0;
pub const SIDEBAR_W: f32 = 288.0;

/// CSS family lists: the system's interface font, and the code font.
pub const SANS: &str = "Adwaita Sans, -apple-system, Segoe UI, Inter";
pub const MONO: &str = "JetBrains Mono, ui-monospace";

/// White reads on all of them.
const TILES: [u32; TILE_COLORS] = [
    0xa3296f, 0xa8322b, 0x12707f, 0x6a4bb5, 0x2f6b35, 0x8a5510, 0x2c5fae, 0x5a6472,
];

fn color(c: Rgba) -> Color {
    let [r, g, b, a] = c.0;
    Color::srgba_u8(r, g, b, a)
}

/// The colour roles, ready to draw with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub canvas: Color,
    pub surface: Color,
    pub raised: Color,
    pub selected: Color,
    pub control: Color,
    pub r#box: Color,
    pub line: Color,
    pub text: Color,
    pub quiet: Color,
    pub faint: Color,
    pub needs: Color,
    pub done: Color,
    pub add: Color,
    pub del: Color,
    pub button: Color,
    pub button_text: Color,
}

impl Palette {
    pub fn new(theme: &Theme) -> Self {
        let r = theme.roles();
        Self {
            canvas: color(r.canvas),
            surface: color(r.surface),
            raised: color(r.raised),
            selected: color(r.selected),
            control: color(r.control),
            r#box: color(r.r#box),
            line: color(r.line),
            text: color(r.text),
            quiet: color(r.quiet),
            faint: color(r.faint),
            needs: color(r.needs),
            done: color(r.done),
            add: color(r.add),
            del: color(r.del),
            button: color(r.button),
            button_text: color(r.button_text),
        }
    }

    /// A project tile's colour, its lighter edge and its letter.
    pub fn tile(&self, i: usize) -> (Color, Color, Color) {
        let [_, r, g, b] = TILES[i % TILE_COLORS].to_be_bytes();
        let edge = |c: u8| (f32::from(c) * 0.7 + 255.0 * 0.3).round() as u8;
        (
            Color::srgb_u8(r, g, b),
            Color::srgb_u8(edge(r), edge(g), edge(b)),
            Color::WHITE,
        )
    }
}

/// What a component needs to know to draw itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ui {
    pub c: Palette,
    pub dark: bool,
    /// The narrow layout, with larger rows and text.
    pub narrow: bool,
}

const REGULAR: f32 = 400.0;
const STRONG: f32 = 600.0;

impl Ui {
    pub fn new(theme: &Theme, width: f32) -> Self {
        Self {
            c: Palette::new(theme),
            dark: theme.is_dark(),
            narrow: width <= NARROW,
        }
    }

    /// `wide` normally, `narrow` in the narrow layout.
    pub fn pick(&self, wide: f32, narrow: f32) -> f32 {
        if self.narrow { narrow } else { wide }
    }

    fn sized(size: f32, line: f32, weight: f32) -> TextStyle {
        TextStyle::new(size, weight).lh((size * line).round())
    }

    pub fn small(&self) -> TextStyle {
        Self::sized(12.0, 1.45, REGULAR)
    }

    pub fn small_strong(&self) -> TextStyle {
        Self::sized(12.0, 1.45, STRONG)
    }

    pub fn body(&self) -> TextStyle {
        Self::sized(self.pick(13.0, 15.0), 1.45, REGULAR)
    }

    pub fn body_strong(&self) -> TextStyle {
        Self::sized(self.pick(13.0, 15.0), 1.45, STRONG)
    }

    pub fn brand(&self) -> TextStyle {
        Self::sized(self.pick(13.0, 20.0), 1.45, STRONG)
    }

    pub fn reading(&self) -> TextStyle {
        Self::sized(self.pick(14.5, 16.0), 1.6, REGULAR)
    }

    pub fn heading(&self) -> TextStyle {
        Self::sized(16.5, 1.4, STRONG)
    }

    pub fn tile_letter(&self) -> TextStyle {
        Self::sized(10.5, 1.2, 700.0)
    }

    pub fn code(&self) -> TextStyle {
        let mut s = Self::sized(12.5, 1.55, REGULAR);
        s.family = Family::Mono;
        s
    }
}
