//! Ending the backend, and starting the program that an update has put in its place.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::app::App;

/// The program file and its time when it was started. Installing an update replaces the
/// file while the old program goes on, so another time means that an update waits.
pub struct Program {
    exe: Option<PathBuf>,
    modified: Option<SystemTime>,
}

impl Default for Program {
    fn default() -> Self {
        let exe = std::env::current_exe().ok();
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

/// Ends every session's process and then this one.
pub fn quit(app: &App) -> ! {
    app.state::<crate::pty::PtyState>().kill_all();
    app.state::<crate::chat::ChatState>().kill_all();
    app.state::<crate::webeditor::WebEditor>().stop();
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
