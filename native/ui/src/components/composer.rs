use rune::edit::TextEdit;
use rune::{Align, Color, El, Icon, Side, Tx, auto_grow, col, el, row, text, text_input};

use super::icons::{
    CHECK, CHEVRON_DOWN, CLOSE, FILE, HOURGLASS, STOP, TERMINAL, UP, icon, small_icon,
};
use super::layout::hairline;
use super::status::level_color;
use crate::limits::Level;
use crate::style::{COLUMN_W, Ui, radius, space};

/// The strip under the conversation that holds the message box.
pub fn dock(ui: &Ui) -> El {
    col()
        .key("dock")
        .w_full()
        .px(ui.pick(space::S3, space::S2))
        .pb(space::S3)
        .items_center()
}

/// What the message box is for right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxFor {
    Message,
    /// Claude waits for an answer.
    Answer,
    /// What is written runs in the shell.
    Shell,
}

/// The message box itself.
pub fn message_box(ui: &Ui, key: impl Into<String>, focused: bool, what: BoxFor) -> El {
    let edge = match (what, focused) {
        (BoxFor::Answer, _) => ui.c.needs,
        (BoxFor::Shell, _) => ui.c.done,
        (BoxFor::Message, true) => ui.c.text.alpha(0.3),
        (BoxFor::Message, false) => ui.c.line,
    };
    col()
        .key(key.into())
        .w_full()
        .max_w(COLUMN_W + space::S5)
        .radius(radius::COMPOSER)
        .fill(ui.c.r#box)
        .border(1.0, edge)
        .shadow(1.0, 3.0, ui.c.shadow.alpha(0.12))
}

/// Where the message is written. It grows with what is in it. `keys` sees each key first.
/// Return sends, unless it `breaks` the line, as on a phone, whose keyboard has no other key for that.
#[allow(clippy::too_many_arguments)]
pub fn message_field<S: 'static>(
    ui: &Ui,
    key: &'static str,
    what: BoxFor,
    hint: &str,
    value: &TextEdit,
    breaks: bool,
    field: fn(&mut S) -> &mut TextEdit,
    send: impl Fn(&mut S, &mut Tx) + 'static,
    keys: impl Fn(&mut S, &rune::KeyEvent, &mut Tx) -> bool + 'static,
    paste: impl Fn(&mut S, &rune::ClipboardContent) -> bool + 'static,
) -> El {
    let font = match what {
        BoxFor::Shell => ui.code(),
        _ => ui.reading(),
    };
    let input = text_input(value, font)
        .key(key)
        .w_full()
        .color(ui.c.text)
        .placeholder(hint, ui.c.faint)
        .label("Message")
        .return_inserts_newline(breaks)
        .on_edit(field)
        .on_submit(send)
        .on_input_key(keys)
        .on_input_paste(move |s: &mut S, content, _| paste(s, content));
    field_place().child(auto_grow(input, 1, 8))
}

/// A `message_field` of a session that doesn't have the keyboard: it takes the same place.
pub fn resting_field(ui: &Ui, hint: &str, value: &str) -> El {
    let (words, color) = match value {
        "" => (hint, ui.c.faint),
        value => (value, ui.c.text),
    };
    let words = text(words).font(ui.reading()).color(color).w_full();
    field_place().child(words.max_lines(8))
}

/// A field with room for something to press beside it. It stays in here without that too: a
/// field that moves in the tree has a phone's keyboard start over in the middle of a word.
pub fn field_with(field: El, end: Option<El>) -> El {
    row()
        .w_full()
        .items_start()
        .child(col().grow(1.0).min_w(0.0).child(field))
        .children(end)
}

/// Takes what a field suggests, where there is no key for it.
pub fn take_button(ui: &Ui, label: &str) -> El {
    row()
        .h(ui.pick(32.0, 44.0))
        .mt(space::S1)
        .px(space::S4)
        .center()
        .role("button")
        .label("Use the suggestion")
        .child(text(label).font(ui.body_strong()).color(ui.c.text))
}

fn field_place() -> El {
    col()
        .key("field")
        .w_full()
        .min_h(58.0)
        .px(space::S4)
        .pt(14.0)
        .pb(space::S2)
}

/// The row under the text: pickers, then the send button.
pub fn box_foot(ui: &Ui) -> El {
    row()
        .key("foot")
        .w_full()
        .px(space::S2)
        .pb(space::S2)
        .gap(2.0)
        .min_h(ui.pick(40.0, 48.0))
        .center_y()
}

/// Says that what is written is a command for the shell, not a message.
pub fn shell_mark(ui: &Ui) -> El {
    let about = "Runs right away, Claude sees the output";
    row()
        .key("shell")
        .role("status")
        .label("Shell command")
        .min_w(0.0)
        .shrink()
        .px(space::S2)
        .gap(space::S2)
        .center_y()
        .child(icon(&TERMINAL, ui.c.done))
        .child(text("Shell command").font(ui.body()).color(ui.c.done))
        .child(
            text(about)
                .font(ui.small())
                .color(ui.c.faint)
                .min_w(0.0)
                .shrink()
                .truncate(),
        )
}

/// Several `picker`s; in the narrow layout they take as many lines as they need.
pub fn picker_row(ui: &Ui, pickers: impl IntoIterator<Item = El>) -> El {
    let line = row().min_w(0.0).gap(2.0).children(pickers);
    if ui.narrow {
        line.w_full().px(space::S2).flex_wrap()
    } else {
        line.shrink()
    }
}

/// Shows a choice, and opens the menu to change it.
pub fn picker(ui: &Ui, what: &str, value: &str, open: bool) -> El {
    picker_with(ui, None, what, value, open)
}

/// A `picker` with something before its words, to tell it from others.
pub fn picker_with(ui: &Ui, lead: Option<El>, what: &str, value: &str, open: bool) -> El {
    picker_of(ui, lead, what, value, "", open)
}

/// A `picker` for several things: the main one, and quieter the rest.
pub fn picker_more(ui: &Ui, what: &str, value: &str, more: &str, open: bool) -> El {
    picker_of(ui, None, what, value, more, open)
}

fn picker_of(ui: &Ui, lead: Option<El>, what: &str, value: &str, more: &str, open: bool) -> El {
    let label = match more {
        "" => format!("{what}: {value}"),
        more => format!("{what}: {value}, {more}"),
    };
    let rest = (!more.is_empty()).then(|| {
        let rest = text(more).font(ui.body()).color(ui.c.faint);
        rest.min_w(0.0).shrink().truncate()
    });
    let button = row()
        .h(ui.pick(30.0, 40.0))
        .px(space::S2)
        .gap(space::S1)
        .center_y()
        .min_w(0.0)
        .shrink()
        .radius(radius::SMALL)
        .hover_group()
        .hover_fill(ui.c.control)
        .role("button")
        .label(label)
        .help(what)
        .expanded(open)
        .children(lead)
        .child(
            text(value)
                .font(ui.body())
                .color(if open { ui.c.text } else { ui.c.quiet })
                .group_color(ui.c.text)
                .min_w(0.0)
                .shrink()
                .truncate(),
        )
        .children(rest)
        .child(small_icon(&CHEVRON_DOWN, ui.c.quiet));
    if open {
        button.fill(ui.c.control)
    } else {
        button
    }
}

/// Pushes what follows to the end of a row.
pub fn spacer() -> El {
    el().grow(1.0)
}

/// Sends the message, or stops claude.
pub fn send_button(ui: &Ui, stop: bool, enabled: bool) -> El {
    let side = ui.pick(32.0, 36.0);
    let (label, i): (_, &'static Icon) = if stop { ("Stop", &STOP) } else { ("Send", &UP) };
    let button = row()
        .size(side, side)
        .center()
        .radius(9.0)
        .role("button")
        .label(label)
        .help(label);
    if enabled {
        button
            .fill(ui.c.button)
            .hover_brightness(1.1)
            .child(icon(i, ui.c.button_text))
    } else {
        button.fill(ui.c.control).child(icon(i, ui.c.faint))
    }
}

/// In place of the send button: the message goes by itself once everything is added to it.
pub fn waiting_button(ui: &Ui) -> El {
    let side = ui.pick(32.0, 36.0);
    let label = "Sends once everything is added";
    row()
        .size(side, side)
        .center()
        .radius(9.0)
        .role("status")
        .label(label)
        .help(label)
        .fill(ui.c.control)
        .child(icon(&HOURGLASS, ui.c.text))
}

/// A button with a word on it; the `main` one is what most people want.
pub fn button(ui: &Ui, label: &str, main: bool) -> El {
    let (fill, ink) = if main {
        (ui.c.button, ui.c.button_text)
    } else {
        (ui.c.control, ui.c.text)
    };
    let button = row()
        .h(ui.pick(32.0, 44.0))
        .px(14.0)
        .center()
        .radius(radius::BUTTON)
        .fill(fill)
        .hover_brightness(1.1)
        .role("button")
        .label(label)
        .child(text(label).font(ui.body_strong()).color(ink));
    if ui.narrow { button.grow(1.0) } else { button }
}

/// Words that do something when pressed.
pub fn link_button(ui: &Ui, label: &str) -> El {
    text(label)
        .font(ui.small_strong())
        .color(ui.c.text)
        .role("button")
        .label(label)
}

/// What claude asks, on top of the message box: a heading, more about it, then the answers.
pub fn ask_panel(ui: &Ui, heading: &str, count: &str, about: &str) -> El {
    let dot = el().size(8.0, 8.0).radius(4.0).fill(ui.c.needs);
    let mut head = row().w_full().gap(space::S2).items_start();
    head = head.child(row().h(ui.reading().line_height).center_y().child(dot));
    head = head.child(
        text(heading)
            .font(ui.reading_strong())
            .color(ui.c.text)
            .grow(1.0)
            .min_w(0.0)
            .wrap_anywhere(),
    );
    if !count.is_empty() {
        let count = text(count).font(ui.small()).color(ui.c.quiet);
        head = head.child(row().h(ui.reading().line_height).center_y().child(count));
    }
    let panel = col()
        .key("ask")
        .w_full()
        .px(space::S4)
        .pt(space::S3)
        .pb(space::S4)
        .gap(space::S3)
        .role("group")
        .label(heading);
    if about.is_empty() {
        return panel.child(head);
    }
    let about = text(about)
        .font(ui.body())
        .color(ui.c.quiet)
        .wrap_anywhere();
    panel.child(col().w_full().gap(2.0).child(head).child(about))
}

/// The line between what claude asks and the box to write in.
pub fn divider(ui: &Ui) -> El {
    hairline(ui).key("divider")
}

/// What a request is about, in full; it scrolls when long.
pub fn ask_detail(ui: &Ui, content: El) -> El {
    col()
        .key("detail")
        .w_full()
        .max_h(ui.pick(280.0, 200.0))
        .radius(radius::SMALL)
        .fill(ui.c.text.alpha(0.06))
        .px(space::S3)
        .py(space::S2)
        .scroll(rune::ScrollSpec::default())
        .child(content)
}

/// A command to be run, or a path to be read.
pub fn ask_code(ui: &Ui, code: &str) -> El {
    text(code)
        .font(ui.code())
        .color(ui.c.text)
        .w_full()
        .wrap_anywhere()
        .selectable(true)
}

/// Holds the answers to a request.
pub fn ask_actions() -> El {
    row().key("actions").w_full().gap(space::S2).flex_wrap()
}

/// One of several answers to choose from, with what it means.
pub fn choice(ui: &Ui, label: &str, about: &str, picked: bool) -> El {
    let edge = if picked { ui.c.text } else { ui.c.line };
    let mut words = col()
        .grow(1.0)
        .min_w(0.0)
        .child(text(label).font(ui.body_strong()).color(ui.c.text).wrap());
    if !about.is_empty() {
        words = words.child(text(about).font(ui.body()).color(ui.c.quiet).wrap());
    }
    let line = row()
        .w_full()
        .px(space::S3)
        .py(space::S2)
        .gap(space::S2)
        .center_y()
        .radius(radius::BUTTON)
        .border(1.0, edge)
        .hover_fill(ui.c.control)
        .role("button")
        .label(label)
        .a11y_selected(picked)
        .child(words);
    if picked {
        line.child(small_icon(&CHECK, ui.c.text))
    } else {
        line
    }
}

/// One of several questions asked together: what it is, more about it, and its `choice`s.
pub fn question_part(
    ui: &Ui,
    heading: &str,
    about: &str,
    choices: impl IntoIterator<Item = El>,
) -> El {
    let words = |words: &str, font, color| text(words).font(font).color(color).wrap();
    let about = (!about.is_empty()).then(|| words(about, ui.body(), ui.c.quiet));
    let head = col()
        .w_full()
        .gap(2.0)
        .child(words(heading, ui.body_strong(), ui.c.text))
        .children(about);
    col()
        .w_full()
        .gap(space::S2)
        .role("group")
        .label(heading)
        .child(head)
        .child(col().w_full().gap(space::S1).children(choices))
}

/// Holds the `question_part`s.
pub fn question_list(ui: &Ui, parts: impl IntoIterator<Item = El>) -> El {
    col()
        .key("questions")
        .w_full()
        .max_h(ui.pick(420.0, 320.0))
        .gap(space::S5)
        .scroll(rune::ScrollSpec::default())
        .children(parts)
}

/// Holds the `choice`s of a question.
pub fn choice_list(ui: &Ui, choices: impl IntoIterator<Item = El>) -> El {
    col()
        .key("choices")
        .w_full()
        .max_h(ui.pick(320.0, 260.0))
        .gap(space::S1)
        .scroll(rune::ScrollSpec::default())
        .children(choices)
}

/// Something added to the message, with a way to take it off again.
pub fn attachment(ui: &Ui, preview: El, remove: El) -> El {
    preview.child(
        remove
            .pin(None, Some(space::S1), Some(space::S1), None)
            .fill(ui.c.r#box),
    )
}

/// A file that goes along, by its name; `path` in full as its tooltip.
pub fn file_chip(ui: &Ui, path: &str, remove: El) -> El {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    // Mandor puts 16 random digits before the name of a file that is copied to it.
    let name = match name.split_once('-') {
        Some((n, own)) if n.len() == 16 && n.chars().all(|c| c.is_ascii_hexdigit()) => own,
        _ => name,
    };
    row()
        .h(28.0)
        .max_w(240.0)
        .pl(space::S2)
        .pr(space::S1)
        .gap(6.0)
        .center_y()
        .radius(radius::SMALL)
        .fill(ui.c.control)
        .help(path)
        .child(small_icon(&FILE, ui.c.quiet))
        .child(
            text(name)
                .font(ui.body())
                .color(ui.c.text)
                .min_w(0.0)
                .shrink()
                .truncate(),
        )
        .child(remove)
}

/// Goes to another place in what is scrolled; it floats over it.
pub fn jump_button(ui: &Ui, shape: &'static Icon, words: &str) -> El {
    let side = ui.pick(32.0, 40.0);
    row()
        .size(side, side)
        .center()
        .radius(side / 2.0)
        .fill(ui.c.raised)
        .border(1.0, ui.c.line)
        .shadow(2.0, 8.0, ui.c.shadow)
        .hover_brightness(1.1)
        .role("button")
        .label(words)
        .help(words)
        .child(icon(shape, ui.c.text))
}

/// Places what floats above the message box, in the middle.
pub fn above_box(ui: &Ui, floating: impl IntoIterator<Item = El>) -> El {
    let up = ui.pick(32.0, 40.0) + space::S3;
    row()
        .key("above")
        .pin(Some(0.0), Some(-up), Some(0.0), None)
        .justify_center()
        .gap(space::S2)
        .children(floating)
}

/// Commands for what is typed, on top of the box keyed `anchor` and no further than what is
/// keyed `within`. The text keeps the keyboard.
pub fn suggestion_list(
    ui: &Ui,
    anchor: &str,
    within: &str,
    items: impl IntoIterator<Item = El>,
) -> El {
    col()
        .key("suggestions")
        .w(ui.pick(480.0, 340.0))
        .padding(space::S1)
        .radius(radius::CARD)
        .fill(ui.c.raised)
        .border(1.0, ui.c.line)
        .shadow(10.0, 30.0, ui.c.shadow)
        .role("listbox")
        .label("Commands")
        .scroll(rune::ScrollSpec::default())
        .anchored_fit(anchor, Side::Top, Align::Start, space::S1)
        .anchored_in(within)
        .children(items)
}

/// One command in a `suggestion_list`.
pub fn suggestion(ui: &Ui, name: &str, hint: &str, about: &str, chosen: bool) -> El {
    let mut line = row()
        .w_full()
        .min_h(ui.pick(30.0, 44.0))
        .px(space::S2)
        .gap(space::S2)
        .center_y()
        .radius(radius::SMALL)
        .hover_fill(ui.c.control)
        .role("option")
        .label(name)
        .a11y_selected(chosen)
        .preserve_focus_on_press(true)
        .child(
            text(format!("/{name}"))
                .font(ui.code())
                .color(ui.c.text)
                .min_w(0.0)
                .shrink()
                .truncate(),
        );
    if !hint.is_empty() {
        line = line.child(
            text(hint)
                .font(ui.small())
                .color(ui.c.faint)
                .max_w(140.0)
                .truncate(),
        );
    }
    line = line.child(
        text(about)
            .font(ui.small())
            .color(ui.c.quiet)
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    );
    if chosen {
        line.fill(ui.c.control)
    } else {
        line
    }
}

/// Lies over the conversation while files are held over it.
pub fn drop_note(ui: &Ui) -> El {
    col()
        .key("drop-note")
        .pin(
            Some(space::S2),
            Some(space::S2),
            Some(space::S2),
            Some(space::S2),
        )
        .center()
        .radius(radius::CARD)
        .fill(ui.c.surface.alpha(0.9))
        .border(1.5, ui.c.done)
        .inert()
        .child(
            text("Drop to add to the message")
                .font(ui.heading())
                .color(ui.c.text),
        )
}

/// A round button over a picture.
pub fn remove_button(ui: &Ui, label: &str) -> El {
    row()
        .size(20.0, 20.0)
        .center()
        .radius(10.0)
        .role("button")
        .label(label)
        .child(small_icon(&CLOSE, ui.c.text))
}

/// Holds the `attachment`s above the text.
pub fn attachment_row(items: impl IntoIterator<Item = El>) -> El {
    row()
        .key("attached")
        .w_full()
        .px(space::S4)
        .pt(space::S3)
        .gap(space::S2)
        .flex_wrap()
        .children(items)
}

/// Under the box: where the session works, and `line_fact`s about it, on a line of their own
/// if they don't fit beside it.
pub fn fact_line(place: El, facts: impl IntoIterator<Item = El>) -> El {
    row()
        .key("facts")
        .w_full()
        .max_w(COLUMN_W)
        .pt(space::S2)
        .gap(space::S4)
        .center_y()
        .flex_wrap()
        .child(row().key("place").grow(1.0).child(place.truncate()))
        .child(
            row()
                .key("known")
                .gap(space::S4)
                .flex_wrap()
                .children(facts),
        )
}

/// A few quiet words in a `fact_line`, unless something is `wrong`.
pub fn line_fact(ui: &Ui, words: &str, wrong: bool) -> El {
    let color = if wrong { ui.c.needs } else { ui.c.faint };
    text(words).font(ui.small()).color(color)
}

/// A `line_fact` about a usage limit.
pub fn limit_fact(ui: &Ui, words: &str, level: Level) -> El {
    let color = level_color(ui, level, ui.c.faint);
    text(words).font(ui.small()).color(color)
}

/// A list of choices floating over the rest, beside what is keyed `anchor`.
pub fn menu<S: 'static>(
    ui: &Ui,
    anchor: &str,
    side: Side,
    heading: &str,
    items: impl IntoIterator<Item = El>,
    close: impl Fn(&mut S) + 'static,
) -> El {
    menu_list(ui, heading, items, move |s: &mut S, _| close(s))
        .anchored_fit(anchor, side, Align::Start, space::S1)
        .focus_return(anchor)
}

/// A `menu` with room for titles.
pub fn wide_menu(menu: El) -> El {
    menu.min_w(320.0)
}

/// A `menu` where the pointer is, in window points.
pub fn menu_at<S: 'static>(
    ui: &Ui,
    (x, y): (f32, f32),
    heading: &str,
    items: impl IntoIterator<Item = El>,
    close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    menu_list(ui, heading, items, close).anchored_rect_fit(
        [x, y, 0.0, 0.0],
        Side::Bottom,
        Align::Start,
        0.0,
    )
}

fn menu_list<S: 'static>(
    ui: &Ui,
    heading: &str,
    items: impl IntoIterator<Item = El>,
    close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let head = (!heading.is_empty()).then(|| {
        let heading = text(heading).font(ui.small()).color(ui.c.quiet);
        row().px(space::S2).pt(6.0).pb(2.0).child(heading)
    });
    menu_box(ui, heading, head, items, close)
}

/// What a menu is in: `head`, then its items.
pub(super) fn menu_box<S: 'static>(
    ui: &Ui,
    label: &str,
    head: Option<El>,
    items: impl IntoIterator<Item = El>,
    close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let menu = col()
        .key("menu")
        .min_w(200.0)
        .max_w(360.0)
        .padding(space::S1)
        .radius(radius::CARD)
        .fill(ui.c.raised)
        .border(1.0, ui.c.line)
        .shadow(10.0, 30.0, ui.c.shadow)
        .role("menu")
        .label(label)
        .focus_group()
        .scroll(rune::ScrollSpec::default())
        .modal_tx(true, close)
        .children(head);
    // Arrow keys move on from the item that has the keyboard.
    let mut items = items.into_iter();
    let first = items.next().map(El::autofocus);
    menu.children(first.into_iter().chain(items))
}

/// Something other than a choice in a `menu`.
pub fn menu_part(content: El) -> El {
    col()
        .w_full()
        .min_w(280.0)
        .padding(space::S2)
        .child(content)
}

/// Sets the items of a `menu` apart.
pub fn menu_divider(ui: &Ui) -> El {
    col().w_full().py(space::S1).child(hairline(ui))
}

/// An item that takes something away.
pub fn menu_danger(ui: &Ui, label: &str) -> El {
    menu_line(ui, None, label, "", ui.c.del)
}

/// An item that can't be chosen now.
pub fn menu_off(ui: &Ui, label: &str) -> El {
    menu_words(ui, None, label, "", ui.c.faint)
}

/// One choice in a `menu`.
pub fn menu_item(ui: &Ui, label: &str, about: &str, chosen: bool) -> El {
    menu_choice(ui, None, label, about, chosen)
}

/// A `menu_item` with a picture of what it stands for.
pub fn menu_item_with(ui: &Ui, lead: El, label: &str, chosen: bool) -> El {
    menu_choice(ui, Some(lead), label, "", chosen)
}

/// A session in a `menu`: what it does now, in red when it waits for the user, and where it is.
pub fn menu_session(ui: &Ui, name: &str, state: &str, asks: bool, place: &str) -> El {
    let color = if asks { ui.c.needs } else { ui.c.quiet };
    let small = |words: &str| text(words).font(ui.small());
    let mut about = row().gap(space::S1).child(small(state).color(color));
    if !place.is_empty() {
        let place = small(&format!("\u{b7} {place}")).color(ui.c.quiet);
        about = about.child(place.min_w(0.0).truncate());
    }
    pressable(ui, menu_row(ui, None, name, Some(about), ui.c.text))
        .label(format!("{name}, {state}"))
}

fn menu_choice(ui: &Ui, lead: Option<El>, label: &str, about: &str, chosen: bool) -> El {
    let item = menu_line(ui, lead, label, about, ui.c.text);
    if chosen {
        item.child(small_icon(&CHECK, ui.c.text))
    } else {
        item
    }
}

fn menu_line(ui: &Ui, lead: Option<El>, label: &str, about: &str, color: Color) -> El {
    pressable(ui, menu_words(ui, lead, label, about, color))
}

fn pressable(ui: &Ui, item: El) -> El {
    item.hover_fill(ui.c.control).focusable(true)
}

fn menu_words(ui: &Ui, lead: Option<El>, label: &str, about: &str, color: Color) -> El {
    let small = || text(about).font(ui.small()).color(ui.c.quiet).truncate();
    let about = (!about.is_empty()).then(small);
    menu_row(ui, lead, label, about, color)
}

fn menu_row(ui: &Ui, lead: Option<El>, label: &str, about: Option<El>, color: Color) -> El {
    let pad = if about.is_some() { 5.0 } else { 0.0 };
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .child(text(label).font(ui.body()).color(color).truncate())
        .children(about);
    row()
        .w_full()
        .min_h(ui.pick(32.0, 44.0))
        .px(space::S2)
        .py(pad)
        .gap(space::S3)
        .center_y()
        .radius(radius::SMALL)
        .role("menuitem")
        .label(label)
        .children(lead)
        .child(words)
}
