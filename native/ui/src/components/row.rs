use rune::{El, Icon, col, el, row, text};

use super::icons::{CHEVRON_DOWN, CHEVRON_RIGHT, small_icon};
use super::layout::hairline;
use super::status::{pin_mark, state_mark, tasks_mark, tile};
use crate::sessions::{Edge, GroupRow, RowState, SessionRow};
use crate::style::{Ui, radius, space};

/// The pieces of a header line.
struct RowParts<'a> {
    title: &'a str,
    lead: Option<El>,
    end: Option<El>,
}

/// A session: its title, then the one thing worth saying about it.
pub fn session_row(ui: &Ui, s: &SessionRow) -> El {
    let color = match s.state {
        _ if s.current => ui.c.text,
        RowState::Asks | RowState::Unseen => ui.c.text,
        RowState::Working | RowState::Idle => ui.c.quiet,
        RowState::Asleep => ui.c.faint,
    };
    let indent = if s.grouped {
        ui.pick(34.0, 36.0)
    } else {
        space::S2
    };
    let mut line = row()
        .w_full()
        .h(ui.pick(28.0, 46.0))
        .mb(2.0)
        .pl(indent)
        .pr(space::S2)
        .gap(ui.pick(space::S2, 10.0))
        .center_y()
        .radius(radius::SMALL)
        .role("button")
        .label(s.title.as_str());
    // On a narrow screen the list is all there is, so no row is "the open one".
    line = if s.current && !ui.narrow {
        line.fill(ui.c.selected)
    } else {
        line.hover_fill(ui.c.raised.alpha(0.6))
    };
    if !s.grouped {
        line = line.child(tile(ui, s.tile));
    }
    line.child(
        text(s.title.as_str())
            .font(ui.body())
            .color(color)
            .grow(1.0)
            .truncate_fade(),
    )
    .children((s.tasks > 0).then(|| tasks_mark(ui, s.tasks)))
    .children(s.pinned.then(|| pin_mark(ui)))
    .child(state_mark(ui, s.state, &s.age))
}

/// Shows on a row where something dragged over it would land.
pub fn landing_mark(ui: &Ui, row: El, edge: Edge) -> El {
    let line = el().h(2.0).radius(1.0).fill(ui.c.done);
    let (left, right) = (Some(space::S2), Some(space::S2));
    match edge {
        Edge::Above => row.child(line.pin(left, Some(-2.0), right, None)),
        Edge::Below => row.child(line.pin(left, None, right, Some(-2.0))),
        Edge::Inside => row.radius(radius::SMALL).fill(ui.c.selected),
    }
}

fn header(ui: &Ui, parts: RowParts) -> El {
    let mut line = row()
        .w_full()
        .pt(space::S3)
        .pb(space::S1)
        .px(space::S2)
        .gap(space::S2)
        .center_y();
    if let Some(lead) = parts.lead {
        line = line.child(lead);
    }
    line = line.child(
        text(parts.title)
            .font(ui.small_strong())
            .color(ui.c.quiet)
            .grow(1.0)
            .truncate_fade(),
    );
    match parts.end {
        Some(end) => line.child(end),
        None => line,
    }
}

fn count(ui: &Ui, n: usize) -> El {
    text(n.to_string()).font(ui.small()).color(ui.c.faint)
}

/// A group's name, which folds its sessions away. Folded, it says how many there are and
/// whether one of them asks.
pub fn group_header(ui: &Ui, g: &GroupRow) -> El {
    let chevron = if g.collapsed {
        &CHEVRON_RIGHT
    } else {
        &CHEVRON_DOWN
    };
    let lead = match g.tile {
        Some(t) => tile(ui, t),
        None => row()
            .size(18.0, 18.0)
            .center()
            .child(small_icon(chevron, ui.c.quiet)),
    };
    let end = g.collapsed.then(|| {
        let mut end = row().gap(space::S2).center_y();
        if g.asks {
            end = end.child(state_mark(ui, RowState::Asks, ""));
        }
        end.child(count(ui, g.count))
            .child(small_icon(chevron, ui.c.faint))
    });
    let parts = RowParts {
        title: &g.name,
        lead: Some(lead),
        end,
    };
    header(ui, parts)
        .role("button")
        .label(g.name.as_str())
        .expanded(!g.collapsed)
}

/// A plain heading over some rows, with how many there are.
pub fn label_header(ui: &Ui, name: &str, n: usize) -> El {
    header(
        ui,
        RowParts {
            title: name,
            lead: None,
            end: Some(count(ui, n)),
        },
    )
}

/// Another machine or profile, under a hairline, and how it is doing.
pub fn place_header(ui: &Ui, i: &'static Icon, name: &str, state: &str) -> El {
    let parts = RowParts {
        title: name,
        lead: Some(small_icon(i, ui.c.quiet)),
        end: Some(text(state).font(ui.small()).color(ui.c.faint)),
    };
    col()
        .w_full()
        .mt(space::S3)
        .child(hairline(ui))
        .child(header(ui, parts))
}

/// Says why there are no rows.
pub fn empty_line(ui: &Ui, why: &str) -> El {
    row()
        .w_full()
        .px(space::S2)
        .py(space::S3)
        .child(text(why).font(ui.body()).color(ui.c.faint))
}

/// An earlier session that can be resumed: its title and how long ago it was, then where it
/// worked and what it began with, as far as given.
pub fn earlier_row(ui: &Ui, title: &str, place: &str, about: &str, age: &str) -> El {
    let small = |words: &str, color| text(words).font(ui.small()).color(color);
    let head = row()
        .w_full()
        .gap(space::S3)
        .center_y()
        .child(
            text(title)
                .font(ui.body())
                .color(ui.c.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate_fade(),
        )
        .child(small(age, ui.c.faint));
    let more = [(place, ui.c.faint), (about, ui.c.quiet)];
    let more = more.into_iter().filter(|(words, _)| !words.is_empty());
    col()
        .w_full()
        .min_h(ui.pick(32.0, 46.0))
        .px(space::S2)
        .py(5.0)
        .justify_center()
        .radius(radius::SMALL)
        .hover_fill(ui.c.control)
        .role("button")
        .label(title)
        .child(head)
        .children(more.map(|(words, color)| small(words, color).w_full().truncate()))
}
