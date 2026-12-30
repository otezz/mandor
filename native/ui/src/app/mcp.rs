//! A session's MCP servers, and what the session has used.

use rune::Tx;
use rune::edit::TextEdit;
use serde_json::{Value, json};

use super::chats::{ChatMsg, with_profile};
use super::{App, Dialog, Menu};
use crate::chat::mcp::{CONNECTORS, Work};
use crate::sessions::SessionRef;

/// How often to look whether a sign-in is through, in seconds.
const LOOK: f64 = 3.0;

/// The panel of a session's servers.
#[derive(Default)]
pub struct Servers {
    pub query: TextEdit,
    /// Where the browser ended after signing in.
    pub address: TextEdit,
    next_look: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Reconnect,
    Login,
    Enable,
    Disable,
    /// Gives claude the address the browser ended on.
    Address,
}

/// Whether the window answers this command itself.
pub(super) fn is_own_command(text: &str) -> bool {
    matches!(
        text.split_whitespace().next(),
        Some("/add-dir" | "/btw" | "/mcp" | "/usage")
    )
}

impl App {
    /// Such a command is written in full, so Enter runs it instead of completing it.
    pub fn typed_own_command(&self) -> bool {
        matches!(
            crate::typing::typed(&self.chats.draft.text).trim(),
            "/btw" | "/mcp" | "/usage"
        )
    }

    /// Commands the window answers itself. Whether `text` was one.
    pub(super) fn own_command(&mut self, text: &str) -> bool {
        let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        match name {
            "/add-dir" => self.add_dir(rest),
            "/btw" => self.open_aside(rest),
            "/mcp" => self.open_servers(),
            "/usage" => self.open_usage(),
            _ => return false,
        }
        true
    }

    /// claude itself knows this command only in a terminal.
    fn add_dir(&mut self, path: &str) {
        let Some(at) = self.current.clone() else {
            return;
        };
        let path = path.trim().to_owned();
        if path.is_empty() {
            let msg = "Write the folder after it, as in /add-dir ~/code/other";
            self.link.chat(&at, ChatMsg::Said(msg.into()));
            return;
        }
        self.link.work(async move |link, api| {
            let args = with_profile(&at, json!({ "id": at.id, "path": path }));
            let machine = at.place.machine.as_ref();
            let msg = match api.invoke_on(machine, "session_add_dir", args).await {
                Ok(dir) => {
                    let dir = dir.as_str().unwrap_or(&path);
                    ChatMsg::Said(format!("Claude can now work in {dir} too."))
                }
                Err(e) => ChatMsg::Failed(format!("Couldn't add that folder: {e:#}")),
            };
            link.chat(&at, msg);
        });
    }

    pub fn open_usage(&mut self) {
        self.menu = Some(Menu::Usage);
        self.ask_servers();
    }

    pub fn open_servers(&mut self) {
        self.menu = None;
        self.dialog = Some(Dialog::Servers(Servers::default()));
        self.ask_servers();
    }

    fn ask_servers(&self) {
        if let Some(at) = &self.current
            && self.conversation().is_some_and(|c| c.running)
        {
            self.control(at, json!({ "subtype": "mcp_status" }));
        }
    }

    pub fn servers_query(&mut self) -> &mut TextEdit {
        match &mut self.dialog {
            Some(Dialog::Servers(s)) => &mut s.query,
            _ => &mut self.query,
        }
    }

    pub fn servers_address(&mut self) -> &mut TextEdit {
        match &mut self.dialog {
            Some(Dialog::Servers(s)) => &mut s.address,
            _ => &mut self.query,
        }
    }

    pub fn act_on_server(&mut self, server: &str, act: Act) {
        let request = match act {
            Act::Reconnect => json!({ "subtype": "mcp_reconnect", "serverName": server }),
            Act::Login => json!({ "subtype": "mcp_authenticate", "serverName": server }),
            Act::Enable | Act::Disable => json!({
                "subtype": "mcp_toggle", "serverName": server, "enabled": act == Act::Enable,
            }),
            Act::Address => {
                let url = std::mem::take(&mut self.servers_address().text);
                if url.trim().is_empty() {
                    return;
                }
                json!({
                    "subtype": "mcp_oauth_callback_url",
                    "serverName": server,
                    "callbackUrl": url.trim(),
                })
            }
        };
        self.server_call(server, request);
    }

    pub fn reload_connectors(&mut self) {
        self.server_call(CONNECTORS, json!({ "subtype": "reload_connectors" }));
    }

    fn server_call(&mut self, server: &str, request: Value) {
        let Some(at) = self.current.clone().filter(|_| self.can_write()) else {
            return;
        };
        let Some(c) = self.chats.open.get_mut(&at) else {
            return;
        };
        c.servers.begin(server);
        let server = server.to_owned();
        self.link.work(async move |link, api| {
            let args = json!({ "id": at.id, "request": request });
            let sent = api
                .invoke_on(at.place.machine.as_ref(), "chat_control", args)
                .await;
            let sent = sent.map(|id| id.as_str().unwrap_or_default().to_owned());
            link.chat(&at, ChatMsg::ServerCall(server, sent));
        });
    }

    /// After a call to a server, or news of one.
    pub(super) fn after_servers(&mut self, at: &SessionRef, over: bool, login: bool) {
        let Some(c) = self.chats.open.get_mut(at) else {
            return;
        };
        if let Some(server) = c.servers.signed_in(&c.model.info.servers) {
            c.model.say(&format!("Logged in to {server}."), false);
        }
        if over {
            if let Some(l) = c.servers.login.as_ref().filter(|_| !login) {
                self.to_open = Some(l.url.clone());
            }
            self.control(at, json!({ "subtype": "mcp_status" }));
        }
    }

    pub fn cancel_login(&mut self) {
        if let Some(c) = self.conversation_mut() {
            c.servers.login = None;
        }
    }

    pub fn open_login(&mut self) {
        let login = self.conversation().and_then(|c| c.servers.login.as_ref());
        self.to_open = login.map(|l| l.url.clone());
    }

    /// Looks now and then whether the sign-in is through, while the panel waits for it. Returns
    /// when to look next.
    pub(super) fn watch_login(&mut self, clock: f64) -> Option<f64> {
        let waits = |w: &Work| w.login.is_some();
        self.conversation().filter(|c| waits(&c.servers))?;
        let Some(Dialog::Servers(s)) = &mut self.dialog else {
            return None;
        };
        if clock >= s.next_look {
            s.next_look = clock + LOOK;
            self.ask_servers();
            return Some(LOOK);
        }
        Some(s.next_look - clock)
    }

    pub(super) fn open_pages(&mut self, tx: &mut Tx) {
        if let Some(url) = self.to_open.take()
            && tx.open_url(&url).is_err()
        {
            self.say_trouble("The page can't be opened".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_a_folder_is_not_left_to_claude() {
        let mut app = crate::demo::app();
        assert!(app.own_command("/add-dir ~/code/other") && app.own_command("/add-dir"));
        assert!(is_own_command("/add-dir ~/code/other") && !app.own_command("/add-dirs x"));
    }
}
