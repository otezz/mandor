//! A chat session: the conversation, and the message box under it.

mod aside;
mod composer;
mod entry;
mod find;
mod servers;

pub use aside::aside_dialog;
pub use composer::{open_menu, suggestions};
pub(crate) use find::hits;
pub use servers::servers_dialog;

use std::borrow::Cow;
use std::sync::Arc;

use find::Marks;

use rune::{El, Tx};

use crate::app::{App, Menu, transcript_key};
use crate::chat::{Kind, Queued};
use crate::components::{
    CodeActions, Seek, button, button_row, live_line, note, nothing, picture_viewer, prose,
    reading_page, tasks_button, transcript, transcript_row, usage,
};
use crate::conversation::{Conversation, Load, Sending};
use crate::sessions::SessionRef;
use crate::style::Ui;
use crate::when::span_text;

/// `current` when the session has the keyboard.
pub fn view(app: &App, ui: &Ui, at: &SessionRef, current: bool) -> Vec<El> {
    let find = app.find.as_ref().filter(|_| current);
    let bar = find.map(|f| find::bar(ui, f));
    let shown = app.conversation_of(at);
    let plan = shown.and_then(|c| shown_plan(app, c, current));
    let body = match plan {
        Some((id, plan)) => plan_page(app, ui, id, plan),
        None => body(app, ui, at),
    };
    let rest = [body, composer::view(app, ui, at, current)];
    bar.into_iter().chain(rest).collect()
}

/// The plan that has the conversation's place, by its request. What is looked for is in the
/// conversation, so that comes back then.
fn shown_plan<'a>(
    app: &App,
    c: &'a Conversation,
    current: bool,
) -> Option<(&'a str, &'a Arc<str>)> {
    let finds = current && app.find.is_some();
    let (id, plan, shown) = c.plan()?;
    (shown && !finds).then_some((id, plan))
}

fn plan_page(app: &App, ui: &Ui, id: &str, plan: &Arc<str>) -> El {
    let words = prose(
        ui,
        plan,
        false,
        Seek::default(),
        |_| None,
        App::view_picture,
        CodeActions::copy(App::copy),
        app.links(),
    );
    reading_page(ui, format!("plan-{id}"), words)
        .on_selection_change(App::selection_changed)
        .selection_drag_image(App::selection_picture)
}

/// What the header says about the session, at its end.
pub fn header(app: &App, ui: &Ui) -> Vec<El> {
    let Some(c) = app.conversation() else {
        return Vec::new();
    };
    let info = &c.model.info;
    // The title needs the room; a press tells the rest.
    let tokens = info.tokens.filter(|_| !ui.narrow);
    let tokens = tokens.map_or(String::new(), short_count);
    let used = usage(ui, info.context, &tokens)
        .key(Menu::Usage.key())
        .on_press(App::open_usage);
    let listed = app.menu == Some(Menu::Tasks);
    let tasks = (listed || !info.tasks.is_empty()).then(|| {
        tasks_button(ui, info.tasks.len())
            .key(Menu::Tasks.key())
            .expanded(listed)
            .on_press(|a: &mut App| a.menu = Some(Menu::Tasks))
    });
    tasks.into_iter().chain([used]).collect()
}

/// 64600 as "64.6K".
fn short_count(n: u64) -> String {
    let short = |value: f64, unit: &str| {
        let digits = usize::from(value < 100.0);
        format!("{value:.digits$}{unit}")
    };
    match n as f64 {
        n if n >= 999_500.0 => short(n / 1e6, "M"),
        n if n >= 1e3 => short(n / 1e3, "K"),
        n => n.to_string(),
    }
}

pub fn viewer(app: &App, ui: &Ui) -> Option<El> {
    Some(picture_viewer(
        ui,
        app.viewed()?.pixels(),
        App::close_picture,
    ))
}

fn body(app: &App, ui: &Ui, at: &SessionRef) -> El {
    let Some(c) = app.conversation_of(at) else {
        return note(ui, "", "");
    };
    let empty = c.is_empty();
    match &c.load {
        Load::Failed(why) => {
            let at = at.clone();
            let again = button(ui, "Try again", true)
                .key("read-again")
                .on_press(move |a: &mut App| a.read_again(&at));
            return note(ui, "This conversation can't be read", why).child(button_row([again]));
        }
        Load::Asked | Load::Reading if empty => return note(ui, "", "Opening"),
        Load::Ready if empty => {
            let at = at.clone();
            return note(ui, "Nothing here yet", "Say what Claude should do.").on_background_press(
                move |a: &mut App, tx: &mut Tx| {
                    a.focus_pane(&at);
                    a.focus_main(tx);
                },
            );
        }
        _ => {}
    }
    // Entries, then what claude is doing, then what waits for it, then what is on its way.
    let rows = c.model.entries.len() + 1 + waiting(c).count() + c.sending.len();
    let ui = *ui;
    let own = || at.clone();
    let (seen_at, key_at, row_at, end_at) = (own(), own(), own(), own());
    let seen = move |a: &mut App, first| {
        if let Some(c) = a.conversation_of_mut(&seen_at) {
            c.first_row = first;
        }
    };
    let key = for_rows(move |app, i| row_key(app, &key_at, i));
    let build = move |app: &App, i| row(app, &ui, &row_at, i);
    transcript(&ui, transcript_key(at), rows, seen, key, build)
        .on_selection_change(App::selection_changed)
        .selection_drag_image(App::selection_picture)
        .on_at_bottom(move |a: &mut App, at_bottom| a.set_at_bottom(&end_at, at_bottom))
}

/// Has the closure take a key from any `App` it is given.
fn for_rows<F: for<'a> Fn(&'a App, usize) -> Cow<'a, str>>(key: F) -> F {
    key
}

fn row_key<'a>(app: &'a App, at: &SessionRef, i: usize) -> Cow<'a, str> {
    let Some(c) = app.conversation_of(at) else {
        return "".into();
    };
    let entries = &c.model.entries;
    match i.checked_sub(entries.len()) {
        None => format!("entry-{}", entries[i].id).into(),
        Some(0) => "now".into(),
        Some(n) => match waiting(c).nth(n - 1) {
            Some((q, true)) => format!("unsent-{}", q.id).into(),
            Some((q, false)) => format!("queued-{}", q.id).into(),
            None => format!("sending-{}", sending(c, n).map_or(0, |s| s.id)).into(),
        },
    }
}

fn row(app: &App, ui: &Ui, at: &SessionRef, i: usize) -> El {
    let Some(c) = app.conversation_of(at) else {
        return nothing();
    };
    let entries = &c.model.entries;
    match i.checked_sub(entries.len()) {
        None => {
            let e = &entries[i];
            let ends_turn = match entries.get(i + 1).map(|e| &e.kind) {
                None => !c.model.busy,
                Some(next) => matches!(next, Kind::User { .. } | Kind::Peer { .. }),
            };
            entry::view(app, ui, c, e, &Marks::of(app, at, e.id), ends_turn)
        }
        Some(0) => now(app, ui, c),
        Some(n) => match waiting(c).nth(n - 1) {
            Some((q, true)) => entry::unsent(app, ui, c, q),
            Some((q, false)) => entry::queued(app, ui, c, q),
            None => sending(c, n).map_or_else(nothing, |s| entry::sending(app, ui, c, s)),
        },
    }
}

/// The messages that claude doesn't have, and whether it is because they were never sent.
fn waiting(c: &Conversation) -> impl Iterator<Item = (&Queued, bool)> {
    let unsent = c.model.unsent.iter().map(|q| (q, true));
    unsent.chain(c.model.queued.iter().map(|q| (q, false)))
}

/// The message on its way that is in the `n`th row after the entries.
fn sending(c: &Conversation, n: usize) -> Option<&Sending> {
    c.sending.get((n - 1).checked_sub(waiting(c).count())?)
}

/// What claude is doing, and for how long.
fn now(app: &App, ui: &Ui, c: &Conversation) -> El {
    if !c.model.busy {
        return nothing();
    }
    let doing = c.model.activity();
    let secs = c.model.busy_secs(app.now_ms()).filter(|n| *n > 0);
    let line = match secs.filter(|_| c.model.asks.is_empty()) {
        Some(secs) => format!("{doing} \u{b7} {}", span_text(secs)),
        None => doing,
    };
    transcript_row(ui, live_line(ui, &line))
}

#[cfg(test)]
mod tests {
    use super::short_count;

    #[test]
    fn counts_are_short() {
        let all = [999, 1_000, 64_600, 114_000, 999_600, 1_250_000].map(short_count);
        assert_eq!(all, ["999", "1.0K", "64.6K", "114K", "1.0M", "1.2M"]);
    }
}
