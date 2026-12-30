//! A terminal session: claude's own interface.

use rune::{Drag, El, Key, KeyEvent, Mods, Phase, Tx, WheelEvent};

use crate::app::{App, TERMINAL};
use crate::components::icons::{DOWN, KEYBOARD, LEFT, RETURN, RIGHT, UP};
use crate::components::{
    Cap, button, extra_key, floating, jump_button, key_bar, note, terminal_note, terminal_screen,
};
use crate::sessions::SessionRef;
use crate::style::Ui;
use crate::terminal::Terminal;

/// How far a finger moves at most in a tap.
const TAP: f32 = 8.0;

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
        .no_focus_ring()
        .on_layout_tx(move |a: &mut App, [_, _, w, h], _: &mut Tx| a.place_terminal(&place, w, h))
        .on_focus_change(|a: &mut App, focused, _| a.terminals.focused = focused)
        .on_key(App::terminal_typed)
        .on_wheel(move |a: &mut App, w, _: &mut Tx| a.terminal_wheel(&wheel, w));
    let screen = match app.touch {
        true => fingers(screen, at),
        false => screen.focus_on_press().on_drag(App::terminal_drag),
    };
    let jump = t.emulator().scrolled_back().then(|| {
        let jump = jump_button(ui, &DOWN, "Jump to the latest")
            .key("jump")
            .on_press(|a: &mut App| a.terminal_to_bottom());
        floating(jump)
    });
    std::iter::once(screen.children(jump))
        .chain(state(app, ui, at, t))
        .chain(
            (app.touch && t.running && (app.can_write() || app.is_made_up()))
                .then(|| keys(app, ui, t)),
        )
        .collect()
}

/// A finger scrolls, and selects once it was held still. Only a tap opens the keyboard, which
/// takes half of the screen.
fn fingers(screen: El, at: &SessionRef) -> El {
    let at = at.clone();
    screen
        .preserve_focus_on_press(true)
        .on_drag(
            move |a: &mut App, d: &mut Drag, tx: &mut Tx| match d.phase {
                Phase::Down => d.data = d.y,
                Phase::Move => {
                    a.terminal_wheel(&at, WheelEvent::new(0.0, d.y - d.data).at(d.x, d.y));
                    d.data = d.y;
                }
                Phase::Up if d.cancelled() || d.dx.hypot(d.dy) > TAP => {}
                Phase::Up => {
                    for phase in [Phase::Down, Phase::Up] {
                        d.phase = phase;
                        a.terminal_drag(d, tx);
                    }
                    a.focus_main(tx);
                }
            },
        )
        .on_long_press_drag(|a: &mut App, d: &mut Drag, tx: &mut Tx| {
            // By whole words, and also when claude has the mouse.
            d.clicks = 2;
            d.press_mods = Mods::SHIFT;
            a.terminal_drag(d, tx);
        })
}

/// The keys that claude asks for and a phone's keyboard lacks.
fn keys(app: &App, ui: &Ui, t: &Terminal) -> El {
    let selected = t.emulator().selection_text().is_some();
    let command = |c| (Key::Command(c), Mods::CTRL);
    let copy = selected.then_some(("key-copy", Cap::Word("Copy"), command('c')));
    let interrupt = (!selected).then_some(("key-interrupt", Cap::Word("Ctrl+C"), command('c')));
    let keys = [
        ("key-escape", Cap::Word("Esc"), (Key::Escape, Mods::NONE)),
        ("key-up", Cap::Icon(&UP, "Up"), (Key::Up, Mods::NONE)),
        (
            "key-down",
            Cap::Icon(&DOWN, "Down"),
            (Key::Down, Mods::NONE),
        ),
        (
            "key-enter",
            Cap::Icon(&RETURN, "Enter"),
            (Key::Enter, Mods::NONE),
        ),
        (
            "key-left",
            Cap::Icon(&LEFT, "Left"),
            (Key::Left, Mods::NONE),
        ),
        (
            "key-right",
            Cap::Icon(&RIGHT, "Right"),
            (Key::Right, Mods::NONE),
        ),
        ("key-tab", Cap::Word("Tab"), (Key::Tab, Mods::NONE)),
        (
            "key-back-tab",
            Cap::Word("Shift+Tab"),
            (Key::Tab, Mods::SHIFT),
        ),
    ];
    let paste = ("key-paste", Cap::Word("Paste"), command('v'));
    let keys = keys.into_iter().chain(interrupt).chain([paste]);
    let made = |(name, cap, (key, mods)): (&'static str, Cap, (Key, Mods))| {
        extra_key(ui, cap)
            .key(name)
            .on_press(move |a: &mut App, tx: &mut Tx| {
                let key = key.clone();
                a.terminal_key(&KeyEvent { key, mods }, tx);
            })
    };
    let open = app.terminals.focused;
    let name = if open {
        "Hide the keyboard"
    } else {
        "Show the keyboard"
    };
    let keyboard = extra_key(ui, Cap::Icon(&KEYBOARD, name))
        .key("key-keyboard")
        .on_press(|a: &mut App, tx: &mut Tx| match a.terminals.focused {
            true => tx.blur(),
            false => a.focus_main(tx),
        });
    key_bar(
        ui,
        keys.map(made),
        copy.map(made).into_iter().chain([keyboard]),
    )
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
