//! The menu of a session's choices, with pages behind some of its lines.

use rune::{Align, El, Side, Tx, col, el, row, text};

use super::button::{icon_button, mini_button};
use super::composer::{menu_box, menu_divider, menu_item, wide_menu};
use super::icons::{BACK, CHEVRON_RIGHT, CLOSE, small_icon};
use super::setting::switch;
use crate::style::{Ui, radius, space};

/// Groups of choices beside what is keyed `anchor`; in the narrow layout a sheet at the bottom,
/// with a card for each. `back` leads out of a page of it.
pub fn choices_menu<S: 'static>(
    ui: &Ui,
    anchor: &str,
    heading: &str,
    back: Option<fn(&mut S)>,
    groups: Vec<Vec<El>>,
    close: fn(&mut S),
) -> El {
    // A finger needs more room than a pointer.
    let small = if ui.narrow { icon_button } else { mini_button };
    let back = back.map(|back| {
        let button = small(ui, &BACK, "Back").key("menu-back");
        button.on_press(move |s: &mut S| back(s))
    });
    let close_tx = move |s: &mut S, _: &mut Tx| close(s);
    let groups = groups.into_iter().filter(|g| !g.is_empty());
    if !ui.narrow {
        let words = text(heading).font(ui.small()).color(ui.c.quiet);
        let head = row()
            .px(space::S2)
            .pt(6.0)
            .pb(2.0)
            .gap(space::S1)
            .center_y()
            .children(back)
            .child(words);
        let items = groups.enumerate().flat_map(|(i, group)| {
            let apart = (i > 0).then(|| menu_divider(ui));
            apart.into_iter().chain(group)
        });
        let menu = menu_box(ui, heading, Some(head), items, close_tx);
        return wide_menu(menu)
            .anchored_fit(anchor, Side::Top, Align::Start, space::S1)
            .focus_return(anchor);
    }
    let end = || row().size(40.0, 40.0).center();
    let head = row()
        .w_full()
        .center_y()
        .child(end().children(back))
        .child(el().grow(1.0))
        .child(text(heading).font(ui.body_strong()).color(ui.c.text))
        .child(el().grow(1.0))
        .child(end().child(small(ui, &CLOSE, "Close").key("menu-close").on_press(close)));
    let cards = groups.map(|group| {
        col()
            .w_full()
            .padding(space::S1)
            .radius(radius::CARD)
            .fill(ui.c.surface)
            .children(group)
    });
    let list = col()
        .key("choices")
        .w_full()
        .min_h(0.0)
        .shrink()
        .gap(space::S3)
        .scroll(rune::ScrollSpec::default())
        .children(cards);
    let sheet = col()
        .key("menu")
        .w_full()
        .max_h_frac(0.9)
        .padding(space::S3)
        .gap(space::S3)
        .radius(radius::COMPOSER)
        .fill(ui.c.raised)
        .border(1.0, ui.c.line)
        .role("menu")
        .label(heading)
        .child(head)
        .child(list)
        .modal_tx(true, close_tx)
        .focus_return(anchor);
    let [top, right, bottom, left] = ui.clear;
    col()
        .key("sheet")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .pt(space::S2 + top)
        .pr(space::S2 + right)
        .pb(space::S2 + bottom)
        .pl(space::S2 + left)
        .justify_end()
        .fill(ui.c.shadow)
        .child(sheet)
}

/// Leads to a page of the menu, and says what is chosen there.
pub fn menu_link(ui: &Ui, label: &str, value: &str) -> El {
    menu_item(ui, label, "", false)
        .child(text(value).font(ui.body()).color(ui.c.quiet))
        .child(small_icon(&CHEVRON_RIGHT, ui.c.quiet))
}

/// Something to turn on or off in a menu, which stays open.
pub fn menu_switch(ui: &Ui, label: &str, about: &str, on: bool) -> El {
    menu_item(ui, label, about, false).child(switch(ui, label, on))
}
