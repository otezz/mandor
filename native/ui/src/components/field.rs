use rune::edit::TextEdit;
use rune::{El, Tx, row, text_input};

use super::icons::{SEARCH, icon};
use crate::style::{Ui, radius, space};

/// A one-line search box; Escape empties it.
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
    around.child(icon(&SEARCH, color)).child(
        text_input(value, ui.body())
            .key(key)
            .single_line()
            .grow(1.0)
            .min_w(0.0)
            .color(ui.c.text)
            .placeholder(label, color)
            .label(label)
            .on_edit(field)
            .on_input_key(move |s: &mut S, ev, _: &mut Tx| {
                let clear = ev.key == rune::Key::Escape && !field(s).text.is_empty();
                if clear {
                    field(s).clear();
                }
                clear
            }),
    )
}

/// Keeps a search field at the end of a heading small.
pub fn field_end(field: El) -> El {
    row().w(200.0).child(field)
}
