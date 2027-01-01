//! A notification on the session bus, and what the user does with it. By hand, as notify-rust
//! doesn't pass on the token that lets a window come to the front.

use std::collections::HashMap;

use zbus::blocking::{fdo::DBusProxy, Connection, MessageIterator};
use zbus::message::{Message, Type};
use zbus::zvariant::Value;
use zbus::MatchRule;

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const PRESSED: &str = "default";

pub struct Shown {
    id: u32,
    /// A service may take the notification away once this is closed, and may tell only this one
    /// what becomes of it.
    _bus: Connection,
    messages: MessageIterator,
}

/// The user pressed the notification.
#[derive(Debug, PartialEq)]
pub struct Pressed {
    pub token: Option<String>,
}

pub fn show(app: &str, title: &str, body: &str, opens: bool) -> zbus::Result<Shown> {
    let bus = Connection::session()?;
    let daemon = DBusProxy::new(&bus)?;
    let signals = || MatchRule::builder().msg_type(Type::Signal);
    daemon.add_match_rule(signals().interface(SERVICE)?.build())?;
    let gone = signals().member("NameOwnerChanged")?.arg(0, SERVICE)?;
    daemon.add_match_rule(gone.build())?;
    let messages = MessageIterator::from(&bus);
    let actions: &[&str] = if opens { &[PRESSED, "Open"] } else { &[] };
    let hints = HashMap::<&str, Value>::new();
    let what = (app, 0u32, "mandor", title, body, actions, hints, -1i32);
    let id = bus
        .call_method(Some(SERVICE), PATH, Some(SERVICE), "Notify", &what)?
        .body()
        .deserialize()?;
    Ok(Shown {
        id,
        _bus: bus,
        messages,
    })
}

impl Shown {
    /// Until the notification is pressed or gone.
    pub fn wait(mut self) -> Option<Pressed> {
        outcome(self.id, &mut self.messages)
    }
}

fn outcome(id: u32, messages: &mut dyn Iterator<Item = zbus::Result<Message>>) -> Option<Pressed> {
    let mut token = None;
    for message in messages {
        let message = message.ok()?;
        let (header, body) = (message.header(), message.body());
        if header.message_type() != Type::Signal {
            continue;
        }
        let words = || body.deserialize::<(u32, String)>().ok();
        match header.member().map(|m| m.as_str()) {
            Some("ActivationToken") => {
                token = words()
                    .filter(|(of, _)| *of == id)
                    .map(|(_, t)| t)
                    .or(token);
            }
            Some("ActionInvoked") if words().is_some_and(|w| w == (id, PRESSED.into())) => {
                return Some(Pressed { token });
            }
            Some("NotificationClosed") => {
                if body
                    .deserialize::<(u32, u32)>()
                    .is_ok_and(|(of, _)| of == id)
                {
                    return None;
                }
            }
            Some("NameOwnerChanged") => {
                let change = body.deserialize::<(String, String, String)>();
                // A service that only starts now had no owner before.
                if change.is_ok_and(|(name, before, _)| name == SERVICE && !before.is_empty()) {
                    return None;
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Serialize;
    use zbus::zvariant::DynamicType;

    fn signal(name: &str, body: &(impl Serialize + DynamicType)) -> zbus::Result<Message> {
        Message::signal(PATH, SERVICE, name)?.build(body)
    }

    fn token(id: u32, token: &str) -> zbus::Result<Message> {
        signal("ActivationToken", &(id, token))
    }

    fn pressed(id: u32) -> zbus::Result<Message> {
        signal("ActionInvoked", &(id, PRESSED))
    }

    fn closed(id: u32) -> zbus::Result<Message> {
        signal("NotificationClosed", &(id, 2u32))
    }

    fn with(token: Option<&str>) -> Option<Pressed> {
        let token = token.map(str::to_owned);
        Some(Pressed { token })
    }

    #[test]
    fn a_press_comes_with_its_own_token() {
        let messages = [token(7, "mine"), token(8, "other"), pressed(8), pressed(7)];
        assert_eq!(outcome(7, &mut messages.into_iter()), with(Some("mine")));
    }

    #[test]
    fn a_press_without_a_token_counts() {
        let messages = [token(8, "other"), pressed(7), closed(7)];
        assert_eq!(outcome(7, &mut messages.into_iter()), with(None));
    }

    #[test]
    fn a_dismissed_one_does_nothing() {
        let messages = [closed(8), closed(7), pressed(7)];
        let mut messages = messages.into_iter();
        assert_eq!(outcome(7, &mut messages), None);
        assert_eq!(messages.len(), 1, "waits no longer");
    }

    #[test]
    fn nobody_waits_for_a_service_that_is_gone() {
        let owner = |from: &str, to: &str| signal("NameOwnerChanged", &(SERVICE, from, to));
        let messages = [owner("", ":1.5"), owner(":1.5", ""), pressed(7)];
        let mut messages = messages.into_iter();
        assert_eq!(outcome(7, &mut messages), None);
        assert_eq!(messages.len(), 1);
    }
}
