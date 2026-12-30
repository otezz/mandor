//! Messages that wait in a claude's queue, kept on the disk until it takes them in. Its queue ends
//! with it and `--resume` doesn't bring it back, so what is still here then was not sent.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use memchr::memmem;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::App;
use crate::chat::{ChatImage, ChatState};
use crate::session_tools::blocking;

#[derive(Clone, Serialize, Deserialize)]
pub struct Message {
    pub uuid: String,
    pub text: String,
    #[serde(default)]
    pub images: Vec<ChatImage>,
    /// Ms since 1970, and never the same for two: it is their order.
    at: u64,
    /// Where in the transcript claude's part starts that could have taken it in.
    #[serde(default)]
    transcript_from: u64,
}

impl Message {
    pub fn new(uuid: String, text: String, images: Vec<ChatImage>, transcript_from: u64) -> Self {
        static LAST: Mutex<u64> = Mutex::new(0);
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        *last = crate::chat::now_ms().max(*last + 1);
        Self {
            uuid,
            text,
            images,
            at: *last,
            transcript_from,
        }
    }

    /// As clients show it: with the small pictures only.
    fn shown(&self) -> Value {
        let thumbs: Vec<_> = self.images.iter().map(|i| &i.thumb).collect();
        json!({ "uuid": self.uuid, "text": self.text, "images": thumbs, "at": self.at })
    }
}

/// The messages that are being sent, so that two clients can't send one twice.
#[derive(Default)]
pub struct OnTheWay(Mutex<HashSet<String>>);

/// Where a session's messages are kept, a file for each as pictures make them large.
pub fn folder(id: &str) -> Option<PathBuf> {
    let dir = crate::store::store_dir()?.parent()?.join("chat-unsent");
    crate::store::is_plain_name(id).then(|| dir.join(id))
}

fn file(folder: &Path, uuid: &str) -> Option<PathBuf> {
    crate::store::is_plain_name(uuid).then(|| folder.join(format!("{uuid}.json")))
}

/// A message that can't be kept is still sent.
pub fn keep(folder: Option<&Path>, message: &Message) {
    let Some(file) = folder.and_then(|f| file(f, &message.uuid)) else {
        return;
    };
    let write = || {
        std::fs::create_dir_all(file.parent().unwrap_or(Path::new("")))?;
        crate::store::write_private(&file, &serde_json::to_vec(message)?)
    };
    // The folder goes with its last message, which can be in between.
    if let Err(e) = write().or_else(|_| write()) {
        eprintln!("[mandor] can't keep a waiting message: {e}");
    }
}

pub fn is_kept(folder: Option<&Path>, uuid: &str) -> bool {
    folder
        .and_then(|f| file(f, uuid))
        .is_some_and(|f| f.exists())
}

pub fn drop_one(folder: Option<&Path>, uuid: &str) {
    let Some(folder) = folder else { return };
    if let Some(file) = file(folder, uuid) {
        let _ = std::fs::remove_file(file);
    }
    // Only goes when it is empty.
    let _ = std::fs::remove_dir(folder);
}

/// A closed session keeps nothing.
pub fn forget(id: &str) {
    if let Some(folder) = folder(id) {
        let _ = std::fs::remove_dir_all(folder);
    }
}

/// All that is kept, in order. What can't be read is left out.
fn read(folder: &Path) -> Vec<Message> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let files = files.map(|f| f.path());
    let files = files.filter(|p| p.extension().is_some_and(|e| e == "json"));
    let read = |p: PathBuf| serde_json::from_slice::<Message>(&std::fs::read(p).ok()?).ok();
    let mut all: Vec<_> = files.filter_map(read).collect();
    all.sort_by_key(|m| m.at);
    all
}

/// Those that the transcript says claude took in, or let go of, before it could tell.
fn settled(transcript: &Path, messages: &[Message]) -> HashSet<String> {
    let mut found = HashSet::new();
    let from = messages.iter().map(|m| m.transcript_from).min();
    let Ok(mut file) = File::open(transcript) else {
        return found;
    };
    if file.seek(SeekFrom::Start(from.unwrap_or(0))).is_err() {
        return found;
    }
    let mut lines = BufReader::new(file);
    let mut line = Vec::new();
    while lines.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        if memmem::find(&line, br#""operation":"enqueue""#).is_none() {
            let named = |m: &&Message| memmem::find(&line, m.uuid.as_bytes()).is_some();
            found.extend(messages.iter().filter(named).map(|m| m.uuid.clone()));
        }
        line.clear();
    }
    found
}

/// The session's messages that were not sent. One that waits in a running claude isn't among them.
fn left(app: &App, profile: Option<&str>, id: &str) -> Vec<Message> {
    let Some(folder) = folder(id) else {
        return Vec::new();
    };
    let mut all = read(&folder);
    if all.is_empty() {
        return all;
    }
    let waiting = app.state::<ChatState>().waiting_messages(id);
    // Looked for again: claude may have taken it in since the folder was read.
    all.retain(|m| !waiting.contains(&m.uuid) && is_kept(Some(&folder), &m.uuid));
    let transcript = crate::sessions::find_transcript(id, profile);
    let settled = transcript.map_or_else(HashSet::new, |t| settled(&t, &all));
    for uuid in &settled {
        drop_one(Some(&folder), uuid);
    }
    all.retain(|m| !settled.contains(&m.uuid));
    all
}

/// What clients are told of a session's unsent messages. Blocks on the disk.
pub fn shown(app: &App, profile: Option<&str>, id: &str) -> Vec<Value> {
    let left = left(app, profile, id);
    left.iter().map(Message::shown).collect()
}

fn tell(app: &App, profile: Option<&str>, id: &str) {
    let unsent = shown(app, profile, id);
    app.emit("chat-unsent", json!({ "id": id, "unsent": unsent }));
}

/// Sending `uuid` failed because claude ended, and whoever wrote it has it back.
pub fn returned(app: &App, profile: Option<&str>, id: &str, uuid: &str) {
    drop_one(folder(id).as_deref(), uuid);
    tell(app, profile, id);
}

/// Sends one message, if it is still unsent. Returns whether it was.
fn send_one(app: &App, profile: Option<&str>, id: &str, uuid: &str) -> Result<bool, String> {
    let on_the_way = &app.state::<OnTheWay>().0;
    let lock = || on_the_way.lock().map_err(|e| e.to_string());
    if !lock()?.insert(uuid.to_owned()) {
        return Ok(true);
    }
    let message = left(app, profile, id).into_iter().find(|m| m.uuid == uuid);
    let sent = match message {
        Some(message) => crate::chat::send_unsent(app, id, message).map(|()| true),
        None => Ok(false),
    };
    lock()?.remove(uuid);
    sent
}

/// Sends all of them, in order, to a session that runs.
pub fn send_all(app: &App, profile: Option<&str>, id: &str) -> Result<(), String> {
    let left = left(app, profile, id);
    if left.is_empty() {
        return Ok(());
    }
    let mut each = left.iter();
    let sent = each.try_for_each(|m| send_one(app, profile, id, &m.uuid).map(drop));
    tell(app, profile, id);
    sent
}

/// The user sends one after all, which starts the session if needed.
pub async fn chat_unsent_send(
    app: App,
    profile: Option<String>,
    id: String,
    uuid: String,
) -> Result<(), String> {
    crate::client_api::session_resume(app.clone(), profile.clone(), id.clone()).await?;
    blocking(move || {
        let profile = profile.as_deref();
        let sent = send_one(&app, profile, &id, &uuid);
        if sent == Ok(true) {
            crate::limits::forget(&app, profile, &id);
            crate::cut_off::forget(&app, profile, &id);
        }
        tell(&app, profile, &id);
        gone_unless(sent?)
    })
    .await
}

/// The user doesn't want it sent, or takes it back to edit.
pub async fn chat_unsent_remove(
    app: App,
    profile: Option<String>,
    id: String,
    uuid: String,
) -> Result<(), String> {
    blocking(move || {
        let profile = profile.as_deref();
        let there = left(&app, profile, &id).iter().any(|m| m.uuid == uuid);
        if there {
            drop_one(folder(&id).as_deref(), &uuid);
        }
        tell(&app, profile, &id);
        gone_unless(there)
    })
    .await
}

fn gone_unless(there: bool) -> Result<(), String> {
    let gone = || "that message was already sent or removed".to_string();
    there.then_some(()).ok_or_else(gone)
}

/// The full pictures of one of them.
pub fn images(id: &str, uuid: &str) -> Vec<ChatImage> {
    let all = folder(id).map_or_else(Vec::new, |f| read(&f));
    let one = all.into_iter().find(|m| m.uuid == uuid);
    one.map_or_else(Vec::new, |m| m.images)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let name = format!("mandor-unsent-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn message(uuid: &str, text: &str) -> Message {
        Message::new(uuid.into(), text.into(), Vec::new(), 0)
    }

    fn uuids(all: &[Message]) -> Vec<&str> {
        all.iter().map(|m| m.uuid.as_str()).collect()
    }

    #[test]
    fn messages_come_back_in_their_order_with_their_pictures() {
        let dir = scratch("order");
        let picture = ChatImage {
            media_type: "image/png".into(),
            data: "ZnVsbA==".into(),
            thumb: Some("c21hbGw=".into()),
        };
        let with_picture = Message::new("c".into(), String::new(), vec![picture], 7);
        for m in [&with_picture, &message("b", "same"), &message("a", "same")] {
            keep(Some(&dir), m);
        }
        let all = read(&dir);
        assert_eq!(uuids(&all), ["c", "b", "a"]);
        assert_eq!(all[0].images[0].data, "ZnVsbA==");
        assert_eq!(all[0].transcript_from, 7);
        let shown = all[0].shown();
        assert_eq!(shown["images"], json!(["c21hbGw="]));
        assert!(!shown.to_string().contains("ZnVsbA=="));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_damaged_file_hides_no_other_and_the_last_one_takes_the_folder() {
        let dir = scratch("damaged");
        keep(Some(&dir), &message("a", "one"));
        std::fs::write(dir.join("b.json"), "{\"uuid\":").unwrap();
        std::fs::write(dir.join("c.json.tmp"), "half").unwrap();
        assert_eq!(uuids(&read(&dir)), ["a"]);
        drop_one(Some(&dir), "a");
        assert!(dir.exists() && read(&dir).is_empty());
        std::fs::remove_file(dir.join("c.json.tmp")).unwrap();
        drop_one(Some(&dir), "b");
        assert!(!dir.exists());
    }

    #[test]
    fn what_cannot_be_kept_stops_nothing() {
        let dir = scratch("full");
        std::fs::write(&dir, "a file in the way").unwrap();
        keep(Some(&dir), &message("a", "one"));
        keep(None, &message("a", "one"));
        assert!(!is_kept(Some(&dir), "a"));
        std::fs::remove_file(&dir).unwrap();
    }

    #[test]
    fn names_that_lead_elsewhere_are_refused() {
        assert!(folder("../x").is_none() && folder("").is_none());
        assert!(file(Path::new("/tmp"), "../x").is_none());
    }

    #[test]
    fn the_transcript_tells_what_claude_took_in() {
        let path = scratch("transcript");
        let before = json!({"type": "user", "uuid": "early"}).to_string() + "\n";
        let lines = [
            json!({"type": "queue-operation", "operation": "enqueue", "commandUuid": "waits"}),
            json!({"type": "user", "uuid": "turn", "mergedSendUuids": ["merged", "turn"]}),
            json!({"type": "attachment", "attachment": {"type": "queued_command", "source_uuid": "during"}}),
            json!({"type": "queue-operation", "operation": "remove", "commandUuid": "withdrawn"}),
        ];
        let lines = lines.map(|l| l.to_string() + "\n").concat();
        std::fs::write(&path, before.clone() + &lines).unwrap();
        let names = ["early", "waits", "turn", "merged", "during", "withdrawn"];
        let mut all = names.map(|n| message(n, "x"));
        for m in &mut all {
            m.transcript_from = before.len() as u64;
        }
        let found = settled(&path, &all);
        let mut found: Vec<_> = found.iter().map(String::as_str).collect();
        found.sort_unstable();
        assert_eq!(found, ["during", "merged", "turn", "withdrawn"]);
        assert!(settled(Path::new("/nowhere"), &all).is_empty());
        std::fs::remove_file(&path).unwrap();
    }
}
