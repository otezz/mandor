use rune::{Color, Cycle, El, col, el, row, text};

use super::icons::{BELL, BELL_OFF, BOLT, MOON, PIN, PULSE, small_icon};
use crate::limits::Level;
use crate::sessions::{RowState, Tile};
use crate::style::{Ui, radius, space};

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
        RowState::Idle => text(age).font(ui.small()).color(ui.c.faint),
        RowState::Asleep => row()
            .gap(space::S1)
            .center_y()
            .label("Not running")
            .child(small_icon(&MOON, ui.c.faint))
            .child(text(age).font(ui.small()).color(ui.c.faint)),
        RowState::Exited => text("Exited").font(ui.small()).color(ui.c.faint),
    }
}

/// In place of its state, for a session that something stopped before it was done.
pub fn stopped_mark(ui: &Ui, words: &str, why: &str) -> El {
    let line = text(words).font(ui.small()).color(ui.c.quiet);
    line.help(why)
}

/// Little left is a warning, hardly anything left more than that.
pub fn level_color(ui: &Ui, level: Level, fine: Color) -> Color {
    match level {
        Level::Fine => fine,
        Level::High => ui.c.warns,
        Level::Nearly => ui.c.needs,
    }
}

/// Over every page of a phone: how much of the usage limits is used. `whose` says of which
/// account.
pub fn limits_line(ui: &Ui, limits: impl IntoIterator<Item = (String, Level)>, whose: &str) -> El {
    let word = |words: &str, color| text(words).font(ui.small()).color(color);
    let limits = limits
        .into_iter()
        .map(|(words, level)| word(&words, level_color(ui, level, ui.c.quiet)));
    let whose = (!whose.is_empty()).then(|| word(whose, ui.c.faint).min_w(0.0).truncate());
    row()
        .w_full()
        .h(24.0)
        .px(space::S4)
        .gap(space::S4)
        .center_y()
        .role("button")
        .label("Usage limits")
        .children(limits)
        .children(whose)
}

/// How many sessions want a look, where there is no room for more; a press lists them.
pub fn attention_bell(ui: &Ui, n: usize, asks: bool, words: &str) -> El {
    let color = if asks { ui.c.needs } else { ui.c.done };
    row()
        .h(ui.pick(28.0, 40.0))
        .px(space::S2)
        .gap(space::S1)
        .center_y()
        .radius(radius::SMALL)
        .hover_fill(ui.c.raised)
        .role("button")
        .label(words)
        .help(words)
        .child(small_icon(&BELL, color))
        .child(text(n.to_string()).font(ui.small_strong()).color(color))
}

/// The same in the sidebar's footer, in words.
pub fn attention_line(ui: &Ui, asks: bool, words: &str) -> El {
    let color = if asks { ui.c.needs } else { ui.c.text };
    row()
        .h(ui.pick(28.0, 40.0))
        .px(space::S2)
        .ml(-space::S2)
        .center_y()
        .radius(radius::SMALL)
        .hover_fill(ui.c.raised)
        .role("button")
        .label(words)
        .child(text(words).font(ui.small_strong()).color(color).truncate())
}

fn mark(key: &'static str, icon: &'static rune::Icon, words: &str, color: rune::Color) -> El {
    let mark = row().key(key).label(words).help(words);
    mark.child(small_icon(icon, color))
}

/// On the row of a session that works without asking for permission.
pub fn yolo_mark(ui: &Ui) -> El {
    mark("yolo", &BOLT, "Skips permission requests", ui.c.needs)
}

pub fn muted_mark(ui: &Ui) -> El {
    mark("muted", &BELL_OFF, "Muted", ui.c.faint)
}

/// The number of the pull request claude opened; a press shows it.
pub fn pr_mark(ui: &Ui, number: u64) -> El {
    let words = format!("Open pull request #{number}");
    let number = text(format!("#{number}")).font(ui.small());
    row()
        .role("button")
        .label(words.as_str())
        .help(words.as_str())
        .hover_group()
        .child(number.color(ui.c.quiet).group_color(ui.c.text))
}

/// On the row of a session that Mandor doesn't suspend for idling.
pub fn pin_mark(ui: &Ui) -> El {
    mark("pin", &PIN, "Pinned", ui.c.quiet)
}

/// On the row of a session with something running in the background.
pub fn tasks_mark(ui: &Ui, n: usize) -> El {
    let words = task_words(n);
    let mark = row()
        .key("tasks-mark")
        .gap(2.0)
        .center_y()
        .label(words.as_str())
        .help(words.as_str())
        .child(small_icon(&PULSE, ui.c.done));
    if n < 2 {
        return mark;
    }
    mark.child(text(n.to_string()).font(ui.small()).color(ui.c.done))
}

fn task_words(n: usize) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{n} background task{s}")
}

/// The same in a session's header, where a press lists them.
pub fn tasks_button(ui: &Ui, n: usize) -> El {
    let words = task_words(n);
    let line = row()
        .h(ui.pick(28.0, 44.0))
        .px(space::S2)
        .gap(6.0)
        .center_y()
        .radius(radius::SMALL)
        .hover_fill(ui.c.control)
        .role("button")
        .label(words.as_str())
        .child(small_icon(&PULSE, ui.c.done));
    let shown = if ui.narrow { n.to_string() } else { words };
    line.child(text(shown).font(ui.small()).color(ui.c.quiet))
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
pub fn usage(ui: &Ui, used: Option<f64>, tokens: &str) -> El {
    let word = |words: &str| text(words).font(ui.small()).color(ui.c.quiet);
    let said = match used {
        Some(used) => format!("{used:.0}% of the context used"),
        None => "Usage".into(),
    };
    let mut line = row()
        .h(ui.pick(28.0, 44.0))
        .px(space::S2)
        .gap(6.0)
        .center_y()
        .radius(radius::SMALL)
        .hover_fill(ui.c.control)
        .role("button")
        .label(said.as_str())
        .help(said.as_str())
        .child(usage_ring(ui, used.unwrap_or(0.0)));
    if !tokens.is_empty() {
        line = line.child(word(tokens));
    }
    line
}

/// Something's name and what there is to say about it.
pub fn fact(ui: &Ui, name: &str, words: &str) -> El {
    row()
        .w_full()
        .gap(space::S4)
        .center_y()
        .child(text(name).font(ui.body()).color(ui.c.text).grow(1.0))
        .child(text(words).font(ui.small()).color(ui.c.quiet))
}

/// A `fact` with how much of it is used, of 100. It stands out when little is left.
pub fn meter(ui: &Ui, name: &str, words: &str, used: f64) -> El {
    let share = (used / 100.0).clamp(0.0, 1.0) as f32;
    let color = level_color(ui, Level::of(used), ui.c.text);
    let bar = el().h(4.0).w_frac(share).radius(2.0).fill(color);
    let track = row().w_full().h(4.0).radius(2.0).fill(ui.c.control);
    col()
        .w_full()
        .pb(space::S3)
        .gap(6.0)
        .child(fact(ui, name, words))
        .child(track.child(bar))
}

/// An MCP server: where it is set up, how it does, and what can be done.
pub fn server_row(
    ui: &Ui,
    name: &str,
    scope: &str,
    detail: &str,
    bad: bool,
    actions: impl IntoIterator<Item = El>,
) -> El {
    let small = |words: &str, color| text(words).font(ui.small()).color(color);
    let title = text(name).font(ui.body()).color(ui.c.text).truncate();
    let mut words = col().grow(1.0).min_w(0.0).child(
        row()
            .gap(space::S2)
            .center_y()
            .child(title)
            .child(small(scope, ui.c.faint)),
    );
    if !detail.is_empty() {
        let color = if bad { ui.c.del } else { ui.c.quiet };
        words = words.child(small(detail, color).w_full().wrap());
    }
    row()
        .w_full()
        .min_h(ui.pick(32.0, 44.0))
        .px(space::S2)
        .py(space::S1)
        .gap(space::S3)
        .center_y()
        .child(words)
        .children(actions)
}
