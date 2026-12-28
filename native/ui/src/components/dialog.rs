use rune::edit::TextEdit;
use rune::{El, Icon, InputMode, Tx, col, row, text, text_input};

use super::icons::{CHECK, CHEVRON_DOWN, FILE, FOLDER, icon, small_icon};
use crate::style::{FORM_W, Ui, radius, space};

/// A window over the rest, with a heading, its content and buttons at the end. Escape and a
/// click beside it `close` it.
pub fn dialog<S: 'static>(
    ui: &Ui,
    heading: &str,
    content: impl IntoIterator<Item = El>,
    buttons: impl IntoIterator<Item = El>,
    close: impl Fn(&mut S) + 'static,
) -> El {
    let close = move |s: &mut S, _: &mut Tx| close(s);
    over_all(ui, heading, content, buttons, true, close)
}

/// A dialog that came up by itself: a press beside it, meant for what was there, does nothing.
pub fn asking_dialog<S: 'static>(
    ui: &Ui,
    heading: &str,
    content: impl IntoIterator<Item = El>,
    buttons: impl IntoIterator<Item = El>,
    close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    over_all(ui, heading, content, buttons, false, close)
}

fn over_all<S: 'static>(
    ui: &Ui,
    heading: &str,
    content: impl IntoIterator<Item = El>,
    buttons: impl IntoIterator<Item = El>,
    press_beside: bool,
    close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let panel = col()
        .key("dialog")
        .w_full()
        .max_w(480.0)
        .max_h_frac(0.94)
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
        .child(end_buttons(buttons))
        .modal_tx(press_beside, close);
    let [top, right, bottom, left] = ui.clear;
    col()
        // So that one dialog doesn't turn into the next.
        .key(format!("dialog-{heading}"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .pt(space::S4 + top)
        .pr(space::S4 + right)
        .pb(space::S4 + bottom)
        .pl(space::S4 + left)
        .center()
        .fill(ui.c.shadow)
        .child(panel)
}

/// The buttons that end a dialog or a form.
pub fn end_buttons(buttons: impl IntoIterator<Item = El>) -> El {
    row()
        .key("end-buttons")
        .w_full()
        .pt(space::S2)
        .gap(space::S2)
        .flex_wrap()
        .justify_end()
        .children(buttons)
}

/// What a dialog says.
pub fn dialog_text(ui: &Ui, words: &str) -> El {
    text(words)
        .font(ui.body())
        .color(ui.c.quiet)
        .w_full()
        .wrap()
}

/// A form that has the panel to itself: a heading over its fields, scrolling when they don't fit.
pub fn form_page(ui: &Ui, heading: &str, fields: impl IntoIterator<Item = El>) -> El {
    let side = ui.pick(space::S5, space::S4);
    let heading = text(heading).font(ui.heading()).color(ui.c.text);
    let column = col()
        .w_full()
        .max_w(FORM_W + 2.0 * side)
        .px(side)
        .pt(ui.pick(space::S6, space::S3))
        .pb(space::S6)
        .gap(ui.pick(space::S4, space::S3))
        .child(heading.w_full().wrap())
        .children(fields);
    col()
        .key("form-page")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(rune::ScrollSpec::default())
        .child(col().w_full().items_center().child(column))
}

/// Two short fields side by side.
pub fn field_pair(ui: &Ui, pair: [El; 2]) -> El {
    let half = |field: El| col().grow(1.0).flex_basis(0.0).min_w(0.0).child(field);
    row()
        .w_full()
        .gap(ui.pick(space::S3, space::S2))
        .children(pair.map(half))
}

/// A list that fills a dialog, and scrolls when it is long.
pub fn dialog_list(ui: &Ui, key: &'static str, rows: impl IntoIterator<Item = El>) -> El {
    framed_list(ui, key, rows)
        .h(300.0)
        .min_h(80.0)
        .shrink()
        .scroll(rune::ScrollSpec::default())
}

/// What the user asked in a `dialog_talk`.
pub fn talk_question(ui: &Ui, words: &str) -> El {
    text(words)
        .font(ui.body_strong())
        .color(ui.c.text)
        .w_full()
        .wrap_anywhere()
        .selectable(true)
}

/// A short talk in a dialog, which stays at its end.
pub fn dialog_talk(key: &'static str, rows: impl IntoIterator<Item = El>) -> El {
    let rows = col().w_full().gap(space::S3).children(rows);
    col()
        .key(key)
        .w_full()
        .max_h(420.0)
        .min_h(0.0)
        .shrink()
        .scroll(rune::ScrollSpec::stick_bottom())
        .child(rows)
}

/// A list as high as its rows, in a frame of its own.
pub fn framed_list(ui: &Ui, key: &'static str, rows: impl IntoIterator<Item = El>) -> El {
    col()
        .key(key)
        .w_full()
        .padding(space::S1)
        .radius(radius::BUTTON)
        .border(1.0, ui.c.line)
        .children(rows)
}

/// A folder to go into.
pub fn folder_row(ui: &Ui, name: &str) -> El {
    entry_row(ui, &FOLDER, name)
}

/// A file to take.
pub fn file_row(ui: &Ui, name: &str) -> El {
    entry_row(ui, &FILE, name)
}

fn entry_row(ui: &Ui, i: &'static Icon, name: &str) -> El {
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
        .child(icon(i, ui.c.quiet))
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
    prefixed_field(ui, key, name, "", hint, value, field, submit)
}

/// A `text_field` for the address of a computer, with a phone's keyboard for that.
pub fn address_field<S: 'static>(
    ui: &Ui,
    key: &'static str,
    name: &str,
    hint: &str,
    value: &TextEdit,
    field: fn(&mut S) -> &mut TextEdit,
    submit: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let input = line_input(ui, key, name, hint, value, field, submit).input_mode(InputMode::Url);
    named(ui, key, name, field_box(ui, edge(ui, value)).child(input))
}

const DOTS: &str = "••••••••••••";

/// A `text_field` for a password or a token: what is written shows as dots, and so does the
/// one that is `saved` already, which stays unless another is written.
#[allow(clippy::too_many_arguments)]
pub fn secret_field<S: 'static>(
    ui: &Ui,
    key: &'static str,
    name: &str,
    hint: &str,
    saved: bool,
    value: &TextEdit,
    field: fn(&mut S) -> &mut TextEdit,
    submit: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let named_so = match saved {
        true => format!("{name} (saved, type to replace it)"),
        false => name.to_owned(),
    };
    let mut input = line_input(ui, key, &named_so, hint, value, field, submit).secure();
    if saved {
        input = input.placeholder(DOTS, ui.c.text);
    }
    named(
        ui,
        key,
        &named_so,
        field_box(ui, edge(ui, value)).child(input),
    )
}

/// A `text_field` with words before what is written that stay there.
#[allow(clippy::too_many_arguments)]
pub fn prefixed_field<S: 'static>(
    ui: &Ui,
    key: &'static str,
    name: &str,
    prefix: &str,
    hint: &str,
    value: &TextEdit,
    field: fn(&mut S) -> &mut TextEdit,
    submit: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let input = line_input(ui, key, name, hint, value, field, submit);
    let prefix = (!prefix.is_empty()).then(|| {
        let words = text(prefix).font(ui.body()).color(ui.c.quiet);
        words.key("prefix").max_w(160.0).truncate()
    });
    let around = field_box(ui, edge(ui, value)).children(prefix).child(input);
    named(ui, key, name, around)
}

fn edge(ui: &Ui, value: &TextEdit) -> rune::Color {
    if value.focused {
        ui.c.text.alpha(0.3)
    } else {
        ui.c.line
    }
}

fn line_input<S: 'static>(
    ui: &Ui,
    key: &'static str,
    name: &str,
    hint: &str,
    value: &TextEdit,
    field: fn(&mut S) -> &mut TextEdit,
    submit: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    text_input(value, ui.body())
        .key(key)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(ui.c.text)
        .placeholder(hint, ui.c.faint)
        .label(name)
        .select_all_on_focus(true)
        .on_edit(field)
        .on_submit(submit)
}

fn field_box(ui: &Ui, edge: rune::Color) -> El {
    row()
        .w_full()
        .h(ui.pick(32.0, 44.0))
        .px(space::S2)
        .gap(space::S1)
        .center_y()
        .radius(radius::SMALL)
        .fill(ui.c.surface)
        .border(1.0, edge)
}

/// A field under its name.
fn named(ui: &Ui, key: &str, name: &str, field: El) -> El {
    let stack = col().key(format!("{key}-field")).w_full().gap(space::S1);
    if name.is_empty() {
        return stack.child(field);
    }
    stack
        .child(text(name).font(ui.small()).color(ui.c.quiet))
        .child(field)
}

/// Shows a choice under its name; `press` opens the menu to change it. `about` says more
/// about what is chosen.
pub fn select_field<S: 'static>(
    ui: &Ui,
    key: &'static str,
    name: &str,
    value: &str,
    about: &str,
    open: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let edge = if open {
        ui.c.text.alpha(0.3)
    } else {
        ui.c.line
    };
    let shown = text(value)
        .font(ui.body())
        .color(ui.c.text)
        .grow(1.0)
        .min_w(0.0)
        .truncate();
    let field = field_box(ui, edge)
        .key(key)
        .hover_fill(ui.c.control)
        .role("button")
        .label(format!("{name}: {value}"))
        .expanded(open)
        .on_press(press)
        .child(shown)
        .child(small_icon(&CHEVRON_DOWN, ui.c.quiet));
    let about = (!about.is_empty()).then(|| {
        let words = text(about).font(ui.small()).color(ui.c.faint);
        words.key("about").w_full().truncate()
    });
    named(ui, key, name, field).children(about)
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
