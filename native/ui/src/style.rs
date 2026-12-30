//! The design's sizes, text styles and colours (`design/README.md`), in one place.

use std::cell::RefCell;
use std::rc::Rc;

use rune::{Color, Family, TextStyle};
use rune_kit::syntax::Syntax;
use rune_kit::{Kit, MarkdownStyle, PaletteSeed};

use crate::sessions::TILE_COLORS;
use crate::theme::{MIN_CONTRAST, Rgba, Theme};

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
    pub const COMPOSER: f32 = 14.0;
    pub const BUTTON: f32 = 8.0;
}

/// Below this width the window shows the list or the conversation, not both.
pub const NARROW: f32 = 700.0;
pub const SIDEBAR_W: f32 = 288.0;
/// The band along the top of the window, with the window's own buttons in it.
pub const TITLEBAR_H: f32 = 40.0;
/// A QR code is dark on light whatever the theme is, as cameras expect.
pub const QR_DARK: Color = Color::BLACK;
pub const QR_LIGHT: Color = Color::WHITE;
/// The widest a line of the conversation gets.
pub const COLUMN_W: f32 = 696.0;
/// The column of a form.
pub const FORM_W: f32 = 560.0;

/// CSS family lists: the system's interface font, and the code font.
pub const SANS: &str = "Adwaita Sans, -apple-system, Segoe UI, Inter";
pub const MONO: &str = "JetBrains Mono, ui-monospace";

/// White reads on all of them.
const TILES: [u32; TILE_COLORS] = [
    0xa3296f, 0xa8322b, 0x12707f, 0x6a4bb5, 0x2f6b35, 0x8a5510, 0x2c5fae, 0x5a6472,
];

/// What they are called.
pub const TILE_NAMES: [&str; TILE_COLORS] = [
    "Pink", "Red", "Teal", "Purple", "Green", "Brown", "Blue", "Grey",
];

fn color(c: Rgba) -> Color {
    let [r, g, b, a] = c.0;
    Color::srgba_u8(r, g, b, a)
}

/// A colour a terminal's program or theme chose.
pub fn solid([r, g, b]: [u8; 3]) -> Color {
    Color::srgb_u8(r, g, b)
}

/// How well one solid colour reads on another.
pub(crate) fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (a.luminance(), b.luminance());
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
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
    pub warns: Color,
    pub done: Color,
    pub add: Color,
    pub del: Color,
    pub button: Color,
    pub button_text: Color,
    /// Under what floats over the rest.
    pub shadow: Color,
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
            warns: color(r.warns),
            done: color(r.done),
            add: color(r.add),
            del: color(r.del),
            button: color(r.button),
            button_text: color(r.button_text),
            shadow: Color::BLACK.alpha(if theme.is_dark() { 0.4 } else { 0.16 }),
        }
    }

    /// The name of a session that isn't running: at a glance other than one that is, also in themes
    /// whose greys are close to their text.
    pub fn asleep(&self) -> Color {
        self.faint.alpha(0.75)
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
    /// What a phone has at the edges of its screen, keyboard included, from the top clockwise.
    pub clear: [f32; 4],
}

const REGULAR: f32 = 400.0;
const STRONG: f32 = 600.0;

impl Ui {
    pub fn new(theme: &Theme, width: f32) -> Self {
        Self {
            c: Palette::new(theme),
            dark: theme.is_dark(),
            narrow: width <= NARROW,
            clear: [0.0; 4],
        }
    }

    /// For what is drawn on a tile's colour instead of the window's own.
    pub fn on_tile(mut self, i: usize) -> Self {
        let (fill, _, white) = self.c.tile(i);
        self.c = Palette {
            canvas: fill,
            raised: fill.mix(white, 0.16),
            text: white,
            quiet: white,
            needs: white,
            warns: white,
            done: white,
            ..self.c
        };
        self
    }

    /// For quiet text on the control colour, which some themes have too close to it.
    pub fn on_control(mut self) -> Self {
        let (grey, on) = (self.c.quiet, self.c.control);
        self.c.quiet = (0..20)
            .map(|i| grey.mix(self.c.text, i as f32 / 20.0))
            .find(|shade| contrast(*shade, on) >= MIN_CONTRAST as f32)
            .unwrap_or(self.c.text);
        self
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

    pub fn reading(&self) -> TextStyle {
        Self::sized(self.pick(14.5, 16.0), 1.6, REGULAR)
    }

    pub fn heading(&self) -> TextStyle {
        Self::sized(16.5, 1.4, STRONG)
    }

    pub fn tile_letter(&self) -> TextStyle {
        Self::sized(10.5, 1.2, 700.0)
    }

    fn mono(size: f32, line: f32, weight: f32) -> TextStyle {
        let mut s = Self::sized(size, line, weight);
        s.family = Family::Mono;
        s
    }

    pub fn code(&self) -> TextStyle {
        Self::mono(12.5, 1.6, REGULAR)
    }

    pub fn small_code(&self) -> TextStyle {
        Self::mono(12.0, 1.45, REGULAR)
    }

    /// A terminal's text, its size in points as other terminals give it.
    pub fn terminal(&self, points: f32) -> TextStyle {
        let mut s = Self::mono(points * 96.0 / 72.0, 1.2, REGULAR);
        // A joined pair would cover two cells.
        s.features = "'calt' 0, 'liga' 0";
        s
    }

    pub fn reading_strong(&self) -> TextStyle {
        Self::sized(self.pick(14.5, 16.0), 1.6, STRONG)
    }

    pub fn code_fill(&self) -> Color {
        self.c.raised
    }

    /// Replies and other Markdown.
    pub fn prose(&self) -> Rc<MarkdownStyle> {
        self.markdown(false)
    }

    /// Markdown among small text: plans, agents' reports.
    pub fn small_prose(&self) -> Rc<MarkdownStyle> {
        self.markdown(true)
    }

    fn markdown(&self, small: bool) -> Rc<MarkdownStyle> {
        thread_local! {
            /// The last looks asked for: building one takes a while, and every reply needs it.
            static MADE: RefCell<Vec<(Ui, bool, Rc<MarkdownStyle>)>> = const { RefCell::new(Vec::new()) };
        }
        // A keyboard that slides in changes nothing about text.
        let look = Self {
            clear: [0.0; 4],
            ..*self
        };
        MADE.with_borrow_mut(|made| {
            if let Some((.., style)) = made.iter().find(|(ui, s, _)| *ui == look && *s == small) {
                return style.clone();
            }
            let style = Rc::new(self.make_markdown(small));
            made.truncate(3);
            made.insert(0, (look, small, style.clone()));
            style
        })
    }

    fn make_markdown(&self, small: bool) -> MarkdownStyle {
        let c = &self.c;
        let kit = Kit::from_palette(PaletteSeed {
            bg: c.surface,
            fg: c.text,
            accent: c.done,
        });
        let body = if small { self.body() } else { self.reading() };
        let mut style = MarkdownStyle::from_kit(&kit)
            .text(c.text)
            .muted(c.quiet)
            .body_font(body)
            .paragraph_margin(0.0, space::S3)
            .strong_weight(STRONG)
            .link(c.text)
            .link_underline(c.quiet)
            .inline_code_font(0.88, REGULAR)
            .inline_code_bg(c.raised)
            .inline_code_text(c.text)
            .inline_code_pad(5.0)
            .code_block(c.raised, Color::TRANSPARENT)
            .code_block_text(c.text)
            .code_block_font(self.code())
            .syntax(Syntax::Variable, c.text)
            .syntax(Syntax::Parameter, c.text)
            .code_block_padding(space::S4, space::S3)
            .code_block_radius(radius::CARD)
            .code_margin(0.0, space::S4)
            .list(20.0, space::S1)
            .list_margin(0.0, space::S3)
            .quote(c.line, 2.0, space::S3, c.quiet)
            .rule(c.line)
            .table(c.line, Color::TRANSPARENT)
            .table_header_text(c.text)
            .table_font(self.body());
        for level in 1..=6 {
            let font = match level {
                1 | 2 if !small => self.heading(),
                _ if small => self.body_strong(),
                _ => self.reading_strong(),
            };
            style = style
                .heading_font(level, font)
                .heading_margin(level, space::S5, space::S2);
        }
        style
    }
}
