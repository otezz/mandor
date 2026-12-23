//! Pictures in a conversation: fetching those a reply shows, and seeing one large.

use rune::Image;
use serde_json::json;

use super::App;

impl App {
    /// The picture that is shown large.
    pub fn viewed(&self) -> Option<Image> {
        self.conversation()?.pictures.get(self.viewing.as_deref()?)
    }

    pub fn view_picture(&mut self, key: &str) {
        self.viewing = Some(key.to_owned());
    }

    /// One the user sent. The conversation keeps a small one; if this window sent it, it still
    /// has it whole.
    pub fn view_sent(&mut self, key: &str, thumb: &str) {
        let whole = self.chats.sent_whole.get(thumb).cloned();
        let cache = self.pictures.clone();
        let whole = whole.and_then(|data| {
            let key = format!("{key}-whole");
            let c = self.conversation_mut()?;
            c.image(cache.as_deref(), &key, &data).map(|_| key)
        });
        self.view_picture(whole.as_deref().unwrap_or(key));
    }

    pub fn close_picture(&mut self) {
        self.viewing = None;
    }

    /// Fetches the pictures that new replies show from the session's computer.
    pub(super) fn fetch_shown(&mut self) {
        for at in self.panes().to_vec() {
            let Some(c) = self.conversation_of_mut(&at) else {
                continue;
            };
            for (source, path) in c.new_pictures() {
                self.want_image(&at, &source, json!({ "path": path }));
            }
        }
    }
}
