//! Questions on the side of a conversation.

use rune::{El, Tx};

use crate::app::{ASIDE, App, Aside, Asked};
use crate::components::*;
use crate::style::Ui;

pub fn aside_dialog(app: &App, ui: &Ui, aside: &Aside) -> El {
    let first = aside.asked.is_empty();
    let talk = aside.asked.iter().enumerate().flat_map(|(i, asked)| {
        let question = talk_question(ui, &asked.question).key(format!("asked-{i}"));
        [question, answer(app, ui, asked).key(format!("answer-{i}"))]
    });
    let talk = (!first).then(|| dialog_talk("aside-talk", talk));
    let about = first.then(|| {
        let words = "claude answers from this conversation, without stopping what it does. \
                     Neither is added to it.";
        dialog_text(ui, words)
    });
    let hint = match first {
        true => "Your question",
        false => "Ask more",
    };
    let ask = |a: &mut App, _: &mut Tx| a.ask_aside();
    let field = text_field(ui, ASIDE, "", hint, &aside.text, App::aside_text, ask);
    let close = |a: &mut App| a.dialog = None;
    let buttons = [
        button(ui, "Close", false)
            .key("aside-close")
            .on_press(close),
        button(ui, "Ask", true)
            .key("aside-ask")
            .on_press(App::ask_aside),
    ];
    let content = about.into_iter().chain(talk).chain([field]);
    dialog(ui, "By the way", content, buttons, close)
}

fn answer(app: &App, ui: &Ui, asked: &Asked) -> El {
    match &asked.answer {
        Some(Ok(words)) => small_prose::<App>(ui, words, Seek::default(), App::copy, app.links()),
        Some(Err(why)) => event_line(ui, why, true),
        None => live_line(ui, "Thinking"),
    }
}
