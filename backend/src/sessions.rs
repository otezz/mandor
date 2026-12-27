use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use memchr::{memchr, memmem::Finder, memrchr_iter};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

/// Newest transcripts to inspect. `cs` capped this at 120 for fzf speed, but the
/// GUI picker can afford more — the scan only reads each file's head, off-thread,
/// when the picker opens. Sessions older than the newest `SCAN_LIMIT` by mtime
/// won't appear (use the filter box to narrow what does).
const SCAN_LIMIT: usize = 500;
/// Max lines to scan per transcript. cwd + the first message sit at the very
/// top, but the session's display name (a `custom-title` entry) can be written
/// at any point — well past a small header — so we read further to catch it,
/// bounded to keep the off-thread picker scan snappy. Parsing is gated: past the
/// cwd+preview point we only parse the cheap `custom-title` lines.
const SCAN_LINES: usize = 20_000;
const PREVIEW_CHARS: usize = 100;
const READ_SIZE: usize = 64 * 1024;
const SCAN_THREADS: usize = 4;

/// Whether a line holds a text. A scan asks this of every line of every
/// transcript, so each text is prepared once.
macro_rules! holds {
    ($line:expr, $text:literal) => {{
        static TEXT: LazyLock<Finder<'static>> = LazyLock::new(|| Finder::new($text));
        TEXT.find($line.as_bytes()).is_some()
    }};
}

/// A pull request claude created/updated in this session (from a git tool's
/// `gitOperation.pr` record in the transcript).
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PrInfo {
    pr_number: u64,
    pr_url: String,
}

#[cfg(test)]
impl PrInfo {
    pub(crate) fn new(pr_number: u64, pr_url: String) -> Self {
        Self { pr_number, pr_url }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    id: String,
    cwd: String,
    preview: String,
    name: String, // the session's -n display name (customTitle), "" if none
    mtime: u64,
    pr: Option<PrInfo>,
}

struct Head {
    cwd: String,
    preview: String,
    name: String,
    pr: Option<PrInfo>,
    script_run: bool,
}

/// Discover resumable Claude sessions from the shared on-disk store
/// (`~/.claude/projects/**/*.jsonl`), newest first. Blocking fs work runs off
/// the main thread.
pub async fn list_sessions(profile_id: Option<String>) -> Result<Vec<SessionInfo>, String> {
    crate::task::spawn_blocking(move || scan_sessions(profile_id.as_deref()))
        .await
        .map_err(|e| e.to_string())
}

/// The transcript store for a profile (`<profile dir>/projects`) or the default
/// (`~/.claude/projects`). Claude writes `projects/` under `$CLAUDE_CONFIG_DIR`,
/// so a profile's sessions live under its own dir — mirror that here.
fn projects_dir(profile_id: Option<&str>) -> Option<PathBuf> {
    if let Some(dir) = profile_id
        .filter(|p| !p.is_empty())
        .and_then(crate::pty::profile_dir)
    {
        return Some(dir.join("projects"));
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".claude").join("projects"))
}

fn scan_sessions(profile_id: Option<&str>) -> Vec<SessionInfo> {
    let Some(projects) = projects_dir(profile_id) else {
        return Vec::new();
    };

    // (mtime, path) for every transcript, at most one dir deep like `cs`.
    let mut files: Vec<(u64, PathBuf)> = Vec::new();
    if let Ok(dirs) = std::fs::read_dir(&projects) {
        for dir in dirs.flatten() {
            if let Ok(entries) = std::fs::read_dir(dir.path()) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                        continue;
                    }
                    files.push((mtime_secs(&entry), path));
                }
            }
        }
    }

    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files.truncate(SCAN_LIMIT);
    forget_heads_except(&projects, &files.iter().map(|(_, p)| p.as_path()).collect());

    let heads = transcript_heads(&files);
    let mut out = Vec::new();
    for ((mtime, path), head) in files.into_iter().zip(heads) {
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(h) = head.filter(|h| !h.script_run) else {
            continue;
        };
        out.push(SessionInfo {
            id: id.to_string(),
            cwd: h.cwd,
            preview: h.preview,
            name: h.name,
            mtime,
            pr: h.pr,
        });
    }
    out
}

fn mtime_secs(entry: &std::fs::DirEntry) -> u64 {
    entry
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// When something was last said in each session (epoch ms). Blocking.
pub(crate) fn last_said(ids: &[String], profile_id: Option<&str>) -> HashMap<String, u64> {
    projects_dir(profile_id)
        .map(|dir| last_said_in(&dir, ids))
        .unwrap_or_default()
}

fn last_said_in(projects: &Path, ids: &[String]) -> HashMap<String, u64> {
    let wanted: HashSet<String> = ids.iter().map(|id| format!("{id}.jsonl")).collect();
    let mut out = HashMap::new();
    for dir in std::fs::read_dir(projects).into_iter().flatten().flatten() {
        for entry in std::fs::read_dir(dir.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|n| wanted.contains(*n)) else {
                continue;
            };
            let id = name.trim_end_matches(".jsonl").to_string();
            let at = said_at(&entry.path()).unwrap_or_else(|| mtime_secs(&entry) * 1000);
            let newest = out.entry(id).or_insert(at);
            *newest = (*newest).max(at);
        }
    }
    out
}

/// How much of a transcript's end is searched for its last message.
const TAIL_FIRST: u64 = 64 * 1024;
const TAIL_MOST: u64 = 16 * 1024 * 1024;

struct Said {
    len: u64,
    modified: Option<SystemTime>,
    at: Option<u64>,
}

/// The last message's time of each transcript, until the file changes.
static SAID: LazyLock<Mutex<HashMap<PathBuf, Said>>> = LazyLock::new(Default::default);

/// When a transcript's last message was written (epoch ms). The file's own time
/// won't do: claude also writes to it when a session is only resumed.
fn said_at(path: &Path) -> Option<u64> {
    let meta = std::fs::metadata(path).ok()?;
    let (len, modified) = (meta.len(), meta.modified().ok());
    let known = |said: &HashMap<PathBuf, Said>| {
        let s = said.get(path)?;
        (s.len == len && s.modified == modified).then_some(s.at)
    };
    if let Some(at) = known(&SAID.lock().unwrap_or_else(PoisonError::into_inner)) {
        return at;
    }
    let at = read_said_at(path, len);
    let said = Said { len, modified, at };
    SAID.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(path.to_path_buf(), said);
    at
}

fn read_said_at(path: &Path, len: u64) -> Option<u64> {
    let mut file = File::open(path).ok()?;
    let mut size = TAIL_FIRST;
    loop {
        let from = len.saturating_sub(size);
        file.seek(SeekFrom::Start(from)).ok()?;
        let mut tail = Vec::new();
        (&mut file).take(len - from).read_to_end(&mut tail).ok()?;
        // A line whose start is cut off doesn't parse.
        let at = tail.rsplit(|&b| b == b'\n').find_map(message_time);
        if at.is_some() || from == 0 || size >= TAIL_MOST {
            return at;
        }
        size *= 4;
    }
}

/// The time of a line that is a message, but none of those that claude adds by
/// itself when it resumes a session.
fn message_time(line: &[u8]) -> Option<u64> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Line<'a> {
        r#type: Option<&'a str>,
        timestamp: Option<&'a str>,
        #[serde(default)]
        is_meta: bool,
        message: Option<Message>,
    }
    #[derive(Deserialize)]
    struct Message {
        model: Option<String>,
    }
    let line: Line = serde_json::from_slice(line).ok()?;
    let by_itself = line.is_meta
        || line
            .message
            .is_some_and(|m| m.model.as_deref() == Some("<synthetic>"));
    if by_itself || !matches!(line.r#type, Some("user" | "assistant")) {
        return None;
    }
    let at = OffsetDateTime::parse(line.timestamp?, &Rfc3339).ok()?;
    u64::try_from(at.unix_timestamp_nanos() / 1_000_000).ok()
}

/// The same, wherever the transcript is.
pub(crate) fn pr_of(id: &str, profile_id: Option<&str>) -> Option<PrInfo> {
    transcript_head(&find_transcript(id, profile_id)?)?.pr
}

/// Blocking body of `session_cwd`.
pub fn last_session_cwd(id: &str, profile_id: Option<&str>) -> Option<String> {
    find_transcript(id, profile_id)
        .as_deref()
        .and_then(last_cwd)
}

/// `(resume, session_id)` to start a session with. A session claude never
/// saved (no message was sent yet) has no transcript, and `--resume` on it
/// exits at once, so it starts fresh under the same id instead.
pub(crate) fn resume_or_fresh(
    resume: Option<String>,
    session_id: Option<String>,
    profile_id: Option<&str>,
) -> (Option<String>, Option<String>) {
    start_args(resume, session_id, projects_dir(profile_id).as_deref())
}

fn start_args(
    resume: Option<String>,
    session_id: Option<String>,
    projects: Option<&Path>,
) -> (Option<String>, Option<String>) {
    match resume {
        Some(id) if projects.is_some_and(|p| never_saved(p, &id)) => (None, Some(id)),
        resume => (resume, session_id),
    }
}

/// True only when the store reads fine and has no transcript for `id`; an id
/// that isn't a session id, or a store that can't be read, isn't taken as
/// never saved.
fn never_saved(projects: &Path, id: &str) -> bool {
    is_session_id(id) && projects.is_dir() && find_in(projects, id).is_none()
}

fn is_session_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

pub(crate) fn find_transcript(id: &str, profile_id: Option<&str>) -> Option<PathBuf> {
    // A session id is a UUID; refuse anything else before it reaches a path.
    if !is_session_id(id) {
        return None;
    }
    find_in(&projects_dir(profile_id)?, id)
}

/// By id across every project dir: a `-w` session's transcript lives under its
/// worktree's path, not the folder it started in.
fn find_in(projects: &Path, id: &str) -> Option<PathBuf> {
    let name = format!("{id}.jsonl");
    std::fs::read_dir(projects)
        .ok()?
        .flatten()
        .map(|dir| dir.path().join(&name))
        .find(|p| p.is_file())
}

/// The last `cwd` in a transcript, reading only its tail — transcripts run to
/// many MB, and every entry carries the cwd at the time it was written.
pub(crate) fn last_cwd(path: &Path) -> Option<String> {
    read_tail(path, 256 * 1024)?.lines().rev().find_map(|line| {
        let entry = serde_json::from_str::<Value>(line).ok()?;
        let cwd = entry.get("cwd")?.as_str()?;
        (!cwd.is_empty()).then(|| cwd.to_string())
    })
}

fn read_tail(path: &Path, bytes: u64) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(bytes))).ok()?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).ok()?;
    Some(String::from_utf8_lossy(&tail).into_owned())
}

/// Calls `take` with the lines of a file's first `until` bytes, the last one
/// first, until it breaks. What a chat needs is near the end, and a transcript
/// can run past 100 MB. A line that `until` cuts through is left out.
pub(crate) fn lines_back(path: &Path, until: u64, mut take: impl FnMut(&[u8]) -> ControlFlow<()>) {
    let Ok(mut file) = File::open(path) else {
        return;
    };
    let mut read = |from: u64, bytes: &mut [u8]| {
        file.seek(SeekFrom::Start(from))
            .and_then(|_| file.read_exact(bytes))
            .is_ok()
    };
    let mut next = [0];
    let mut cut = read(until, &mut next) && next[0] != b'\n';
    let Ok(len) = std::fs::metadata(path).map(|m| m.len()) else {
        return;
    };
    let mut at = until.min(len);
    let mut size = BACK_FIRST;
    // From `at` on, up to the end of the line that is there.
    let mut rest = Vec::new();
    while at > 0 {
        let more = size.min(at);
        at -= more;
        let mut buf = vec![0; more as usize];
        if !read(at, &mut buf) {
            return;
        }
        let Some(first) = memchr(b'\n', &buf) else {
            // Longer steps keep a very long line from being copied many times.
            size *= 2;
            buf.append(&mut rest);
            rest = buf;
            continue;
        };
        let mut end = buf.len();
        for newline in memrchr_iter(b'\n', &buf) {
            let line = &buf[newline + 1..end];
            end = newline;
            let whole;
            let line = if rest.is_empty() {
                line
            } else {
                whole = [line, &std::mem::take(&mut rest)].concat();
                &whole
            };
            if !std::mem::take(&mut cut) && take(line).is_break() {
                return;
            }
        }
        buf.truncate(first);
        rest = buf;
    }
    if !cut {
        let _ = take(&rest);
    }
}

const BACK_FIRST: u64 = 256 * 1024;

/// Blocking: reads the transcript from disk.
pub fn transcript_tail(id: &str, profile_id: Option<&str>, max_chars: usize) -> Option<String> {
    let path = find_transcript(id, profile_id)?;
    Some(conversation_tail(
        &read_tail(&path, 1024 * 1024)?,
        max_chars,
    ))
}

fn conversation_tail(jsonl: &str, max_chars: usize) -> String {
    let mut messages: Vec<String> = jsonl.lines().filter_map(entry_text).collect();
    let mut used = 0;
    let mut keep = 0;
    for m in messages.iter().rev() {
        used += m.chars().count() + 2;
        if used > max_chars && keep > 0 {
            break;
        }
        keep += 1;
    }
    let mut tail = messages.split_off(messages.len() - keep).join("\n\n");
    if tail.chars().count() > max_chars {
        let skip = tail.chars().count() - max_chars;
        tail = tail.chars().skip(skip).collect();
    }
    tail
}

/// One transcript line as "user: ..." / "claude: ...", skipping tool results,
/// command and system envelopes, and anything that isn't a message.
fn entry_text(line: &str) -> Option<String> {
    let entry = serde_json::from_str::<Value>(line).ok()?;
    let who = match entry.get("type")?.as_str()? {
        "user" => "user",
        "assistant" => "claude",
        _ => return None,
    };
    let content = entry.get("message")?.get("content")?;
    let parts: Vec<String> = match content {
        Value::String(text) => vec![text.clone()],
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| match b.get("type")?.as_str()? {
                "text" => Some(b.get("text")?.as_str()?.to_string()),
                "tool_use" => Some(format!("[used {}]", b.get("name")?.as_str()?)),
                _ => None,
            })
            .collect(),
        _ => return None,
    };
    let text = parts.join("\n");
    let text = text.trim();
    (!text.is_empty() && !text.starts_with('<')).then(|| format!("{who}: {text}"))
}

/// How far a transcript has been read for its cwd, first real user message, and
/// the session's display name (`customTitle`, set via `-n` and stored on
/// `custom-title` entries). cwd + preview are near the top; the name can appear
/// much later, so we scan on (bounded by `SCAN_LINES`) and keep the last name
/// seen (the current one). Skips command/system-reminder/bash envelope messages,
/// like `cs`'s jq filter. Parsing is gated: once cwd+preview are known we only
/// parse the cheap `custom-title` lines, so unnamed sessions cost little beyond
/// the head.
#[derive(Default)]
struct HeadScan {
    len: u64,
    modified: Option<SystemTime>,
    offset: u64,
    lines: usize,
    cwd: Option<String>,
    preview: Option<String>,
    name: String,
    pr: Option<PrInfo>,
    by_sdk: bool,
    by_person: bool,
}

/// Every scanned transcript, so a repeat scan only reads what was appended
/// since: transcripts are append-only, and re-reading them all took most of a
/// second on every picker open.
static HEADS: LazyLock<Mutex<HashMap<PathBuf, HeadScan>>> = LazyLock::new(Default::default);

fn transcript_head(path: &Path) -> Option<Head> {
    let meta = std::fs::metadata(path).ok()?;
    let (len, modified) = (meta.len(), meta.modified().ok());
    // Taken out while the file is read, so others needn't wait for that.
    let heads = || HEADS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut scan = heads().remove(path).unwrap_or_default();
    if len < scan.len || (len == scan.len && modified != scan.modified) {
        scan = HeadScan::default();
    }
    if len != scan.len || modified != scan.modified {
        scan.len = len;
        scan.modified = modified;
        scan.read_on(path);
    }
    let head = scan.head();
    heads().insert(path.to_path_buf(), scan);
    head
}

/// `transcript_head` of each file, in the same order.
fn transcript_heads(files: &[(u64, PathBuf)]) -> Vec<Option<Head>> {
    let next = AtomicUsize::new(0);
    let some = || {
        let mut out = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some((_, path)) = files.get(i) else {
                return out;
            };
            out.push((i, transcript_head(path)));
        }
    };
    let mut heads: Vec<_> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..SCAN_THREADS).map(|_| s.spawn(some)).collect();
        let done = threads.into_iter().map(|t| t.join().expect("a scan"));
        done.flatten().collect()
    });
    heads.sort_by_key(|(i, _)| *i);
    heads.into_iter().map(|(_, head)| head).collect()
}

/// Drop cached scans of `projects` transcripts no longer among `keep`.
fn forget_heads_except(projects: &Path, keep: &HashSet<&Path>) {
    HEADS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|p, _| !p.starts_with(projects) || keep.contains(p.as_path()));
}

impl HeadScan {
    fn head(&self) -> Option<Head> {
        Some(Head {
            cwd: self.cwd.clone()?,
            preview: self.preview.clone()?,
            name: self.name.clone(),
            pr: self.pr.clone(),
            script_run: self.by_sdk && !self.by_person && self.name.is_empty(),
        })
    }

    /// Scripts run claude the way the chat view does, but without Mandor's tools, which
    /// claude lists near the top of the transcript.
    fn note_origin(&mut self, line: &str) {
        if !self.by_person {
            self.by_sdk = self.by_sdk || holds!(line, "\"entrypoint\":\"sdk-");
            self.by_person =
                holds!(line, "\"entrypoint\":\"cli\"") || holds!(line, "mcp__mandor__");
        }
    }

    /// Reads complete lines from `offset`; a half-written last line waits for
    /// the next scan.
    fn read_on(&mut self, path: &Path) {
        let Ok(mut file) = File::open(path) else {
            return;
        };
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut reader = BufReader::with_capacity(READ_SIZE, file);
        let mut buf = Vec::new();
        while self.lines < SCAN_LINES {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(n) if n > 0 && buf.ends_with(b"\n") => {
                    self.offset += n as u64;
                    self.lines += 1;
                }
                _ => break,
            }
            if let Ok(line) = std::str::from_utf8(&buf) {
                self.take(line);
            }
        }
    }

    fn take(&mut self, line: &str) {
        self.note_origin(line);
        let need_meta = self.cwd.is_none() || self.preview.is_none();
        let is_title = holds!(line, "\"type\":\"custom-title\"");
        // A git tool result records a PR under toolUseResult.gitOperation.pr.
        let is_git = holds!(line, "\"gitOperation\"");
        if !need_meta && !is_title && !is_git {
            return;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if is_git {
            if let Some(p) = entry.pointer("/toolUseResult/gitOperation/pr") {
                if let (Some(number), Some(url)) = (
                    p.get("number").and_then(Value::as_u64),
                    p.get("url").and_then(Value::as_str),
                ) {
                    self.pr = Some(PrInfo {
                        pr_number: number,
                        pr_url: url.to_string(),
                    }); // last one wins (most recent PR action)
                }
            }
            return;
        }
        if is_title {
            if let Some(t) = entry.get("customTitle").and_then(Value::as_str) {
                let t = t.trim();
                if !t.is_empty() {
                    self.name = t.to_string();
                }
            }
            return;
        }
        if self.cwd.is_none() {
            if let Some(c) = entry.get("cwd").and_then(Value::as_str) {
                if !c.is_empty() {
                    self.cwd = Some(c.to_string());
                }
            }
        }
        if self.preview.is_none() && entry.get("type").and_then(Value::as_str) == Some("user") {
            if let Some(text) = user_text(&entry) {
                self.preview = Some(text);
            }
        }
    }
}

/// Extract displayable text from a user message, or None for envelope-only
/// messages (slash commands, local-command output, system reminders).
fn user_text(entry: &Value) -> Option<String> {
    let content = entry.get("message")?.get("content")?;
    let raw = match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .find(|p| p.get("type").and_then(Value::as_str) == Some("text"))
            .and_then(|p| p.get("text").and_then(Value::as_str))
            .unwrap_or("")
            .to_string(),
        _ => return None,
    };
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("<command-")
        || trimmed.starts_with("<local-command-")
        || trimmed.starts_with("<system-reminder>")
        || trimmed.starts_with("<bash-")
    {
        return None;
    }
    let one_line = trimmed.replace(['\n', '\t'], " ");
    Some(one_line.chars().take(PREVIEW_CHARS).collect())
}

#[cfg(test)]
mod tests {
    use super::{
        conversation_tail, find_transcript, forget_heads_except, last_cwd, last_said_in,
        lines_back, said_at, start_args, transcript_head, transcript_heads, BACK_FIRST, HEADS,
    };
    use std::io::Write;

    fn transcript(name: &str, body: &str) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("mandor-test-{}-{name}.jsonl", std::process::id()));
        std::fs::File::create(&path)
            .unwrap()
            .write_all(body.as_bytes())
            .unwrap();
        path
    }

    #[test]
    fn last_cwd_takes_the_latest_entry() {
        let p = transcript(
            "latest",
            "{\"cwd\":\"/repo\",\"type\":\"user\"}\n\
             {\"type\":\"custom-title\",\"customTitle\":\"x\"}\n\
             {\"cwd\":\"/repo/.claude/worktrees/feat\",\"type\":\"assistant\"}\n\
             {\"type\":\"summary\"}\n",
        );
        assert_eq!(
            last_cwd(&p).as_deref(),
            Some("/repo/.claude/worktrees/feat")
        );
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn last_cwd_reads_only_the_tail_of_a_large_transcript() {
        // Old cwd far outside the tail window, new one at the end; the tail
        // starts mid-line, which must be skipped rather than break parsing.
        let filler = format!("{{\"type\":\"x\",\"pad\":\"{}\"}}\n", "a".repeat(1000));
        let mut body = String::from("{\"cwd\":\"/old\"}\n");
        for _ in 0..400 {
            body.push_str(&filler);
        }
        body.push_str("{\"cwd\":\"/new\"}\n");
        let p = transcript("large", &body);
        assert_eq!(last_cwd(&p).as_deref(), Some("/new"));
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn lines_come_last_first_up_to_where_reading_ends() {
        use std::ops::ControlFlow;
        let back = |path: &std::path::Path, until: u64, most: usize| {
            let mut got = Vec::new();
            lines_back(path, until, |line| {
                got.push(String::from_utf8(line.to_vec()).unwrap());
                match got.len() == most {
                    true => ControlFlow::Break(()),
                    false => ControlFlow::Continue(()),
                }
            });
            got
        };
        let step = BACK_FIRST as usize;
        for long in [0, 1, step - 1, step, step + 1, step * 3 + 7, step * 9] {
            let long = "x".repeat(long);
            let p = transcript("back", &format!("one\n{long}\n\nlast\nhalf"));
            let len = std::fs::metadata(&p).unwrap().len();
            let all = ["half", "last", "", &long, "one"];
            assert_eq!(back(&p, u64::MAX, 9), all);
            assert_eq!(back(&p, len, 9), all);
            assert_eq!(back(&p, len, 2), all[..2]);
            assert_eq!(back(&p, len - 1, 9), all[1..], "cut within a line");
            // With and without the newline that ends "last".
            assert_eq!(back(&p, len - 5, 9), all[1..]);
            assert_eq!(back(&p, len - 6, 9), all[2..]);
            assert_eq!(back(&p, 3, 9), ["one"]);
            assert!(back(&p, 2, 9).is_empty());
            std::fs::remove_file(p).unwrap();
        }
        let whole = transcript("back-whole", "a\nb\n");
        assert_eq!(back(&whole, u64::MAX, 9), ["", "b", "a"]);
        std::fs::remove_file(whole).unwrap();
        assert!(back(std::path::Path::new("/nonexistent/x"), 9, 9).is_empty());
    }

    #[test]
    fn last_cwd_none_without_any_cwd() {
        let p = transcript("none", "{\"type\":\"summary\"}\nnot json\n");
        assert_eq!(last_cwd(&p), None);
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn find_transcript_rejects_non_uuid_ids() {
        for id in ["", "../etc/passwd", "a/b", "abc.jsonl", "x y"] {
            assert_eq!(find_transcript(id, None), None, "id {id:?}");
        }
    }

    #[test]
    fn conversation_tail_keeps_messages_and_skips_noise() {
        let jsonl = [
            r#"{"type":"user","message":{"role":"user","content":"fix the bug"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Looking."},{"type":"tool_use","name":"Read","input":{}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"file body"}]}}"#,
            r#"{"type":"user","message":{"content":"<command-name>/clear</command-name>"}}"#,
            r#"{"type":"custom-title","customTitle":"x"}"#,
            r#"not json"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Fixed it."}]}}"#,
        ]
        .join("\n");
        assert_eq!(
            conversation_tail(&jsonl, 10_000),
            "user: fix the bug\n\nclaude: Looking.\n[used Read]\n\nclaude: Fixed it."
        );
    }

    #[test]
    fn conversation_tail_keeps_the_newest_messages_within_the_limit() {
        let jsonl = [
            r#"{"type":"user","message":{"content":"first message"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"second"}]}}"#,
        ]
        .join("\n");
        assert_eq!(conversation_tail(&jsonl, 20), "claude: second");
        // A single message longer than the limit keeps its end.
        assert_eq!(conversation_tail(&jsonl, 6), "second");
        assert_eq!(conversation_tail("", 100), "");
    }

    #[test]
    fn last_said_finds_wanted_ids_across_project_dirs() {
        let root = std::env::temp_dir().join(format!("mandor-said-{}", std::process::id()));
        for dir in ["-repo-a", "-repo-b"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join("-repo-a").join("aaa.jsonl"), "{}").unwrap();
        std::fs::write(root.join("-repo-b").join("bbb.jsonl"), "{}").unwrap();
        std::fs::write(root.join("-repo-b").join("ccc.jsonl"), "{}").unwrap();
        std::fs::write(root.join("-repo-b").join("aaa.txt"), "{}").unwrap();

        let ids = ["aaa", "bbb", "missing"].map(String::from);
        let got = last_said_in(&root, &ids);
        let mut keys: Vec<_> = got.keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["aaa", "bbb"]);
        // Without any message, the file's own time.
        assert!(got.values().all(|&t| t > 1_700_000_000_000));
        assert!(last_said_in(&root.join("nope"), &ids).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resuming_a_session_says_nothing() {
        let path = std::env::temp_dir().join(format!("mandor-resumed-{}", std::process::id()));
        let line = |kind: &str, day: u32, more: &str| {
            format!(r#"{{"type":"{kind}","timestamp":"2026-11-{day}T09:15:00.250Z"{more}}}"#)
        };
        let filler = format!(r#"{{"type":"mode","x":"{}"}}"#, "x".repeat(100_000));
        let resumed = [
            line("assistant", 10, r#","message":{"model":"m","content":[]}"#),
            line(
                "user",
                20,
                r#","isMeta":true,"message":{"content":"Continue"}"#,
            ),
            line("assistant", 20, r#","message":{"model":"<synthetic>"}"#),
            line("system", 20, ""),
            filler,
        ];
        std::fs::write(&path, resumed.join("\n") + "\n").unwrap();
        assert_eq!(said_at(&path), Some(1_794_302_100_250));

        let asked = line("user", 11, r#","message":{"content":"More"}"#);
        std::fs::write(&path, format!("{}\n{asked}\n", resumed.join("\n"))).unwrap();
        assert_eq!(said_at(&path), Some(1_794_302_100_250 + 86_400_000));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn resume_starts_fresh_only_when_no_transcript_exists() {
        let projects =
            std::env::temp_dir().join(format!("mandor-test-{}-projects", std::process::id()));
        let saved = "11111111-2222-4333-8444-555555555555";
        let unsaved = "99999999-2222-4333-8444-555555555555";
        std::fs::create_dir_all(projects.join("-repo-.claude-worktrees-feat")).unwrap();
        std::fs::write(
            projects
                .join("-repo-.claude-worktrees-feat")
                .join(format!("{saved}.jsonl")),
            "{}\n",
        )
        .unwrap();
        let start =
            |resume: &str, p: Option<&std::path::Path>| start_args(Some(resume.into()), None, p);

        assert_eq!(start(saved, Some(&projects)), (Some(saved.into()), None));
        assert_eq!(
            start(unsaved, Some(&projects)),
            (None, Some(unsaved.into()))
        );
        // Not a session id, or no readable store: resume as asked.
        assert_eq!(
            start("my-name", Some(&projects)),
            (Some("my-name".into()), None)
        );
        let gone = projects.join("missing");
        assert_eq!(start(unsaved, Some(&gone)), (Some(unsaved.into()), None));
        assert_eq!(start(unsaved, None), (Some(unsaved.into()), None));
        // A fresh start passes through untouched.
        assert_eq!(
            start_args(None, Some(unsaved.into()), Some(&projects)),
            (None, Some(unsaved.into()))
        );

        std::fs::remove_dir_all(projects).unwrap();
    }

    fn append(path: &std::path::Path, text: &str) {
        std::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }

    const HEAD: &str = concat!(
        r#"{"type":"user","cwd":"/work/a","message":{"content":"first ask"}}"#,
        "\n"
    );

    #[test]
    fn a_grown_transcript_is_read_on_from_where_it_stopped() {
        let path = transcript("head-grow", HEAD);
        let h = transcript_head(&path).unwrap();
        assert_eq!(
            (h.cwd.as_str(), h.preview.as_str(), h.name.as_str()),
            ("/work/a", "first ask", "")
        );

        append(
            &path,
            "{\"type\":\"custom-title\",\"customTitle\":\"named\"}\n",
        );
        assert_eq!(transcript_head(&path).unwrap().name, "named");
        let offset = HEADS.lock().unwrap()[&path].offset;
        assert_eq!(offset, std::fs::metadata(&path).unwrap().len());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn only_an_unnamed_run_of_a_script_is_taken_for_one() {
        let sdk = HEAD.replace("{\"type\"", "{\"entrypoint\":\"sdk-cli\",\"type\"");
        let is_script = |name: &str, body: &str| {
            let path = transcript(name, body);
            let script_run = transcript_head(&path).unwrap().script_run;
            std::fs::remove_file(path).unwrap();
            script_run
        };
        assert!(is_script("origin-script", &sdk));
        assert!(!is_script("origin-unknown", HEAD));
        let named = "{\"type\":\"custom-title\",\"customTitle\":\"mine\"}\n";
        assert!(!is_script("origin-named", &format!("{sdk}{named}")));
        let tools = "{\"type\":\"attachment\",\"addedNames\":[\"mcp__mandor__send_message\"]}\n";
        assert!(!is_script("origin-mandor", &format!("{sdk}{tools}")));
        let typed = "{\"type\":\"user\",\"entrypoint\":\"cli\"}\n";
        assert!(!is_script("origin-continued", &format!("{sdk}{typed}")));
    }

    #[test]
    fn heads_come_back_in_the_order_of_their_files() {
        let file = |i: u64| {
            let body = HEAD.replace("first ask", &format!("ask {i}"));
            (i, transcript(&format!("head-order-{i}"), &body))
        };
        let mut files: Vec<_> = (0..40).map(file).collect();
        std::fs::remove_file(&files[7].1).unwrap();
        let heads = transcript_heads(&files);
        assert_eq!(heads.len(), 40);
        assert!(heads[7].is_none());
        files.remove(7);
        for (i, path) in files {
            assert_eq!(
                heads[i as usize].as_ref().unwrap().preview,
                format!("ask {i}")
            );
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn a_half_written_line_waits_for_the_rest() {
        let path = transcript("head-partial", HEAD);
        append(&path, "{\"type\":\"custom-title\",\"customT");
        assert_eq!(transcript_head(&path).unwrap().name, "");

        append(&path, "itle\":\"later\"}\n");
        assert_eq!(transcript_head(&path).unwrap().name, "later");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_shrunk_transcript_is_read_again_from_the_top() {
        let path = transcript("head-shrink", HEAD);
        append(
            &path,
            "{\"type\":\"custom-title\",\"customTitle\":\"old\"}\n",
        );
        assert_eq!(transcript_head(&path).unwrap().name, "old");

        std::fs::write(
            &path,
            r#"{"type":"user","cwd":"/work/b","message":{"content":"new"}}
"#,
        )
        .unwrap();
        let h = transcript_head(&path).unwrap();
        assert_eq!(
            (h.cwd.as_str(), h.preview.as_str(), h.name.as_str()),
            ("/work/b", "new", "")
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn cached_scans_of_dropped_transcripts_are_forgotten() {
        let projects = std::env::temp_dir().join(format!("mandor-heads-{}", std::process::id()));
        std::fs::create_dir_all(&projects).unwrap();
        let (kept, dropped) = (projects.join("kept.jsonl"), projects.join("dropped.jsonl"));
        std::fs::write(&kept, HEAD).unwrap();
        std::fs::write(&dropped, HEAD).unwrap();
        transcript_head(&kept).unwrap();
        transcript_head(&dropped).unwrap();
        let elsewhere = transcript("head-elsewhere", HEAD);
        transcript_head(&elsewhere).unwrap();

        forget_heads_except(&projects, &[kept.as_path()].into_iter().collect());
        let heads = HEADS.lock().unwrap();
        assert!(heads.contains_key(&kept));
        assert!(!heads.contains_key(&dropped));
        assert!(
            heads.contains_key(&elsewhere),
            "other stores are left alone"
        );
        drop(heads);
        std::fs::remove_dir_all(projects).unwrap();
        std::fs::remove_file(elsewhere).unwrap();
    }

    #[test]
    #[ignore = "times a scan of the real ~/.claude/projects store"]
    fn bench_scan_sessions() {
        for i in 1..=3 {
            let t = std::time::Instant::now();
            let n = super::scan_sessions(None).len();
            eprintln!("scan #{i}: {n} sessions in {:?}", t.elapsed());
        }
    }
}
