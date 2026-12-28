use super::icons::{BRANCH, FOLDER, small_icon};
use rune::{ChromeInsets, Cx, El, ScrollSpec, col, el, row, text};

use crate::style::{COLUMN_W, SIDEBAR_W, TITLEBAR_H, Ui, radius, space};

/// Lets the keyboard reach every control, and marks the one it is on, the same way everywhere.
pub fn keyboard<S>(ui: &Ui, cx: &mut Cx<S>) {
    cx.focus_ring(2.0, 1.0, ui.c.done);
    cx.web_focus();
    cx.press_on_return();
    cx.keyboard_focus_only();
    cx.tab_into_view();
}

/// The window's background, holding everything else, which stays clear of what a phone has at
/// its edges.
pub fn screen(ui: &Ui) -> El {
    let [top, right, bottom, left] = ui.clear;
    let screen = col().w_full().h_full().fill(ui.c.canvas);
    screen.pt(top).pr(right).pb(bottom).pl(left)
}

/// A `screen` that shows only the main panel, so that nothing around it has another shade.
pub fn surfaced(ui: &Ui, screen: El) -> El {
    screen.fill(ui.c.surface)
}

/// The top of a phone's page that isn't reached from another: its name, and what to do there.
pub fn page_head(ui: &Ui, name: &str, buttons: impl IntoIterator<Item = El>) -> El {
    let name = text(name).font(ui.heading()).color(ui.c.text);
    row()
        .w_full()
        .pl(space::S2)
        .gap(space::S1)
        .center_y()
        .child(name.grow(1.0))
        .children(buttons)
}

/// What is side by side under the title bar.
pub fn panes(panes: impl IntoIterator<Item = El>) -> El {
    row().w_full().grow(1.0).min_h(0.0).children(panes)
}

/// The band that stands in for the system's title bar: it moves the window, and its content
/// stays clear of the window's own buttons, which are `insets` wide. `end` is at its other end.
pub fn title_bar(
    ui: &Ui,
    insets: ChromeInsets,
    content: impl IntoIterator<Item = El>,
    end: El,
) -> El {
    row()
        .key("title-bar")
        .w_full()
        .h(TITLEBAR_H)
        .pl(insets.leading + ui.pick(10.0, space::S4))
        .pr(insets.trailing + space::S3)
        .gap(space::S2)
        .center_y()
        .fill(ui.c.canvas)
        .window_drag()
        .children(content)
        .child(text("Mandor").font(ui.body_strong()).color(ui.c.quiet))
        .child(el().grow(1.0))
        .child(end)
}

pub fn sidebar_panel(ui: &Ui) -> El {
    let panel = col().key("sidebar").h_full().min_h(0.0);
    if ui.narrow {
        panel.w_full()
    } else {
        panel.w(SIDEBAR_W)
    }
}

/// The sidebar's navigation buttons and search, one under the other.
pub fn nav_list() -> El {
    col()
        .w_full()
        .px(space::S2)
        .pt(space::S1)
        .pb(space::S3)
        .gap(1.0)
}

/// Holds a set of `tab`s.
pub fn tab_bar(ui: &Ui) -> El {
    row()
        .w_full()
        .px(space::S4)
        .pb(ui.pick(space::S1, space::S2))
        .gap(ui.pick(space::S4, space::S5))
}

/// The sidebar's rows and their headers, scrolling when they don't fit.
pub fn row_list(key: &'static str, rows: impl IntoIterator<Item = El>) -> El {
    let rows = col().w_full().px(space::S2).pb(space::S4).children(rows);
    scroller(key).child(rows)
}

/// A quiet line along the bottom of the sidebar, with room for buttons at the end.
pub fn footer_bar(status: El) -> El {
    row()
        .w_full()
        .pl(space::S4)
        .pr(space::S3)
        .pt(space::S2)
        .pb(space::S3)
        .gap(space::S2)
        .center_y()
        .child(row().grow(1.0).min_w(0.0).child(status))
}

/// What the footer says when there is nothing to press.
pub fn footer_text(ui: &Ui, words: &str) -> El {
    text(words)
        .key("status")
        .font(ui.small())
        .color(ui.c.quiet)
        .truncate_fade()
}

/// Something wrong with the whole window, across it.
pub fn banner(ui: &Ui, words: &str, button: Option<El>) -> El {
    let words = text(words).font(ui.body()).color(ui.c.needs);
    row()
        .key("banner")
        .w_full()
        .px(space::S4)
        .py(space::S2)
        .gap(space::S4)
        .justify_center()
        .center_y()
        .role("status")
        .child(words.shrink().wrap_anywhere())
        .children(button)
}

/// The surface the conversation sits on, inset from the window's edges.
pub fn main_panel(ui: &Ui, beside_sidebar: bool) -> El {
    let panel = col()
        .key("main")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .fill(ui.c.surface);
    if ui.narrow {
        return panel;
    }
    let left = if beside_sidebar { 0.0 } else { space::S2 };
    panel
        .mb(space::S2)
        .mr(space::S2)
        .ml(left)
        .radius(radius::CARD)
        .border(1.0, ui.c.line)
        .clip_rounded(radius::CARD)
}

/// All of the panel, for a session that has it to itself.
pub fn whole_panel() -> El {
    col().w_full().grow(1.0).min_h(0.0)
}

/// Several `pane`s in place of the main panel: two side by side, more in two lines.
pub fn split_panel(ui: &Ui, beside_sidebar: bool, panes: Vec<El>) -> El {
    let columns = if panes.len() > 2 { 2 } else { panes.len() };
    let line = || {
        row()
            .w_full()
            .grow(1.0)
            .flex_basis(0.0)
            .min_h(0.0)
            .gap(space::S2)
    };
    let mut lines = vec![line()];
    for (i, pane) in panes.into_iter().enumerate() {
        if i > 0 && i % columns == 0 {
            lines.push(line());
        }
        let last = lines.pop().unwrap_or_else(line);
        lines.push(last.child(pane));
    }
    let left = if beside_sidebar { 0.0 } else { space::S2 };
    col()
        .key("main")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .mb(space::S2)
        .mr(space::S2)
        .ml(left)
        .gap(ui.pick(space::S2, space::S1))
        .children(lines)
}

/// One of the sessions side by side; `focused` when it has the keyboard.
pub fn pane(ui: &Ui, focused: bool) -> El {
    let edge = if focused { ui.c.quiet } else { ui.c.line };
    col()
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(0.0)
        .h_full()
        .fill(ui.c.surface)
        .radius(radius::CARD)
        .border(1.0, edge)
        .clip_rounded(radius::CARD)
}

/// The strip along the top of the main panel.
pub fn header_bar(ui: &Ui) -> El {
    row()
        .w_full()
        .h(ui.pick(48.0, 56.0))
        .pl(ui.pick(space::S4, space::S1))
        .pr(space::S3)
        .gap(space::S2)
        .center_y()
}

/// A project's name and the session's title: "lumen / Fix the reconnect".
pub fn title(ui: &Ui, project: &str, name: &str) -> El {
    let mut line = row().grow(1.0).min_w(0.0).gap(space::S2).center_y();
    if !ui.narrow && !project.is_empty() {
        let crumb = format!("{project} /");
        line = line.child(text(crumb).font(ui.body()).color(ui.c.quiet));
    }
    line.child(
        text(name)
            .font(ui.body_strong())
            .color(ui.c.text)
            .grow(1.0)
            .truncate_fade(),
    )
}

/// A `title` with a line about it below.
pub fn title_with(title: El, about: El) -> El {
    let title = row().w_full().child(title);
    let about = row().w_full().child(about);
    col().grow(1.0).min_w(0.0).child(title).child(about)
}

/// The folder a session works in and its branch, if it has one.
pub fn path_line(ui: &Ui, path: &str, branch: &str) -> El {
    let part = |i: &'static rune::Icon, words: &str| {
        let words = text(words).font(ui.small()).color(ui.c.quiet);
        row()
            .min_w(0.0)
            .shrink()
            .gap(space::S1)
            .center_y()
            .child(small_icon(i, ui.c.faint))
            .child(if ui.narrow {
                words.min_w(0.0).shrink().truncate_middle()
            } else {
                words.min_w(0.0).shrink().truncate()
            })
    };
    let branch = (!branch.is_empty()).then(|| part(&BRANCH, branch));
    row()
        .min_w(0.0)
        .shrink()
        .gap(space::S3)
        .center_y()
        .child(part(&FOLDER, path))
        .children(branch)
}

/// Makes a `path_line` something to press, or with a finger all of the `title_with` it is in.
pub fn path_button(ui: &Ui, line: El, label: &str) -> El {
    let line = if ui.narrow {
        line.h(44.0).justify_center()
    } else {
        line
    };
    line.px(space::S1)
        .ml(-space::S1)
        .radius(radius::SMALL)
        .hover_fill(ui.c.raised)
        .role("button")
        .label(label)
        .help(label)
}

/// A column that scrolls when its content doesn't fit.
fn scroller(key: &'static str) -> El {
    col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
}

pub(super) fn hairline(ui: &Ui) -> El {
    el().w_full().h(1.0).fill(ui.c.line)
}

/// Buttons in the middle, under a `note` say.
pub fn button_row(buttons: impl IntoIterator<Item = El>) -> El {
    row()
        .key("buttons")
        .w_full()
        .pt(space::S2)
        .gap(space::S2)
        .justify_center()
        .children(buttons)
}

/// A list under a small heading, with something at the heading's end.
pub fn listing(ui: &Ui, heading: &str, end: El, rows: impl IntoIterator<Item = El>) -> El {
    col()
        .w_full()
        .gap(space::S1)
        .child(
            row()
                .w_full()
                .gap(space::S3)
                .center_y()
                .justify_between()
                .child(text(heading).font(ui.small_strong()).color(ui.c.quiet))
                .child(end),
        )
        .children(rows)
}

/// A heading and a line under it, in the middle of an empty panel.
pub fn note(ui: &Ui, heading: &str, detail: &str) -> El {
    col()
        .key("note")
        .w_full()
        .grow(1.0)
        .center()
        .gap(space::S2)
        .px(space::S5)
        .child(text(heading).font(ui.heading()).color(ui.c.text))
        .child(text(detail).font(ui.body()).color(ui.c.quiet))
}

/// Places something over the bottom of what it is in, in the middle.
pub fn floating(what: El) -> El {
    row()
        .pin(Some(0.0), None, Some(0.0), Some(space::S4))
        .justify_center()
        .child(what)
}

/// A passing word at the bottom of the window; `error` when something went wrong.
pub fn toast(ui: &Ui, words: &str, error: bool) -> El {
    let (edge, ink) = match error {
        true => (ui.c.del, ui.c.del),
        false => (ui.c.line, ui.c.text),
    };
    let card = text(words)
        .role("status")
        .px(space::S4)
        .py(space::S3)
        .max_w(COLUMN_W)
        .shrink()
        .radius(radius::CARD)
        .fill(ui.c.raised)
        .border(1.0, edge)
        .shadow(2.0, 8.0, ui.c.shadow)
        .font(ui.body())
        .wrap_anywhere()
        .color(ink);
    floating(card)
        .px(space::S4)
        .pb(ui.clear[2])
        .key("toast")
        .inert()
}
