//! The sound when a session needs the user. Mandor's own window plays it when there is one.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::json;

use super::{App, Msg};
use crate::api::Api;
use crate::sessions::SessionRef;

const OWN: &[u8] = include_bytes!("../../sounds/bell.mp3");

/// The setting that names a file on Mandor's computer; empty for the sound that comes along.
pub const FILE: &str = "bellSoundFile";

/// What a file picked for it can end in.
pub const SOUNDS: [&str; 8] = ["wav", "mp3", "ogg", "oga", "opus", "flac", "m4a", "aac"];

/// Programs that play a file, the first that can is used.
const PLAYERS: &[&[&str]] = if cfg!(target_os = "macos") {
    &[&["afplay"]]
} else {
    &[
        &["pw-play"],
        &["paplay"],
        &["ffplay", "-nodisp", "-autoexit", "-loglevel", "quiet"],
    ]
};

fn play(file: &Path) -> Result<()> {
    for player in PLAYERS {
        let mut run = Command::new(player[0]);
        run.args(&player[1..]).arg(file);
        run.stdin(Stdio::null()).stdout(Stdio::null());
        if run
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return Ok(());
        }
    }
    bail!("The sound can't be played: no player for it was found")
}

/// Puts the sound in `folder`, as the players take files.
async fn fetch(api: &Api, chosen: &str, folder: &Path) -> Result<PathBuf> {
    let (bytes, kind) = match chosen {
        "" => (OWN.to_vec(), "mp3"),
        path => {
            let data = api
                .invoke("read_audio_data", json!({ "path": path }))
                .await?;
            let data = data.as_str().context("no sound came back")?;
            let kind = Path::new(path).extension().and_then(|e| e.to_str());
            let known = SOUNDS.iter().find(|s| Some(**s) == kind);
            (BASE64.decode(data)?, *known.unwrap_or(&"mp3"))
        }
    };
    std::fs::create_dir_all(folder)?;
    let file = folder.join(format!("bell.{kind}"));
    if std::fs::read(&file).ok().as_ref() != Some(&bytes) {
        std::fs::write(&file, bytes)?;
    }
    Ok(file)
}

impl App {
    /// `at` just asked for the user. Rings once until it has been seen.
    pub(super) fn ring_for(&mut self, at: SessionRef) {
        // The window that shows them all rings.
        if self.only.is_some() || self.phone {
            return;
        }
        let muted = self.session(&at).is_none_or(|(_, s)| s.muted);
        let looking = self.focused && self.on_screen(&at);
        if muted || looking || !self.prefs.on("bellSound") || !self.rung.insert(at) {
            return;
        }
        self.sound(false);
    }

    /// What is on screen and has been seen may ring again.
    pub(super) fn quiet_bell(&mut self) {
        if self.focused && !self.rung.is_empty() {
            let shown = self.panes().to_vec();
            self.rung.retain(|at| !shown.contains(at));
        }
    }

    pub fn try_bell(&mut self) {
        self.sound(true);
    }

    /// Unless `anyway`, only if no window of Mandor's own plays it.
    fn sound(&self, anyway: bool) {
        let chosen = self.prefs.string(FILE).to_owned();
        let Some(folder) = self.own_folder() else {
            return;
        };
        self.link.work(async move |link, api| {
            let silent = async || {
                let info = api.invoke("app_info", json!({})).await.unwrap_or_default();
                info["window"] == false
            };
            if !anyway && !silent().await {
                return;
            }
            if let Err(e) = fetch(api, &chosen, &folder)
                .await
                .and_then(|file| play(&file))
            {
                log::warn!("{e:#}");
                if anyway {
                    link.post(Msg::Trouble(format!("{e:#}")));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    #[test]
    fn it_rings_once_until_the_session_is_seen() {
        let mut app = demo::app();
        app.ring_for(demo::here("config"));
        assert!(app.rung.contains(&demo::here("config")));
        app.quiet_bell();
        assert!(!app.rung.is_empty(), "it isn't on screen");
        app.open(demo::here("config"));
        app.quiet_bell();
        assert!(app.rung.is_empty());
        app.ring_for(demo::here("config"));
        assert!(app.rung.is_empty(), "not for what one looks at");
    }

    #[test]
    fn it_stays_silent_when_turned_off() {
        let mut app = demo::app();
        app.prefs.set("bellSound", json!(false));
        app.ring_for(demo::here("config"));
        assert!(app.rung.is_empty());
    }
}
