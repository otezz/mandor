use rune::edit::TextEdit;
use rune::{El, Tx, row, text, text_input};

use super::button::{icon_button, mini_button};
use super::icons::{CLOSE, DOWN, SEARCH, UP, icon};
use crate::style::{Ui, radius, space};

/// A one-line search box; Escape empties it, and so does the button at its end.
pub fn search_field<S: 'static>(
    ui: &Ui,
    key: &'static str,
    label: &str,
    value: &TextEdit,
    field: fn(&mut S) -> &mut TextEdit,
) -> El {
    let color = if value.focused { ui.c.text } else { ui.c.quiet };
    let mut around = row()
        .w_full()
        .h(ui.pick(32.0, 44.0))
        .px(space::S2)
        .gap(space::S2)
        .center_y()
        .radius(radius::SMALL)
        .hover_fill(ui.c.raised);
    if value.focused {
        around = around.fill(ui.c.raised);
    }
    let clear = (!crate::typing::typed(value).is_empty()).then(|| {
        let button = if ui.narrow { icon_button } else { mini_button };
        button(ui, &CLOSE, "Clear")
            .key(format!("clear-{key}"))
            .on_press(move |s: &mut S, tx: &mut Tx| {
                field(s).clear();
                tx.focus(key, false);
            })
    });
    let input = text_input(value, ui.body())
        .key(key)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(ui.c.text)
        .placeholder(label, color)
        .label(label)
        .on_edit(field)
        .on_input_key(move |s: &mut S, ev, _: &mut Tx| {
            let clear = ev.key == rune::Key::Escape && !crate::typing::typed(field(s)).is_empty();
            if clear {
                field(s).clear();
            }
            clear
        });
    around
        .child(icon(&SEARCH, color))
        .child(input)
        .children(clear)
}

/// Writes another name in the place of a row. `done` with whether to take it.
pub fn name_field<S: 'static>(
    ui: &Ui,
    key: &'static str,
    value: &TextEdit,
    field: fn(&mut S) -> &mut TextEdit,
    done: fn(&mut S, bool, &mut Tx),
) -> El {
    let input = text_input(value, ui.body())
        .key(key)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(ui.c.text)
        .label("Name")
        .select_all_on_focus(true)
        .on_edit(field)
        .on_submit(move |s: &mut S, tx: &mut Tx| done(s, true, tx))
        .on_focus_change(move |s: &mut S, focused, tx: &mut Tx| {
            if !focused {
                done(s, true, tx);
            }
        })
        .on_input_key(move |s: &mut S, ev, tx: &mut Tx| {
            let leave = ev.key == rune::Key::Escape;
            if leave {
                done(s, false, tx);
            }
            leave
        });
    row()
        .key("naming")
        .w_full()
        .h(ui.pick(28.0, 46.0))
        .mb(2.0)
        .px(space::S2)
        .center_y()
        .radius(radius::SMALL)
        .fill(ui.c.surface)
        .border(1.0, ui.c.text.alpha(0.3))
        .child(input)
}

/// Keeps a search field at the end of a heading small.
pub fn field_end(field: El) -> El {
    row().w(200.0).child(field)
}

/// Looks for words in the conversation, in a strip above it.
pub fn find_bar<S: 'static>(
    ui: &Ui,
    key: &'static str,
    value: &TextEdit,
    count: &str,
    field: fn(&mut S) -> &mut TextEdit,
    next: fn(&mut S, bool, &mut Tx),
    close: fn(&mut S, &mut Tx),
) -> El {
    let input = text_input(value, ui.body())
        .key(key)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(ui.c.text)
        .placeholder("Find", ui.c.quiet)
        .label("Find in the conversation")
        .select_all_on_focus(true)
        .on_edit(field)
        .on_submit(move |s: &mut S, tx: &mut Tx| next(s, false, tx))
        .on_input_key(move |s: &mut S, ev, tx: &mut Tx| {
            match ev.key {
                rune::Key::Escape => close(s, tx),
                rune::Key::Enter if ev.mods.shift => next(s, true, tx),
                _ => return false,
            }
            true
        });
    let step = |icon, label: &str, back| {
        icon_button(ui, icon, label)
            .key(format!("find-{label}"))
            .on_press(move |s: &mut S, tx: &mut Tx| next(s, back, tx))
    };
    let card = row()
        .w(ui.pick(340.0, 320.0))
        .pl(space::S3)
        .pr(space::S1)
        .py(space::S1)
        .gap(space::S1)
        .center_y()
        .radius(radius::CARD)
        .fill(ui.c.raised)
        .border(1.0, ui.c.line)
        .shadow(2.0, 8.0, ui.c.shadow)
        .child(input)
        .child(text(count).font(ui.small()).color(ui.c.quiet))
        .child(step(&UP, "Previous", true))
        .child(step(&DOWN, "Next", false))
        .child(
            icon_button(ui, &CLOSE, "Close")
                .key("close-find")
                .on_press(close),
        );
    row()
        .key("find-bar")
        .w_full()
        .px(space::S4)
        .pb(space::S2)
        .justify_end()
        .child(card)
}
