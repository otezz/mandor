//! Taking a picture for the message with the phone's camera.

use super::compose::Source;
use super::{App, Msg};
use crate::sessions::SessionRef;

/// Gets the picture as a file's bytes, or why there can't be one. Dropped when the user goes back.
pub type Taken = Box<dyn FnOnce(Result<Vec<u8>, String>) + Send>;

/// What the phone's program does for it: the camera's own screen.
pub trait Camera: Send + Sync {
    /// Asks for the camera if need be.
    fn shoot(&self, taken: Taken);
}

impl App {
    pub(crate) fn on_camera(&mut self, camera: &'static dyn Camera) {
        self.camera = Some(camera);
    }

    pub fn can_shoot(&self) -> bool {
        self.camera.is_some()
    }

    pub fn shoot(&mut self) {
        let Some((camera, at)) = self.camera.zip(self.current.clone()) else {
            return;
        };
        let link = self.link.clone();
        camera.shoot(Box::new(move |taken| link.post(Msg::Shot(at, taken))));
    }

    pub(super) fn shot(&mut self, at: SessionRef, taken: Result<Vec<u8>, String>) {
        match taken {
            Ok(picture) => self.add_to(at, vec![Source::Picture(picture.into())]),
            Err(why) => self.say_trouble(why),
        }
    }
}
