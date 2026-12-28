use qrcodegen::{QrCode, QrCodeEcc};
use rune::edit::TextEdit;
use rune::{Color, El, Shape, auto_grow, canvas, col, el, row, text, text_input};

use super::composer::button;
use super::icons::{CHEVRON_RIGHT, small_icon};
use super::layout::hairline;
use crate::style::{COLUMN_W, Ui, radius, space};

/// A page of settings in the reading column; it scrolls.
pub fn settings_page(ui: &Ui, rows: impl IntoIterator<Item = El>) -> El {
    let side = ui.pick(space::S5, space::S4);
    let column = col()
        .w_full()
        .max_w(COLUMN_W + 2.0 * side)
        .px(side)
        .py(space::S3)
        .children(rows);
    col()
        .key("settings-page")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(rune::ScrollSpec::default())
        .child(col().w_full().items_center().child(column))
}

/// Holds the sections of the settings, over the page.
pub fn settings_tabs(ui: &Ui, tabs: impl IntoIterator<Item = El>) -> El {
    let line = row().gap(space::S4).children(tabs);
    if ui.narrow {
        let line = line.px(space::S4);
        let tabs = row().key("settings-tabs").w_full();
        let tabs = tabs.scroll_x().scroll_x_wheel(true);
        return tabs.scroll_margin(space::S6).child(line);
    }
    line.w_full().px(space::S5).flex_wrap().justify_center()
}

/// A setting: its name, what it does, and what changes it.
pub fn setting_row(ui: &Ui, name: &str, about: &str, control: El) -> El {
    let mut words = col()
        .key(format!("words-{name}"))
        .grow(1.0)
        .min_w(ui.pick(0.0, 150.0))
        .gap(2.0)
        .child(text(name).font(ui.body_strong()).color(ui.c.text).wrap());
    if !about.is_empty() {
        words = words.child(
            text(about)
                .font(ui.body())
                .color(ui.c.quiet)
                .wrap_anywhere(),
        );
    }
    let line = row()
        .w_full()
        .py(space::S3)
        .gap(space::S5)
        .center_y()
        .child(words)
        .child(control);
    // With large text there isn't always room for both.
    let line = if ui.narrow {
        line.flex_wrap().justify_end()
    } else {
        line
    };
    col()
        .key(format!("setting-{name}"))
        .w_full()
        .child(line)
        .child(hairline(ui))
}

/// Names the settings under it.
pub fn setting_head(ui: &Ui, words: &str) -> El {
    row().w_full().pt(space::S5).pb(space::S1).child(
        text(words)
            .font(ui.heading())
            .color(ui.c.text)
            .wrap_anywhere(),
    )
}

/// Opens a page of settings.
pub fn setting_link(ui: &Ui, name: &str, about: &str) -> El {
    setting_row(ui, name, about, small_icon(&CHEVRON_RIGHT, ui.c.quiet))
        .role("button")
        .label(name)
}

/// What a `setting_row` offers to do, when that is several things.
pub fn setting_buttons(buttons: impl IntoIterator<Item = El>) -> El {
    row()
        .gap(space::S2)
        .flex_wrap()
        .shrink()
        .justify_end()
        .children(buttons)
}

/// More about the setting above it, or something being added.
pub fn setting_part(ui: &Ui, parts: impl IntoIterator<Item = El>) -> El {
    col()
        .w_full()
        .my(space::S3)
        .padding(space::S4)
        .gap(space::S3)
        .radius(radius::CARD)
        .border(1.0, ui.c.line)
        .children(parts)
}

/// On or off.
pub fn switch(ui: &Ui, name: &str, on: bool) -> El {
    let (track, knob) = if on {
        (ui.c.button, ui.c.button_text)
    } else {
        (ui.c.control, ui.c.quiet)
    };
    let knob = el().size(14.0, 14.0).radius(7.0).fill(knob);
    let track = row()
        .size(34.0, 20.0)
        .px(3.0)
        .center_y()
        .radius(10.0)
        .fill(track);
    let track = if on { track.justify_end() } else { track };
    track.role("switch").label(name).checked(on).child(knob)
}

/// A number with buttons to make it less or more.
pub fn stepper(ui: &Ui, value: &str, less: El, more: El) -> El {
    row()
        .gap(space::S2)
        .center_y()
        .child(less)
        .child(
            row()
                .min_w(36.0)
                .justify_center()
                .child(text(value).font(ui.body()).color(ui.c.text)),
        )
        .child(more)
}

/// A step of a `stepper`.
pub fn step_button(ui: &Ui, sign: &str, label: &str) -> El {
    button(ui, sign, false).label(label).help(label)
}

/// Several lines to paste something in.
pub fn text_area<S: 'static>(
    ui: &Ui,
    key: &'static str,
    name: &str,
    hint: &str,
    value: &TextEdit,
    field: fn(&mut S) -> &mut TextEdit,
) -> El {
    let input = text_input(value, ui.code())
        .key(key)
        .w_full()
        .color(ui.c.text)
        .placeholder(hint, ui.c.faint)
        .label(name)
        .on_edit(field);
    col()
        .w_full()
        .padding(space::S2)
        .radius(radius::SMALL)
        .fill(ui.c.surface)
        .border(1.0, ui.c.line)
        .child(auto_grow(input, 5, 10))
}

/// `words` as a QR code, black on white whatever the theme is, as cameras expect. `None` when they
/// are too long for one.
pub fn qr_code(words: &str) -> Option<El> {
    /// The edge of a dot, and the dots of white around the code that a camera needs to find it.
    const DOT: f32 = 5.0;
    const MARGIN: i32 = 4;
    let code = QrCode::encode_text(words, QrCodeEcc::Low).ok()?;
    let at = |i: i32| (i + MARGIN) as f32 * DOT;
    let across = 0..code.size();
    let dots = across
        .clone()
        .flat_map(|y| across.clone().map(move |x| (x, y)));
    let dark = dots.filter(|(x, y)| code.get_module(*x, *y));
    let shape = dark.fold(Shape::new(), |shape, (x, y)| {
        shape.rect([at(x), at(y), DOT, DOT], Color::BLACK)
    });
    let edge = at(code.size() + MARGIN);
    let drawn = canvas(shape).size(edge, edge).fill(Color::WHITE);
    Some(
        row()
            .w_full()
            .justify_center()
            .child(drawn.radius(radius::SMALL).label("QR code")),
    )
}

/// A theme's own colours, from a `Ui` in that theme.
pub fn theme_sample(ui: &Ui, theme: &Ui) -> El {
    let dot = |color| el().size(6.0, 6.0).radius(3.0).fill(color);
    row()
        .size(44.0, 20.0)
        .center()
        .gap(space::S1)
        .radius(radius::SMALL)
        .fill(theme.c.surface)
        .border(1.0, ui.c.line)
        .a11y_hidden()
        .child(dot(theme.c.text))
        .child(dot(theme.c.done))
        .child(dot(theme.c.needs))
}

/// One of the tiles' colours to choose, or none.
pub fn color_sample(ui: &Ui, color: Option<usize>) -> El {
    let (fill, edge) = match color {
        Some(i) => {
            let (fill, edge, _) = ui.c.tile(i);
            (fill, edge)
        }
        None => (ui.c.canvas, ui.c.line),
    };
    el().size(16.0, 16.0)
        .radius(8.0)
        .fill(fill)
        .border(1.0, edge)
        .a11y_hidden()
}
