//! A terminal session: claude's own interface.

use rune::{El, Tx};

use crate::app::{App, TERMINAL};
use crate::components::{button, floating, jump_button, note, terminal_note, terminal_screen};
use crate::style::Ui;

pub fn view(app: &App, ui: &Ui) -> Vec<El> {
    let Some(t) = app.terminal() else {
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
            app.terminals.focused && t.running,
            &t.composing,
        )
    });
    let screen = screen
        .key(TERMINAL)
        .label("Terminal")
        .focusable(true)
        .focus_on_press()
        .no_focus_ring()
        .on_layout_tx(|a: &mut App, [_, _, w, h], _: &mut Tx| a.place_terminal(w, h))
        .on_focus_change(|a: &mut App, focused, _| a.terminals.focused = focused)
        .on_key(App::terminal_key)
        .on_drag(App::terminal_drag)
        .on_wheel(App::terminal_wheel);
    let jump = t.emulator().scrolled_back().then(|| {
        let jump = jump_button(ui)
            .key("jump")
            .on_press(|a: &mut App| a.terminal_to_bottom());
        floating(jump)
    });
    std::iter::once(screen.children(jump))
        .chain(state(app, ui))
        .collect()
}

/// Why nothing happens in the terminal, if nothing does.
fn state(app: &App, ui: &Ui) -> Option<El> {
    let t = app.terminal()?;
    if let Some(trouble) = &t.trouble {
        return Some(terminal_note(ui, trouble, Some(start(ui))));
    }
    if !t.running {
        return Some(terminal_note(ui, "Claude isn't running", Some(start(ui))));
    }
    // Without a word of its own size, claude isn't asked to draw again.
    let waiting = !app.can_write() && !t.any_output;
    waiting.then(|| {
        let words = "Read only: this shows what claude writes from now on";
        terminal_note(ui, words, None)
    })
}

fn start(ui: &Ui) -> El {
    button(ui, "Start", true)
        .key("start-terminal")
        .on_press(|a: &mut App, tx: &mut Tx| {
            a.start_terminal();
            tx.focus(TERMINAL, false);
        })
}
