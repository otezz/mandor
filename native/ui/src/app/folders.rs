//! Picking a folder on the computer it is for.

use anyhow::Result;
use rune::edit::TextEdit;
use serde_json::{Value, json};

use super::bell::SOUNDS;
use super::{App, Msg};
use crate::sessions::Place;
use crate::start::Folder;

/// What a folder is picked for.
#[derive(Clone, Debug, PartialEq)]
pub enum PickFor {
    /// The new session, on this visit of its page.
    Start(u64),
    /// New sessions, unless one is chosen.
    Default,
    /// The group whose sessions it holds.
    Group(Place, String),
    /// The file in it that is the bell's sound.
    Sound,
}

pub struct Picking {
    pub what: PickFor,
    pub folder: Folder,
}

impl App {
    /// Looks into the folder at `path`, or into the home folder.
    pub fn pick_folder(&mut self, what: PickFor, path: Option<&str>) {
        self.menu = None;
        let files = match what {
            PickFor::Sound => &SOUNDS[..],
            _ => &[],
        };
        let args = json!({ "path": path, "files": files });
        self.look_into(what, None, args);
    }

    /// Makes a folder first if there is something in `make`, and looks into that one then.
    fn look_into(&mut self, what: PickFor, make: Option<Value>, look: Value) {
        let place = self.place_of(&what);
        self.link.work(async move |link, api| {
            let machine = place.machine.as_ref();
            let folder = async || -> Result<Folder> {
                let look = match make {
                    Some(args) => {
                        json!({ "path": api.invoke_on(machine, "create_dir", args).await? })
                    }
                    None => look,
                };
                let found = api.invoke_on(machine, "browse_dir", look).await?;
                Ok(serde_json::from_value(found)?)
            };
            link.post(Msg::Folder(what, Box::new(folder().await)));
        });
    }

    fn place_of(&self, what: &PickFor) -> Place {
        match what {
            PickFor::Start(_) => self.start.place.clone(),
            PickFor::Default | PickFor::Sound => Place::default(),
            PickFor::Group(place, _) => place.clone(),
        }
    }

    pub(super) fn folder_msg(&mut self, what: PickFor, folder: Result<Folder>) -> bool {
        if matches!(what, PickFor::Start(visit) if visit != self.start.visit) {
            return false;
        }
        let shown = self.picking.as_mut().map(|p| &mut p.folder);
        match (folder, shown) {
            (Ok(found), Some(shown)) if found.missing => {
                shown.trouble = "There is no such folder.".into();
            }
            (Ok(mut folder), _) => {
                folder.typed = TextEdit::new(&folder.path);
                self.picking = Some(Picking { what, folder });
            }
            (Err(e), Some(shown)) => shown.trouble = format!("{e:#}"),
            (Err(e), None) => self.say_trouble(format!("{e:#}")),
        }
        true
    }

    /// Goes to another folder from the one shown.
    pub fn go_to_folder(&mut self, path: &str) {
        if let Some(picking) = &self.picking {
            self.pick_folder(picking.what.clone(), Some(path));
        }
    }

    pub fn go_to_typed(&mut self) {
        let path = self.typed_folder().text.trim().to_owned();
        self.go_to_folder(&path);
    }

    pub fn typed_folder(&mut self) -> &mut TextEdit {
        match &mut self.picking {
            Some(picking) => &mut picking.folder.typed,
            None => &mut self.query,
        }
    }

    /// Asks for the name of a folder to make in the one shown.
    pub fn name_new_folder(&mut self) {
        if let Some(picking) = &mut self.picking {
            picking.folder.new = Some(TextEdit::new(""));
        }
    }

    pub fn new_folder_name(&mut self) -> &mut TextEdit {
        let new = self.picking.as_mut().and_then(|p| p.folder.new.as_mut());
        new.unwrap_or(&mut self.query)
    }

    pub fn make_folder(&mut self) {
        let name = self.new_folder_name().text.trim().to_owned();
        let Some(picking) = self.picking.as_ref().filter(|_| !name.is_empty()) else {
            return;
        };
        if !self.link.can_write() {
            return;
        }
        let args = json!({ "path": picking.folder.path, "name": name });
        self.look_into(picking.what.clone(), Some(args), Value::Null);
    }

    pub fn take_folder(&mut self) {
        let Some(Picking { what, folder }) = self.picking.take() else {
            return;
        };
        match what {
            PickFor::Start(_) => self.set_start_folder(&folder.path),
            PickFor::Default => self.set_pref("defaultCwd", json!(folder.path)),
            PickFor::Sound => {}
            PickFor::Group(place, id) => self.set_group_folder(&place, &id, Some(&folder.path)),
        }
    }

    /// Takes a file out of the folder shown.
    pub fn take_file(&mut self, path: &str) {
        self.picking = None;
        self.set_pref(super::bell::FILE, json!(path));
        self.try_bell();
    }

    pub fn close_folder(&mut self) {
        self.picking = None;
    }

    /// The group collects the sessions of `dir`, or of no folder.
    pub fn set_group_folder(&mut self, place: &Place, id: &str, dir: Option<&str>) {
        let args = json!({ "id": id, "patch": { "dir": dir } });
        self.act_simply(place, "group_update", args);
    }

    pub fn forget_recent(&mut self, path: &str) {
        self.start.recent.retain(|p| p != path);
        let place = self.start.place.clone();
        self.act_simply(&place, "recent_dir_forget", json!({ "path": path }));
    }
}
