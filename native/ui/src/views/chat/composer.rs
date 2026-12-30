//! The message box, with what claude asks docked on top.

use rune::{El, Key, KeyEvent, Tx};

use crate::app::{App, COMPOSER, Menu, pane_key, transcript_key};
use crate::chat::tools::Detail;
use crate::chat::{Ask, AskKind, Question};
use crate::components::icons::{CHEVRON_DOWN, CHEVRON_UP, CLIP, DOWN, PICTURE};
use crate::components::*;
use crate::conversation::{Conversation, Draft, Reply};
use crate::sessions::{CutOff, LimitStop, SessionRef};
use crate::style::Ui;
use crate::views::chat::servers::{limit_facts, servers_fact};
use crate::views::chat::shown_plan;
use crate::when::clock_text;

fn box_key(at: &SessionRef) -> String {
    format!("box-{}", at.id)
}

/// Without the keyboard it looks the same, but only what claude asks can be used at once:
/// a press on the rest first makes the session the `current` one.
pub fn view(app: &App, ui: &Ui, at: &SessionRef, current: bool) -> El {
    let Some(c) = app.conversation_of(at) else {
        return dock(ui);
    };
    let ask = c.model.asks.first();
    let nothing_written = Draft::default();
    let draft = match current {
        true => &app.chats.draft,
        false => app.chats.draft_of(at).unwrap_or(&nothing_written),
    };
    let focused = current && draft.text.focused;
    let what = match ask {
        Some(_) => BoxFor::Answer,
        None if draft.shell_command().is_some() => BoxFor::Shell,
        None => BoxFor::Message,
    };
    let mut inside = message_box(ui, box_key(at), focused, what);
    if let Some(ask) = ask {
        inside = inside
            .child(asked(app, ui, c, ask, current))
            .child(divider(ui));
    }
    let session = app.session(at).map(|(_, s)| s);
    if let Some(s) = session.filter(|_| ask.is_none() && !c.model.busy) {
        let stopped = match (s.cut_off, s.limit_stop) {
            (Some(cut_off), _) => Some(was_cut_off(ui, at, cut_off)),
            (None, limit) => limit.map(|limit| at_limit(ui, at, limit, app.now_ms())),
        };
        if let Some(stopped) = stopped {
            inside = inside.child(stopped).child(divider(ui));
        }
    }
    inside = inside.children(attached(ui, draft));
    let hint = match ask.map(|a| &a.kind) {
        Some(AskKind::Questions(all)) if all.len() > 1 => &format!(
            "Or write your own answer to question {}",
            c.written_to() + 1
        ),
        Some(AskKind::Questions(_)) => "Or write your own answer",
        Some(_) => "Or tell Claude what to do instead",
        None if c.model.busy => "Add a message for the next turn",
        None if !c.model.suggestion.is_empty() => &c.model.suggestion,
        None if ui.narrow => "Message Claude",
        None => "Message Claude (/ for commands, ! to run a shell command)",
    };
    let field = match current {
        true => message_field(
            ui,
            COMPOSER,
            what,
            hint,
            &draft.text,
            app.touch,
            App::draft_text,
            App::send,
            key,
            App::paste,
        ),
        false => resting_field(ui, hint, &draft.text.text),
    };
    // A phone's keyboard has no Tab to take it with.
    let field = match app.touch {
        true => {
            let take = (current && app.suggested().is_some()).then(|| {
                take_button(ui, "Use")
                    .key("take-suggestion")
                    .on_press(|a: &mut App| {
                        a.take_suggestion();
                    })
            });
            field_with(field, take)
        }
        false => field,
    };
    let foot = foot(app, ui, c, at, draft, what, current);
    let inside = inside.child(field).child(foot);
    let mut dock = dock(ui).child(inside);
    if !c.at_bottom && !c.is_empty() && shown_plan(app, c, current).is_none() {
        let own = |shape, words, key: &str, back| {
            let at = at.clone();
            jump_button(ui, shape, words)
                .key(key.to_owned())
                .on_press(move |a: &mut App, tx: &mut Tx| a.go_to_own(&at, back, tx))
        };
        let transcript = transcript_key(at);
        let end = jump_button(ui, &DOWN, "Jump to the latest")
            .key("jump")
            .on_press(move |_: &mut App, tx: &mut Tx| tx.scroll_to_bottom(&*transcript));
        let jumps = [
            own(&CHEVRON_UP, "Your previous message", "own-before", true),
            own(&CHEVRON_DOWN, "Your next message", "own-after", false),
            end,
        ];
        dock = dock.child(above_box(ui, jumps));
    }
    if !ui.narrow {
        dock = dock.child(under_box(app, ui, c, at, current));
    }
    dock
}

/// The computer it works on, and what is good to know before it runs out or fails.
fn under_box(app: &App, ui: &Ui, c: &Conversation, at: &SessionRef, current: bool) -> El {
    let opens = |fact: El, key: &str, open: fn(&mut App)| match current {
        true => fact.role("button").key(key.to_owned()).on_press(open),
        false => fact,
    };
    let brief = app.panes().len() > 1;
    let limits = limit_facts(&app.limits_of(at), app.now_ms(), brief).into_iter();
    let limits = limits.enumerate().map(|(i, (words, level))| {
        let fact = limit_fact(ui, &words, level);
        opens(fact, &format!("limit-{i}"), App::open_usage)
    });
    let servers = servers_fact(&c.model.info).map(|(words, failed)| {
        let fact = line_fact(ui, &words, failed);
        let help = if failed {
            "A server failed"
        } else {
            "MCP servers"
        };
        opens(fact.help(help), "servers", App::open_servers)
    });
    let place = line_fact(ui, &app.place_name(at), false);
    fact_line(place, limits.chain(servers))
}

/// Keys the box handles before the text does.
fn key(app: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if let Key::Text(t) = &ev.key
        && ev.mods.ctrl
    {
        return app.send_now_chord(&t.to_lowercase(), tx.clock());
    }
    if (plain(ev, Key::Up) && app.move_suggestion(-1))
        || (plain(ev, Key::Down) && app.move_suggestion(1))
    {
        if let Some((found, chosen)) = app.suggestions() {
            tx.scroll_into_view_in("suggestions", format!("command-{}", found[chosen].name));
        }
        return true;
    }
    if (plain(ev, Key::Escape) && app.close_suggestions())
        || ((plain(ev, Key::Tab) || (plain(ev, Key::Enter) && !app.typed_own_command()))
            && app.take_command(None))
    {
        return true;
    }
    if plain(ev, Key::Escape) && app.is_busy() {
        app.stop();
        return true;
    }
    if plain(ev, Key::Up) {
        return app.recall(1);
    }
    if plain(ev, Key::Down) {
        return app.recall(-1);
    }
    if plain(ev, Key::Tab) || plain(ev, Key::Right) {
        return app.take_suggestion();
    }
    false
}

fn foot(
    app: &App,
    ui: &Ui,
    c: &Conversation,
    at: &SessionRef,
    draft: &Draft,
    what: BoxFor,
    current: bool,
) -> El {
    let info = &c.model.info;
    let mut foot = box_foot(ui);
    if what == BoxFor::Shell {
        foot = foot.child(shell_mark(ui));
    } else if app.session(at).is_some_and(|(_, s)| !s.live) {
        let to = at.clone();
        let resume = button(ui, "Resume", false).key("resume");
        foot = foot.child(resume.on_press(move |a: &mut App| a.restart_session(&to)));
    } else if c.running {
        let open = app.menu.is_some_and(|m| m.key() == Menu::Model.key());
        let (model, rest) = (info.model_label(), info.choices_label());
        let shown = match model.as_str() {
            "" => picker(ui, "Permissions", info.mode_label(), current && open),
            model => picker_more(ui, "Model", model, &rest, current && open),
        };
        foot = foot.child(match current {
            true => shown
                .key(Menu::Model.key())
                .on_press(|a: &mut App| a.menu = Some(Menu::Model)),
            false => shown,
        });
    }
    let no_command = what == BoxFor::Shell && draft.shell_command().as_deref() == Some("");
    let empty = (draft.is_empty() && !app.is_adding(at)) || no_command;
    let stop = c.model.busy.then(|| {
        send_button(ui, true, true)
            .key("stop")
            .on_press(|a: &mut App| a.stop())
    });
    let send = (!empty || !c.model.busy).then(|| {
        if app.waits_to_send(at) {
            return waiting_button(ui).key("waits");
        }
        let send = send_button(ui, false, !empty).key("send");
        match empty {
            true => send,
            false => send.on_press(|a: &mut App, tx: &mut Tx| a.send(tx)),
        }
    });
    let add = icon_button(ui, &CLIP, "Add pictures or files")
        .key(Menu::Add.key())
        .on_press(|a: &mut App, tx: &mut Tx| match a.phone {
            true => a.menu = Some(Menu::Add),
            false => a.pick_files(tx),
        });
    let buttons = [add].into_iter().chain(stop).chain(send);
    foot.child(spacer()).children(buttons)
}

/// The pictures and files that go along.
pub fn attached(ui: &Ui, draft: &Draft) -> Option<El> {
    let files = draft.files.iter().enumerate().map(|(i, path)| {
        let remove = remove_button(ui, "Remove file")
            .key(format!("remove-file-{i}"))
            .on_press(move |a: &mut App| a.remove_file(i));
        file_chip(ui, path, remove)
    });
    let pictures = draft.images.iter().enumerate().map(|(i, picture)| {
        let remove = remove_button(ui, "Remove picture")
            .key(format!("remove-{i}"))
            .on_press(move |a: &mut App| a.detach(i));
        let pixels = picture.image.as_ref().map(rune::Image::pixels);
        attachment(ui, thumbnail(ui, pixels, &PICTURE), remove)
    });
    let any = !draft.images.is_empty() || !draft.files.is_empty();
    any.then(|| attachment_row(pictures.chain(files)))
}

fn asked(app: &App, ui: &Ui, c: &Conversation, ask: &Ask, current: bool) -> El {
    let waiting = c.model.asks.len();
    let count = if waiting > 1 {
        format!("1 of {waiting}")
    } else {
        String::new()
    };
    let answer = |label: &str, main: bool, reply: Reply| {
        button(ui, label, main)
            .key(format!("answer-{label}"))
            .on_press(move |a: &mut App| a.reply(reply.clone()))
    };
    match &ask.kind {
        AskKind::Tool(shown) => {
            let content = match shown {
                Detail::Diff(d) => diff_block(ui, d),
                Detail::Text(t) => ask_detail(ui, ask_code(ui, t)),
                _ => ask_detail(ui, ask_code(ui, "")),
            };
            let mut actions = ask_actions().child(answer("Allow once", true, Reply::Once));
            if ask.rules.is_some() {
                actions = actions.child(answer("Always allow", false, Reply::Always));
            }
            ask_panel(ui, &ask.title, &count, &ask.about)
                .child(content)
                .child(actions.child(answer("Deny", false, Reply::No)))
        }
        AskKind::Plan(_) => {
            let label = match shown_plan(app, c, current) {
                Some(_) => "Show conversation",
                None => "Show plan",
            };
            let flip = button(ui, label, false).key("flip-plan");
            ask_panel(ui, &ask.title, &count, &ask.about).child(
                ask_actions()
                    .child(answer("Start", true, Reply::Once))
                    .child(answer("Keep planning", false, Reply::No))
                    .child(flip.on_press(App::flip_plan)),
            )
        }
        AskKind::Questions(_) if ask.answering => {
            ask_panel(ui, &ask.title, "", "Sending your answers")
        }
        AskKind::Questions(all) => questions(ui, c, all, answer("Skip", false, Reply::No)),
    }
}

fn continue_button(ui: &Ui, at: &SessionRef, label: &str, main: bool, when: &'static str) -> El {
    let to = at.clone();
    button(ui, label, main)
        .key(format!("continue-{when}"))
        .on_press(move |a: &mut App| a.continue_stopped(&to, when))
}

/// Says that a restart cut the session off, and what comes next.
fn was_cut_off(ui: &Ui, at: &SessionRef, cut_off: CutOff) -> El {
    let choose = |label, main, when| continue_button(ui, at, label, main, when);
    let (about, actions) = match cut_off.continues {
        true => (
            "Claude continues by itself in a moment.",
            ask_actions().child(choose("Don't continue", false, "never")),
        ),
        false => (
            "Mandor restarted before Claude was done.",
            ask_actions()
                .child(choose("Continue", true, "now"))
                .child(choose("Dismiss", false, "never")),
        ),
    };
    ask_panel(ui, "Cut off by a restart", "", about).child(actions)
}

/// Says that a usage limit stopped the session, and what comes next.
fn at_limit(ui: &Ui, at: &SessionRef, limit: LimitStop, now_ms: u64) -> El {
    let choose = |label, main, when| continue_button(ui, at, label, main, when);
    let time = clock_text(limit.resets_at, now_ms);
    let over = limit.is_over(now_ms);
    let about = match (limit.continues, over) {
        (true, false) => format!("Claude continues by itself after {time}."),
        (true, true) => "Claude continues by itself in a moment.".into(),
        (false, false) => format!("It resets at {time}."),
        (false, true) => format!("It has reset at {time}."),
    };
    let actions = ask_actions();
    let actions = match (limit.continues, over) {
        (true, _) => actions
            .child(choose("Don't continue", false, "never"))
            .child(choose("Continue now", false, "now")),
        (false, false) => actions
            .child(choose("Continue after the reset", true, "reset"))
            .child(choose("Continue now", false, "now")),
        (false, true) => actions.child(choose("Continue", true, "now")),
    };
    ask_panel(ui, "Usage limit reached", "", &about).child(actions)
}

fn questions(ui: &Ui, c: &Conversation, all: &[Question], skip: El) -> El {
    let ready = c.answered().is_some();
    let send = button(
        ui,
        if all.len() > 1 {
            "Send answers"
        } else {
            "Done"
        },
        ready,
    );
    let send = send.key("answer-Done");
    let send = match ready {
        true => send.on_press(|a: &mut App| a.send_answers()),
        false => send,
    };
    let [q] = all else {
        let given = (0..all.len()).filter(|i| c.has_answer(*i)).count();
        let heading = format!("Claude has {} questions", all.len());
        let count = format!("{given} of {} answered", all.len());
        let part = |(i, q): (usize, &Question)| {
            question_part(ui, &q.text, about(q), choices(ui, c, q, i)).key(format!("question-{i}"))
        };
        return ask_panel(ui, &heading, &count, "")
            .child(question_list(ui, all.iter().enumerate().map(part)))
            .child(ask_actions().child(send).child(skip));
    };
    let actions = ask_actions().children(q.several.then_some(send));
    ask_panel(ui, &q.text, "", about(q))
        .child(choice_list(ui, choices(ui, c, q, 0)))
        .child(actions.child(skip))
}

fn about(q: &Question) -> &'static str {
    if q.several {
        "Pick any that apply."
    } else {
        ""
    }
}

/// The choices of the `i`th question, and the user's own answer if there is one.
fn choices(ui: &Ui, c: &Conversation, q: &Question, i: usize) -> Vec<El> {
    let given = c.given(i);
    let picked = |o: &usize| given.is_some_and(|g| g.picked.contains(o));
    let options = q.options.iter().enumerate().map(|(o, (label, about))| {
        choice(ui, label, about, picked(&o))
            .key(format!("choice-{i}-{o}"))
            .on_press(move |a: &mut App| a.pick(i, o))
    });
    let own = given.and_then(|g| g.own.as_deref()).map(|own| {
        choice(ui, own, "Your own answer; press to take it back", true)
            .key(format!("own-{i}"))
            .on_press(move |a: &mut App| a.forget_own_answer(i))
    });
    options.chain(own).collect()
}

/// Commands for what is typed, over the conversation.
pub fn suggestions(app: &App, ui: &Ui) -> Option<El> {
    let (found, chosen) = app.suggestions().filter(|_| !app.on_page())?;
    let at = app.current.as_ref()?;
    let items = found.iter().enumerate().map(|(i, c)| {
        suggestion(ui, &c.name, &c.hint, &c.description, i == chosen)
            .key(format!("command-{}", c.name))
            .on_press(move |a: &mut App| {
                a.take_command(Some(i));
            })
    });
    Some(suggestion_list(ui, &box_key(at), &pane_key(at), items))
}

/// The menu a picker opened, over everything else.
pub fn open_menu(app: &App, ui: &Ui) -> Option<El> {
    let which = app.menu.filter(|_| !app.on_page())?;
    match which {
        Menu::Usage => return super::servers::usage_menu(app, ui),
        Menu::Tasks => return super::servers::tasks_menu(app, ui),
        _ => {}
    }
    let info = &app.conversation()?.model.info;
    let item = |value: &str, label: &str, about: &str, chosen: bool| {
        let value = value.to_owned();
        menu_item(ui, label, about, chosen)
            .key(format!("item-{value}"))
            .on_press(move |a: &mut App| a.choose(&value))
    };
    let page = |label: &str, value: &str, menu: Menu| {
        menu_link(ui, label, value)
            .key(format!("open-{label}"))
            .on_press(move |a: &mut App| a.menu = Some(menu))
    };
    let close = |a: &mut App| a.menu = None;
    let back = |a: &mut App| a.menu = Some(Menu::Model);
    let choose_from = |heading: &str, back: Option<fn(&mut App)>, groups| {
        let anchor = Menu::Model.key();
        Some(choices_menu::<App>(
            ui, anchor, heading, back, groups, close,
        ))
    };
    let models = |older: bool| {
        let one = |m: &crate::chat::info::Model| {
            item(&m.value, &m.label, &m.description, m.value == info.model)
        };
        let some = info.models.iter().filter(move |m| m.older == older);
        some.map(one).collect::<Vec<_>>()
    };
    let (heading, items): (_, Vec<El>) = match which {
        Menu::Model => {
            let older = info.models.iter().any(|m| m.older).then(|| {
                let now = info
                    .models
                    .iter()
                    .find(|m| m.older && m.value == info.model);
                let now = now.map_or("", |m| &m.label);
                page("More models", now, Menu::OlderModels)
            });
            let effort = (!info.efforts().is_empty() && !info.effort.is_empty()).then(|| {
                let now = crate::chat::info::effort_label(&info.effort);
                page("Effort", &now, Menu::Effort)
            });
            let about = "Many agents for big tasks, more usage";
            let ultracode = info.has_ultracode.then(|| {
                menu_switch(ui, "Ultracode", about, info.ultracode)
                    .key("ultracode")
                    .on_press(App::toggle_ultracode)
            });
            let mode = page("Permissions", info.mode_label(), Menu::Mode);
            let models = models(false).into_iter().chain(older).collect();
            let rest = effort.into_iter().chain(ultracode).chain([mode]).collect();
            return choose_from("Model", None, vec![models, rest]);
        }
        Menu::OlderModels => {
            return choose_from("More models", Some(back), vec![models(true)]);
        }
        Menu::Effort => {
            let efforts = info.efforts();
            let one = |(v, l): &(String, String)| item(v, l, "", *v == info.effort);
            let all = efforts.iter().map(one).collect();
            return choose_from("Effort", Some(back), vec![all]);
        }
        Menu::Mode => {
            let modes = crate::chat::info::MODES.iter();
            let one = |(v, l): &(&str, &str)| item(v, l, "", info.mode_label() == *l);
            return choose_from("Permissions", Some(back), vec![modes.map(one).collect()]);
        }
        Menu::Add => {
            let from = |label: &str, pick: fn(&mut App, &mut Tx)| {
                menu_item(ui, label, "", false)
                    .key(format!("add-{label}"))
                    .on_press(move |a: &mut App, tx: &mut Tx| {
                        a.menu = None;
                        pick(a, tx);
                    })
            };
            let camera = app.can_shoot();
            let camera = camera.then(|| from("Camera", |a, _| a.shoot()));
            let places = [
                from("Photos", App::pick_photos),
                from("Files", App::pick_files),
            ];
            ("", camera.into_iter().chain(places).collect())
        }
        _ => return None,
    };
    Some(menu(
        ui,
        which.key(),
        rune::Side::Top,
        heading,
        items,
        close,
    ))
}

/// The key on its own, with nothing held down.
fn plain(ev: &KeyEvent, key: Key) -> bool {
    ev.key == key && ev.mods == rune::Mods::default()
}
