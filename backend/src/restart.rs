//! Ending the backend, and starting the program that an update has put in its place.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use serde_json::json;

use crate::app::App;
use crate::chat::ChatState;
use crate::pty::PtyState;
use crate::runtime::Status;

const LOOK_EVERY: Duration = Duration::from_secs(2);
/// Between two turns, as when one session answers another, nothing works for a moment.
const QUIET_FOR: Duration = Duration::from_secs(10);

/// This program's file, not a link that it was started by: its window lies beside the file.
/// Linux tells the file anyway.
pub fn own_program() -> std::io::Result<PathBuf> {
    let program = std::env::current_exe()?;
    Ok(program.canonicalize().unwrap_or(program))
}

/// The program file and its time when it was started. Installing an update replaces the
/// file while the old program goes on, so another time means that an update waits.
pub struct Program {
    exe: Option<PathBuf>,
    modified: Option<SystemTime>,
}

impl Default for Program {
    fn default() -> Self {
        let exe = own_program().ok();
        let modified = exe
            .as_ref()
            .and_then(|p| p.metadata().ok()?.modified().ok());
        Self { exe, modified }
    }
}

impl Program {
    /// Never while developing, where each build replaces it.
    pub async fn replaced(&self) -> bool {
        let (Some(exe), Some(then)) = (self.exe.clone(), self.modified) else {
            return false;
        };
        let now = move || exe.metadata().and_then(|m| m.modified()).ok();
        let now = crate::task::spawn_blocking(now).await.ok().flatten();
        // A package keeps the time of its build, which can be an earlier one.
        !cfg!(debug_assertions) && now.is_some_and(|now| now != then)
    }

    /// Asked for now, `current_exe` would name a replaced file "<path> (deleted)".
    fn path(&self) -> Option<PathBuf> {
        self.exe.clone().filter(|p| p.exists())
    }
}

/// Whether it restarts once that ends nobody's work.
#[derive(Default)]
pub struct WhenIdle {
    wanted: AtomicBool,
    /// So that the looking has one task, however often it is asked for.
    looking: AtomicBool,
    /// Done once by itself, so that a person can call it off.
    for_update: AtomicBool,
}

impl WhenIdle {
    pub fn wanted(&self) -> bool {
        self.wanted.load(Ordering::SeqCst)
    }
}

/// The live sessions that would lose something: work, an unanswered question, what claude
/// left running, or an incognito conversation.
pub fn in_the_way(app: &App) -> Vec<String> {
    let mut runtimes = app.state::<PtyState>().runtimes();
    runtimes.extend(app.state::<ChatState>().runtimes());
    let now = Instant::now();
    let loses = |(id, rt): &(String, crate::runtime::RuntimeHandle)| {
        app.state::<PtyState>().is_incognito(id)
            // One that can't be asked may be at work.
            || rt.lock().map_or(true, |mut rt| {
                loses_work(rt.status(now), rt.waiting(), rt.background_tasks())
            })
    };
    let busy = runtimes.into_iter().filter(loses);
    busy.map(|(id, _)| id).collect()
}

fn loses_work(status: Status, waiting: bool, background_tasks: usize) -> bool {
    status == Status::Working || waiting || background_tasks > 0
}

/// Nothing was in the way for long enough.
#[derive(Default)]
struct Quiet(Option<Instant>);

impl Quiet {
    fn is_enough(&mut self, busy: bool, now: Instant) -> bool {
        if busy {
            self.0 = None;
            return false;
        }
        now.duration_since(*self.0.get_or_insert(now)) >= QUIET_FOR
    }
}

pub fn when_idle(app: &App, on: bool) {
    let state = app.state::<WhenIdle>();
    if state.wanted.swap(on, Ordering::SeqCst) != on {
        app.emit("restart-when-idle", json!({ "on": on }));
    }
    if on && !state.looking.swap(true, Ordering::SeqCst) {
        crate::task::spawn(restart_once_idle(app.clone()));
    }
}

async fn restart_once_idle(app: App) {
    let state = app.state::<WhenIdle>();
    let mut quiet = Quiet::default();
    loop {
        if !state.wanted() {
            state.looking.store(false, Ordering::SeqCst);
            // It may have been asked for again just before that.
            if !state.wanted() || state.looking.swap(true, Ordering::SeqCst) {
                return;
            }
            quiet = Quiet::default();
        }
        if quiet.is_enough(!in_the_way(&app).is_empty(), Instant::now()) {
            let own = app.clone();
            let done = crate::task::spawn_blocking(move || restart(&own)).await;
            let Ok(Err(e)) = done else {
                return;
            };
            eprintln!("[mandor] can't restart: {e}");
            when_idle(&app, false);
            continue;
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
}

/// Restarts into an installed update by itself, where the settings say so.
pub async fn for_update(app: &App) {
    let state = app.state::<WhenIdle>();
    if state.for_update.load(Ordering::SeqCst) {
        return;
    }
    let store = crate::store::read(app.state(), "");
    if store["settings"]["updateWhenIdle"] == true && app.state::<Program>().replaced().await {
        state.for_update.store(true, Ordering::SeqCst);
        when_idle(app, true);
    }
}

/// Ends every session's process and then this one.
pub fn quit(app: &App) -> ! {
    app.state::<PtyState>().kill_all();
    app.state::<ChatState>().kill_all();
    std::process::exit(0)
}

pub fn restart(app: &App) -> Result<(), String> {
    if crate::service::is_this() {
        return crate::service::restart();
    }
    let exe = app.state::<Program>().path();
    let exe = exe.ok_or("the program file is gone")?;
    start_after_this(exe).map_err(|e| format!("can't start it again: {e}"))?;
    quit(app)
}

/// The new one needs the port and the lock of this one, so a shell waits for this to end.
#[cfg(unix)]
fn start_after_this(exe: PathBuf) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let wait = format!(
        "i=0; while kill -0 {} 2>/dev/null && [ $i -lt 150 ]; do sleep 0.1; i=$((i+1)); done; \
         exec \"$0\" \"$@\"",
        std::process::id()
    );
    Command::new("sh")
        .args(["-c", &wait])
        .arg(exe)
        .args(std::env::args_os().skip(1))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
}

#[cfg(not(unix))]
fn start_after_this(_: PathBuf) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_session_that_would_lose_something_is_in_the_way() {
        assert!(loses_work(Status::Working, false, 0));
        assert!(loses_work(Status::Idle, true, 0));
        assert!(loses_work(Status::Idle, false, 1));
        assert!(!loses_work(Status::Idle, false, 0));
        assert!(!loses_work(Status::NeedsAttention, false, 0));
        assert!(in_the_way(&App::default()).is_empty());
    }

    #[test]
    fn a_pause_between_turns_is_not_enough() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut quiet = Quiet::default();
        assert!(!quiet.is_enough(false, at(0)));
        assert!(!quiet.is_enough(false, at(9)));
        assert!(!quiet.is_enough(true, at(10)));
        assert!(!quiet.is_enough(false, at(11)));
        assert!(!quiet.is_enough(false, at(20)));
        assert!(quiet.is_enough(false, at(21)));
    }
}
