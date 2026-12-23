use rune::edit::TextEdit;
use rune::{El, Tx, col, row, text, text_input};

use super::icons::{CHECK, FOLDER, icon, small_icon};
use crate::style::{Ui, radius, space};

/// A window over the rest, with a heading, its content and buttons at the end. Escape and a
/// click beside it `close` it.
pub fn dialog<S: 'static>(
    ui: &Ui,
    heading: &str,
    content: impl IntoIterator<Item = El>,
    buttons: impl IntoIterator<Item = El>,
    close: impl Fn(&mut S) + 'static,
) -> El {
    over_all(ui, heading, content, buttons, true, close)
}

/// A dialog that came up by itself: a press beside it, meant for what was there, does nothing.
pub fn asking_dialog<S: 'static>(
    ui: &Ui,
    heading: &str,
    content: impl IntoIterator<Item = El>,
    buttons: impl IntoIterator<Item = El>,
    close: impl Fn(&mut S) + 'static,
) -> El {
    over_all(ui, heading, content, buttons, false, close)
}

fn over_all<S: 'static>(
    ui: &Ui,
    heading: &str,
    content: impl IntoIterator<Item = El>,
    buttons: impl IntoIterator<Item = El>,
    press_beside: bool,
    close: impl Fn(&mut S) + 'static,
) -> El {
    let buttons = row()
        .w_full()
        .pt(space::S2)
        .gap(space::S2)
        .justify_end()
        .children(buttons);
    let panel = col()
        .key("dialog")
        .w_full()
        .max_w(480.0)
        .max_h_frac(0.86)
        .padding(space::S5)
        .gap(space::S3)
        .radius(radius::COMPOSER)
        .fill(ui.c.raised)
        .border(1.0, ui.c.line)
        .shadow(16.0, 48.0, ui.c.shadow)
        .role("dialog")
        .label(heading)
        .child(
            text(heading)
                .font(ui.heading())
                .color(ui.c.text)
                .w_full()
                .wrap(),
        )
        .children(content)
        .child(buttons)
        .modal(press_beside, close);
    col()
        // So that one dialog doesn't turn into the next.
        .key(format!("dialog-{heading}"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .padding(space::S4)
        .center()
        .fill(ui.c.shadow)
        .child(panel)
}

/// What a dialog says.
pub fn dialog_text(ui: &Ui, words: &str) -> El {
    text(words)
        .font(ui.body())
        .color(ui.c.quiet)
        .w_full()
        .wrap()
}

/// A list in a dialog that scrolls when it is long.
pub fn dialog_list(ui: &Ui, key: &'static str, rows: impl IntoIterator<Item = El>) -> El {
    col()
        .key(key)
        .w_full()
        .h(300.0)
        .min_h(80.0)
        .shrink()
        .padding(space::S1)
        .radius(radius::BUTTON)
        .border(1.0, ui.c.line)
        .scroll(rune::ScrollSpec::default())
        .children(rows)
}

/// A folder to go into.
pub fn folder_row(ui: &Ui, name: &str) -> El {
    row()
        .w_full()
        .min_h(ui.pick(30.0, 44.0))
        .px(space::S2)
        .gap(space::S2)
        .center_y()
        .radius(radius::SMALL)
        .hover_fill(ui.c.control)
        .role("button")
        .label(name)
        .child(icon(&FOLDER, ui.c.quiet))
        .child(
            text(name)
                .font(ui.body())
                .color(ui.c.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
}

/// A line to write in, under its name. `keys` sees each key first.
pub fn text_field<S: 'static>(
    ui: &Ui,
    key: &'static str,
    name: &str,
    hint: &str,
    value: &TextEdit,
    field: fn(&mut S) -> &mut TextEdit,
    submit: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let edge = if value.focused {
        ui.c.text.alpha(0.3)
    } else {
        ui.c.line
    };
    let input = text_input(value, ui.body())
        .key(key)
        .single_line()
        .w_full()
        .color(ui.c.text)
        .placeholder(hint, ui.c.faint)
        .label(name)
        .select_all_on_focus(true)
        .on_edit(field)
        .on_submit(submit);
    let around = row()
        .w_full()
        .h(ui.pick(32.0, 44.0))
        .px(space::S2)
        .center_y()
        .radius(radius::SMALL)
        .fill(ui.c.surface)
        .border(1.0, edge)
        .child(input);
    let stack = col().key(format!("{key}-field")).w_full().gap(space::S1);
    if name.is_empty() {
        return stack.child(around);
    }
    stack
        .child(text(name).font(ui.small()).color(ui.c.quiet))
        .child(around)
}

/// Something that is on or off, with what it means.
pub fn check_row(ui: &Ui, label: &str, about: &str, on: bool) -> El {
    let (fill, edge) = if on {
        (ui.c.button, ui.c.button)
    } else {
        (ui.c.surface, ui.c.faint)
    };
    let mut square = row()
        .size(16.0, 16.0)
        .center()
        .radius(space::S1)
        .fill(fill)
        .border(1.0, edge);
    if on {
        square = square.child(small_icon(&CHECK, ui.c.button_text));
    }
    let mut words = col()
        .grow(1.0)
        .min_w(0.0)
        .child(text(label).font(ui.body()).color(ui.c.text).truncate());
    if !about.is_empty() {
        words = words.child(text(about).font(ui.small()).color(ui.c.quiet).truncate());
    }
    row()
        .w_full()
        .min_h(ui.pick(32.0, 44.0))
        .px(space::S2)
        .py(5.0)
        .gap(space::S3)
        .center_y()
        .radius(radius::SMALL)
        .hover_fill(ui.c.control)
        .role("checkbox")
        .label(label)
        .checked(on)
        .child(square)
        .child(words)
}
