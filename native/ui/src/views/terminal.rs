//! A terminal session: claude's own interface.

use rune::{El, Tx};

use crate::app::{App, TERMINAL};
use crate::components::{button, floating, jump_button, note, terminal_note, terminal_screen};
use crate::sessions::SessionRef;
use crate::style::Ui;
use crate::terminal::Terminal;

/// `current` when the session has the keyboard.
pub fn view(app: &App, ui: &Ui, at: &SessionRef, current: bool) -> Vec<El> {
    let Some(t) = app.terminal_of(at) else {
        return vec![note(ui, "", "")];
    };
    let colors = app.terminal_colors();
    let screen = t.draw(|d| {
        terminal_screen(
            ui,
            &colors,
            app.terminals.points,
            &d.frame,
            &mut d.rows,
            current && app.terminals.focused && t.running,
            &t.composing,
        )
    });
    let (place, wheel) = (at.clone(), at.clone());
    let screen = screen
        .key(TERMINAL)
        .label("Terminal")
        .focusable(true)
        .focus_on_press()
        .no_focus_ring()
        .on_layout_tx(move |a: &mut App, [_, _, w, h], _: &mut Tx| a.place_terminal(&place, w, h))
        .on_focus_change(|a: &mut App, focused, _| a.terminals.focused = focused)
        .on_key(App::terminal_key)
        .on_drag(App::terminal_drag)
        .on_wheel(move |a: &mut App, w, _: &mut Tx| a.terminal_wheel(&wheel, w));
    let jump = t.emulator().scrolled_back().then(|| {
        let jump = jump_button(ui)
            .key("jump")
            .on_press(|a: &mut App| a.terminal_to_bottom());
        floating(jump)
    });
    std::iter::once(screen.children(jump))
        .chain(state(app, ui, at, t))
        .collect()
}

/// Why nothing happens in the terminal, if nothing does.
fn state(app: &App, ui: &Ui, at: &SessionRef, t: &Terminal) -> Option<El> {
    if let Some(trouble) = &t.trouble {
        return Some(terminal_note(ui, trouble, Some(start(ui, at))));
    }
    if !t.running {
        return Some(terminal_note(
            ui,
            "Claude isn't running",
            Some(start(ui, at)),
        ));
    }
    // Without a word of its own size, claude isn't asked to draw again.
    let waiting = !app.can_write() && !t.any_output;
    waiting.then(|| {
        let words = "Read only: this shows what claude writes from now on";
        terminal_note(ui, words, None)
    })
}

fn start(ui: &Ui, at: &SessionRef) -> El {
    let at = at.clone();
    button(ui, "Start", true)
        .key("start-terminal")
        .on_press(move |a: &mut App, tx: &mut Tx| {
            a.start_terminal(&at);
            a.focus_main(tx);
        })
}
