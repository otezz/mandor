use rune::{Color, El, Icon, el, row, text};

use super::icons::{icon, small_icon};
use crate::style::{Ui, radius, space};

/// A square button with only an icon; `label` is its tooltip and accessible name.
pub fn icon_button(ui: &Ui, i: &'static Icon, label: &str) -> El {
    let side = ui.pick(28.0, 40.0);
    row()
        .size(side, side)
        .center()
        .radius(radius::SMALL)
        .hover_fill(ui.c.raised)
        .role("button")
        .label(label)
        .help(label)
        .child(icon(i, ui.c.quiet))
}

/// One of the `row_actions`.
pub fn mini_button(ui: &Ui, i: &'static Icon, label: &str) -> El {
    row()
        .size(24.0, 24.0)
        .center()
        .radius(radius::SMALL)
        .hover_fill(ui.c.control)
        .role("button")
        .label(label)
        .help(label)
        .child(small_icon(i, ui.c.text))
}

/// A full-width button in the sidebar's top part.
pub fn nav_button(ui: &Ui, i: &'static Icon, label: &str) -> El {
    row()
        .w_full()
        .h(ui.pick(32.0, 44.0))
        .px(space::S2)
        .gap(space::S2)
        .center_y()
        .radius(radius::SMALL)
        .hover_fill(ui.c.raised)
        .role("button")
        .label(label)
        .child(icon(i, ui.c.quiet))
        .child(text(label).font(ui.body()).color(ui.c.quiet))
}

/// One word of a set of choices, underlined when chosen, with an optional count.
pub fn tab(ui: &Ui, label: &str, count: Option<usize>, chosen: bool) -> El {
    let (font, color) = if chosen {
        (ui.body_strong(), ui.c.text)
    } else {
        (ui.body(), ui.c.quiet)
    };
    let mut words = row()
        .gap(5.0)
        .center_y()
        .py(ui.pick(5.0, 10.0))
        .child(text(label).font(font).color(color));
    if let Some(n) = count {
        words = words.child(text(n.to_string()).font(ui.small()).color(ui.c.faint));
    }
    let underline = if chosen {
        ui.c.text
    } else {
        Color::TRANSPARENT
    };
    rune::col()
        .role("tab")
        .label(label)
        .a11y_selected(chosen)
        .child(words)
        .child(el().w_full().h(1.5).fill(underline))
}
