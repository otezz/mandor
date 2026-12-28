//! `/btw`: a question on the side. claude answers it from the conversation, also in the middle of
//! a turn, and neither ends up in there.

use std::collections::HashMap;
use std::sync::Arc;

use rune::edit::TextEdit;
use serde_json::{Value, json};

use super::chats::{ChatMsg, with_profile};
use super::{App, Dialog};
use crate::sessions::SessionRef;

/// The field for the next question.
pub const ASIDE: &str = "aside";

pub struct Asked {
    pub question: String,
    /// What Mandor calls the request.
    request: Option<String>,
    pub answer: Option<Result<Arc<str>, String>>,
}

pub struct Aside {
    at: SessionRef,
    /// Tells this dialog from one that was open before.
    number: u64,
    pub asked: Vec<Asked>,
    /// Answers that came before the request's name did.
    early: HashMap<String, Value>,
    pub text: TextEdit,
}

impl Aside {
    pub fn waits(&self) -> bool {
        self.asked.last().is_some_and(|a| a.answer.is_none())
    }

    /// What was asked and answered so far, which claude doesn't keep.
    fn history(&self) -> Vec<Value> {
        let pair = |a: &Asked| {
            let response = a.answer.as_ref()?.as_ref().ok()?;
            Some(json!({ "question": a.question, "response": **response }))
        };
        self.asked.iter().filter_map(pair).collect()
    }

    fn sent(&mut self, sent: Result<String, String>) {
        let Some(last) = self.asked.last_mut().filter(|a| a.answer.is_none()) else {
            return;
        };
        match sent {
            Ok(request) => {
                last.answer = self.early.remove(&request).map(|r| read(&r));
                last.request = Some(request);
            }
            Err(why) => last.answer = Some(Err(why)),
        }
        self.early.clear();
    }

    fn answered(&mut self, request: &str, response: &Value) {
        let Some(last) = self.asked.last_mut().filter(|a| a.answer.is_none()) else {
            return;
        };
        match &last.request {
            Some(own) if own == request => last.answer = Some(read(response)),
            Some(_) => {}
            None => drop(self.early.insert(request.to_owned(), response.clone())),
        }
    }
}

fn read(response: &Value) -> Result<Arc<str>, String> {
    let error = response["error"].as_str();
    let answer = response["response"]["response"].as_str();
    answer.map(Into::into).ok_or_else(|| {
        let why = error.unwrap_or("This version of claude can't answer on the side.");
        why.to_owned()
    })
}

impl App {
    /// Opens the dialog, and asks right away when there is a question.
    pub(super) fn open_aside(&mut self, question: &str) {
        let Some(at) = self.current.clone() else {
            return;
        };
        self.menu = None;
        self.chats.asides += 1;
        self.dialog = Some(Dialog::Aside(Aside {
            at,
            number: self.chats.asides,
            asked: Vec::new(),
            early: HashMap::new(),
            text: TextEdit::new(question),
        }));
        self.ask_aside();
    }

    pub fn aside_text(&mut self) -> &mut TextEdit {
        match &mut self.dialog {
            Some(Dialog::Aside(aside)) => &mut aside.text,
            _ => &mut self.query,
        }
    }

    pub fn ask_aside(&mut self) {
        let Some(Dialog::Aside(aside)) = &mut self.dialog else {
            return;
        };
        let question = aside.text.text.trim().to_owned();
        if question.is_empty() || aside.waits() || !self.link.can_write() {
            return;
        }
        let request = json!({
            "subtype": "side_question", "question": question, "history": aside.history(),
        });
        let focused = aside.text.focused;
        aside.text = TextEdit::default();
        aside.text.focused = focused;
        aside.asked.push(Asked {
            question,
            request: None,
            answer: None,
        });
        let (at, number) = (aside.at.clone(), aside.number);
        let running = self.conversation_of(&at).is_some_and(|c| c.running);
        self.link.work(async move |link, api| {
            let machine = at.place.machine.as_ref();
            let sent = async || {
                if !running {
                    let args = with_profile(&at, json!({ "id": at.id }));
                    api.invoke_on(machine, "session_resume", args).await?;
                }
                let args = json!({ "id": at.id, "request": request });
                api.invoke_on(machine, "chat_control", args).await
            };
            let sent = match sent().await {
                Ok(id) => Ok(id.as_str().unwrap_or_default().to_owned()),
                Err(e) => Err(format!("{e:#}")),
            };
            link.chat(&at, ChatMsg::Aside(number, sent));
        });
    }

    pub(super) fn aside_sent(&mut self, number: u64, sent: Result<String, String>) {
        if let Some(Dialog::Aside(aside)) = &mut self.dialog
            && aside.number == number
        {
            aside.sent(sent);
        }
    }

    pub(super) fn aside_answered(&mut self, at: &SessionRef, request: &str, response: &Value) {
        if let Some(Dialog::Aside(aside)) = &mut self.dialog
            && aside.at == *at
        {
            aside.answered(request, response);
        }
    }

    /// For made-up content.
    pub fn put_aside(&mut self, question: &str, answer: Option<&str>) {
        if !matches!(self.dialog, Some(Dialog::Aside(_))) {
            self.open_aside("");
        }
        if let Some(Dialog::Aside(aside)) = &mut self.dialog {
            aside.asked.push(Asked {
                question: question.into(),
                request: None,
                answer: answer.map(|a| Ok(a.into())),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aside(app: &mut App) -> &mut Aside {
        match &mut app.dialog {
            Some(Dialog::Aside(aside)) => aside,
            _ => panic!("no question on the side"),
        }
    }

    fn said(words: &str) -> Value {
        json!({ "subtype": "success", "response": { "response": words, "synthetic": false } })
    }

    #[test]
    fn the_command_opens_the_dialog_with_its_question() {
        let mut app = crate::demo::app();
        assert!(!app.own_command("/btwice"));
        assert!(app.own_command("/btw  why 25 seconds?\nand not 10?"));
        let text = &aside(&mut app).text.text;
        assert_eq!(text.trim(), "why 25 seconds?\nand not 10?");
        assert!(app.own_command("/btw"));
        assert!(aside(&mut app).text.text.is_empty());
    }

    #[test]
    fn an_answer_finds_its_question_whichever_comes_first() {
        let mut app = crate::demo::app();
        let at = app.current.clone().unwrap();
        app.put_aside("What is the code word?", None);
        let number = aside(&mut app).number;
        app.aside_answered(&at, "other", &said("no"));
        app.aside_answered(&at, "r1", &said("plum"));
        assert!(aside(&mut app).waits());
        app.aside_sent(number + 1, Ok("other".into()));
        assert!(aside(&mut app).waits(), "for a dialog that is gone");
        app.aside_sent(number, Ok("r1".into()));
        assert_eq!(aside(&mut app).history()[0]["response"], "plum");

        app.put_aside("And backwards?", None);
        app.aside_sent(number, Ok("r2".into()));
        app.aside_answered(&at, "r1", &said("old"));
        assert!(aside(&mut app).waits());
        app.aside_answered(&at, "r2", &json!({ "subtype": "error", "error": "busy" }));
        let last = aside(&mut app).asked.last().unwrap();
        assert_eq!(last.answer, Some(Err("busy".into())));
        assert_eq!(aside(&mut app).history().len(), 1, "only what was answered");
    }
}
