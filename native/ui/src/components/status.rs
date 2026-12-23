use rune::{Cycle, El, col, el, row, text};

use crate::sessions::{RowState, Tile};
use crate::style::{Ui, space};

/// A project's letter on its colour.
pub fn tile(ui: &Ui, t: Tile) -> El {
    let (fill, edge, ink) = ui.c.tile(t.color);
    row()
        .size(18.0, 18.0)
        .center()
        .radius(5.0)
        .fill(fill)
        .border(1.0, edge)
        .a11y_hidden()
        .child(text(t.letter.to_string()).font(ui.tile_letter()).color(ink))
}

/// Finished, and nobody has looked yet.
pub fn unseen_dot(ui: &Ui) -> El {
    el().size(7.0, 7.0)
        .mx(space::S1)
        // Rows are an even number of points high, so centring this puts it on a half point.
        .mt(1.0)
        .radius(3.5)
        .fill(ui.c.done)
        .role("image")
        .label("Finished")
}

// Steps rather than a smooth loop, which would redraw on every frame.
const TICK_PERIOD: f32 = 1.2;
const TICK_STOPS: &[(f32, f32)] = &[(0.0, 1.0), (0.33, 1.0), (0.331, 0.25), (1.0, 0.25)];

/// Three columns of dots lighting up in turn.
pub fn working_mark(ui: &Ui) -> El {
    let dots = (0..3).map(|c| {
        col()
            .gap(2.0)
            .cycle(Cycle {
                period: TICK_PERIOD,
                phase: c as f32 * 0.2 / TICK_PERIOD,
                stops: TICK_STOPS,
                still: 0.7,
                fps: 5.0,
            })
            .children((0..3).map(|_| el().size(3.0, 3.0).radius(1.0).fill(ui.c.quiet)))
    });
    row()
        .gap(2.0)
        .mx(1.0)
        .role("image")
        .label("Working")
        .children(dots)
}

/// The end of a session's row: its state, or its age when there is nothing to say.
pub fn state_mark(ui: &Ui, state: RowState, age: &str) -> El {
    match state {
        RowState::Asks => text("Needs you").font(ui.small_strong()).color(ui.c.needs),
        RowState::Unseen => unseen_dot(ui),
        RowState::Working => working_mark(ui),
        RowState::Idle | RowState::Asleep => text(age).font(ui.small()).color(ui.c.faint),
    }
}

/// How much of the context is used, as a ring filling up.
pub fn usage_ring(ui: &Ui, used: f64) -> El {
    let share = (used / 100.0).clamp(0.0, 1.0) as f32;
    let stops = [
        (0.0, ui.c.text),
        (share, ui.c.text),
        (share, ui.c.control),
        (1.0, ui.c.control),
    ];
    let hole = el().size(9.0, 9.0).radius(4.5).fill(ui.c.surface);
    row()
        .size(14.0, 14.0)
        .center()
        .radius(7.0)
        .conic_gradient([0.5, 0.5], 0.0, stops)
        .child(hole)
}

/// What a session has used so far, for its header.
pub fn usage(ui: &Ui, used: Option<f64>, tokens: &str, cost: &str) -> El {
    let word = |words: &str| text(words).font(ui.small()).color(ui.c.quiet);
    let mut line = row().gap(6.0).mr(space::S1).center_y();
    if let Some(used) = used {
        line = line
            .label(format!("{used:.0}% of the context used"))
            .help(format!("{used:.0}% of the context used"))
            .child(usage_ring(ui, used));
    }
    if !tokens.is_empty() {
        line = line.child(word(tokens));
    }
    if !cost.is_empty() && !ui.narrow {
        line = line.child(word(cost));
    }
    line
}
