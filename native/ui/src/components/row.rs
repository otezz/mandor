use rune::{El, Icon, col, el, row, text};

use super::icons::{CHEVRON_DOWN, CHEVRON_RIGHT, CLIP, PEN, small_icon};
use super::layout::hairline;
use super::status::{muted_mark, pin_mark, state_mark, stopped_mark, tasks_mark, tile, yolo_mark};
use crate::sessions::{Edge, GroupRow, PlaceRow, RowState, SessionRow};
use crate::style::{Ui, radius, space};

/// The pieces of a header line.
struct RowParts<'a> {
    title: &'a str,
    lead: Option<El>,
    end: Option<El>,
}

/// A session: its title, then the one thing worth saying about it. `pr` is its `pr_mark`.
pub fn session_row(ui: &Ui, s: &SessionRow, pr: Option<El>) -> El {
    // On a narrow screen the list is all there is, so no row is "the open one".
    let open = s.current && !ui.narrow;
    let asleep = matches!(s.state, RowState::Asleep | RowState::Exited);
    let color = match s.state {
        RowState::Asks | RowState::Unseen => ui.c.text,
        _ if open => ui.c.text,
        _ if asleep => ui.c.asleep(),
        _ => ui.c.quiet,
    };
    let mut font = match s.state {
        RowState::Asks | RowState::Unseen => ui.body_strong(),
        _ => ui.body(),
    };
    font.italic = asleep;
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
    line = if open {
        line.fill(ui.c.selected)
    } else {
        line.hover_fill(ui.c.raised.alpha(0.6))
    };
    if !s.grouped {
        line = line.child(tile(ui, s.tile));
    }
    // `row_actions` take their place.
    let marks = row()
        .gap(ui.pick(space::S2, 10.0))
        .center_y()
        .group_opacity(1.0, 0.0)
        .children(pr)
        .children(s.yolo.then(|| yolo_mark(ui)))
        .children(s.muted.then(|| muted_mark(ui)))
        .children((s.tasks > 0).then(|| tasks_mark(ui, s.tasks)))
        .children(s.pinned.then(|| pin_mark(ui)))
        .child(match &s.stopped {
            Some((words, why)) => stopped_mark(ui, words, why),
            None => state_mark(ui, s.state, &s.age),
        });
    line.child(
        text(s.title.as_str())
            .font(font)
            .color(color)
            .grow(1.0)
            .truncate_fade(),
    )
    .child(marks)
}

/// Puts what can be done to a row on its end while the pointer is over it.
pub fn row_actions(ui: &Ui, line: El, buttons: impl IntoIterator<Item = El>) -> El {
    let buttons = row()
        .pin(None, None, Some(2.0), Some(2.0))
        .radius(radius::SMALL)
        .fill(ui.c.raised)
        .center_y()
        .group_opacity(0.0, 1.0)
        .children(buttons);
    line.hover_group().child(buttons)
}

/// The row whose menu is open, drawn with `Ui::on_control` if it is a session's.
pub fn chosen_row(ui: &Ui, row: El) -> El {
    row.fill(ui.c.control).expanded(true)
}

/// A mark of the row that stays in sight among its `row_actions`.
pub fn kept_mark(mark: El) -> El {
    mark.px(space::S2)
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
        .h(ui.pick(28.0, 36.0))
        .mt(ui.pick(6.0, space::S1))
        .px(space::S2)
        .gap(space::S2)
        .center_y()
        .radius(radius::SMALL);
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

/// What stands at the end of a header: whether something hidden under it asks, and how many
/// sessions there are.
fn header_end(ui: &Ui, collapsed: bool, asks: bool, n: usize) -> El {
    let asks = (collapsed && asks).then(|| state_mark(ui, RowState::Asks, ""));
    row()
        .gap(space::S2)
        .center_y()
        .children(asks)
        .child(count(ui, n))
        .children(collapsed.then(|| small_icon(&CHEVRON_RIGHT, ui.c.faint)))
}

/// A group's name, which folds its sessions away.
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
    let parts = RowParts {
        title: &g.name,
        lead: Some(lead),
        end: Some(header_end(ui, g.collapsed, g.asks, g.count)),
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

/// A machine or profile, under a hairline unless it is the first, and how it is doing. Folds like a group.
pub fn place_header(ui: &Ui, i: &'static Icon, p: &PlaceRow) -> El {
    let note = text(p.heading.note.as_str())
        .font(ui.small())
        .color(ui.c.faint);
    let end = row()
        .gap(space::S2)
        .center_y()
        .child(note)
        .child(header_end(ui, p.collapsed, p.asks, p.count));
    let parts = RowParts {
        title: &p.heading.name,
        lead: Some(small_icon(i, ui.c.quiet)),
        end: Some(end),
    };
    col()
        .w_full()
        .mt(if p.first { 0.0 } else { space::S3 })
        .role("button")
        .label(p.heading.name.as_str())
        .expanded(!p.collapsed)
        .children((!p.first).then(|| hairline(ui)))
        .child(header(ui, parts))
}

/// What another app shares, over the sessions that can get it.
pub fn shared_line(ui: &Ui, only_text: bool, what: &str) -> El {
    let icon = if only_text { &PEN } else { &CLIP };
    let what = text(what).font(ui.body()).color(ui.c.quiet);
    row()
        .key("shared")
        .w_full()
        .px(space::S2)
        .pb(space::S2)
        .gap(space::S2)
        .center_y()
        .role("status")
        .child(small_icon(icon, ui.c.quiet))
        .child(what.grow(1.0).truncate_fade())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{Place, SessionRef, Tile};
    use crate::style::contrast;
    use crate::theme::{DEFAULT_THEME, builtin};
    use rune::Color;

    const STATES: [RowState; 6] = [
        RowState::Asks,
        RowState::Unseen,
        RowState::Working,
        RowState::Idle,
        RowState::Asleep,
        RowState::Exited,
    ];

    fn color_of(el: &El, words: &str) -> Option<Color> {
        let own = el.text.as_ref().filter(|t| &*t.content == words);
        own.map(|t| t.color)
            .or_else(|| el.children.iter().find_map(|child| color_of(child, words)))
    }

    fn name_color(ui: &Ui, state: RowState, current: bool) -> Color {
        let s = SessionRow {
            at: SessionRef {
                place: Place::default(),
                id: "a".into(),
            },
            title: "Its name".into(),
            state,
            age: "7h".into(),
            stopped: None,
            tile: Tile {
                letter: 'L',
                color: 0,
            },
            pinned: false,
            tasks: 0,
            live: true,
            muted: false,
            yolo: false,
            pr: None,
            cwd: String::new(),
            grouped: true,
            current,
        };
        color_of(&session_row(ui, &s, None), "Its name").unwrap()
    }

    #[test]
    fn only_names_with_something_for_the_user_are_bright() {
        for width in [393.0, 1240.0] {
            let ui = Ui::new(&builtin()[DEFAULT_THEME], width);
            let (text, quiet, asleep) = (ui.c.text, ui.c.quiet, ui.c.asleep());
            let want = [text, text, quiet, quiet, asleep, asleep];
            for (state, want) in STATES.into_iter().zip(want) {
                assert_eq!(name_color(&ui, state, false), want, "{state:?} {width}");
                let open = if ui.narrow { want } else { text };
                assert_eq!(name_color(&ui, state, true), open, "open {state:?} {width}");
            }
        }
    }

    #[test]
    fn names_of_running_sessions_read_on_every_background() {
        for (id, theme) in &builtin() {
            let ui = Ui::new(theme, 1240.0);
            let c = ui.c;
            let pointed = c.canvas.mix(c.raised, 0.6);
            for on in [c.canvas, c.surface, c.selected, pointed] {
                let found = contrast(name_color(&ui, RowState::Idle, false), on);
                assert!(found >= 4.5, "{id}: {found}");
            }
            let found = contrast(
                name_color(&ui.on_control(), RowState::Idle, false),
                c.control,
            );
            assert!(found >= 4.5, "{id}, its menu open: {found}");
        }
    }
}
