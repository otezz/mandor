//! The Mandor on this computer: whether it runs, starting it, now or at login, and its own window.
//!
//! `MANDOR_PROGRAM` names another program than the installed one.

use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};

use crate::api::access;

/// Has Mandor run without the window of its own.
const NO_WINDOW: &str = "--headless";
/// Has it show that window rather than this one.
const OLD_WINDOW: &str = "--old-window";

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn program() -> Option<PathBuf> {
    if let Some(named) = env("MANDOR_PROGRAM") {
        return Some(named.into());
    }
    let known = if cfg!(target_os = "macos") {
        "/Applications/Mandor.app/Contents/MacOS/mandor"
    } else {
        "/usr/bin/mandor"
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let on_path = std::env::split_paths(&path).map(|dir| dir.join("mandor"));
    [PathBuf::from(known)]
        .into_iter()
        .chain(on_path)
        .find(|p| p.is_file())
}

/// Whether something answers at `url`, an address of this computer.
fn answers(url: &str) -> bool {
    let place = url.trim_start_matches("http://").trim_end_matches('/');
    let found = place.to_socket_addrs().ok().and_then(|mut a| a.next());
    found.is_some_and(|at| TcpStream::connect_timeout(&at, Duration::from_secs(2)).is_ok())
}

/// It could be running and not be reachable; starting it again does nothing then.
pub fn is_reachable() -> bool {
    access(env).is_ok_and(|(url, _)| answers(&url))
}

/// Starts Mandor so that it outlives this program.
pub fn start() -> Result<()> {
    launch(&[NO_WINDOW])
}

/// Shows Mandor's own window, starting Mandor when it doesn't run.
pub fn show_window() -> Result<()> {
    launch(&[OLD_WINDOW])
}

fn launch(args: &[&str]) -> Result<()> {
    let program = program().context("Mandor isn't installed on this computer")?;
    let mut command = Command::new(&program);
    command.args(args);
    command.stdin(Stdio::null());
    command.stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(home) = env("HOME") {
        command.current_dir(home);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command
        .spawn()
        .with_context(|| format!("can't start {}", program.display()))?;
    // One that finds Mandor running ends at once, and somebody has to notice.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// The file that starts Mandor at login, which Mandor's own window writes too.
fn login_file() -> Option<PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let config = env("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let config = config.or_else(|| Some(PathBuf::from(env("HOME")?).join(".config")))?;
    Some(config.join("autostart/Mandor.desktop"))
}

/// Whether Mandor starts at login without its window; `None` where that can't be set.
pub fn at_login() -> Option<bool> {
    let program = program()?;
    let entry = std::fs::read_to_string(login_file()?).unwrap_or_default();
    Some(starts_quietly(&entry, &program))
}

pub fn start_at_login(on: bool) -> Result<()> {
    let file = login_file().context("This computer can't do that")?;
    let program = program().context("Mandor isn't installed on this computer")?;
    set_login(&file, &program, on)
}

fn set_login(file: &Path, program: &Path, on: bool) -> Result<()> {
    if !on {
        return match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    Ok(std::fs::write(file, entry(program))?)
}

fn exec(program: &Path) -> String {
    let quoted = program.to_string_lossy();
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
    if quoted.chars().all(plain) {
        return format!("Exec={quoted} {NO_WINDOW}");
    }
    let mut safe = String::new();
    for c in quoted.chars() {
        match c {
            '"' | '`' | '$' => safe.extend(['\\', '\\', c]),
            '\\' => safe.push_str("\\\\\\\\"),
            '%' => safe.push_str("%%"),
            c => safe.push(c),
        }
    }
    format!("Exec=\"{safe}\" {NO_WINDOW}")
}

fn entry(program: &Path) -> String {
    let exec = exec(program);
    format!(
        "[Desktop Entry]\nType=Application\nVersion=1.0\nName=Mandor\n\
         Comment=Mandor startup script\n{exec}\nStartupNotify=false\nTerminal=false\n"
    )
}

fn starts_quietly(entry: &str, program: &Path) -> bool {
    let exec = exec(program);
    let has = |line: &str| entry.lines().any(|l| l.trim() == line);
    has(&exec) && !has("Hidden=true") && !has("X-GNOME-Autostart-enabled=false")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_an_entry_of_its_own_from_one_that_opens_the_window() {
        let program = Path::new("/usr/bin/mandor");
        let own = entry(program);
        assert!(own.contains("\nExec=/usr/bin/mandor --headless\n"));
        assert!(starts_quietly(&own, program));
        assert!(!starts_quietly(&own.replace(" --headless", ""), program));
        assert!(!starts_quietly(&format!("{own}Hidden=true\n"), program));
        assert!(!starts_quietly("", program));
    }

    #[test]
    fn the_entry_is_written_over_mandors_own_and_removed() {
        let folder = std::env::temp_dir().join(format!("mandor-login-{}", std::process::id()));
        let file = folder.join("autostart/Mandor.desktop");
        let program = Path::new("/usr/bin/mandor");
        set_login(&file, program, true).unwrap();
        std::fs::write(&file, "Exec=/usr/bin/mandor\n").unwrap();
        set_login(&file, program, true).unwrap();
        assert!(starts_quietly(
            &std::fs::read_to_string(&file).unwrap(),
            program
        ));
        set_login(&file, program, false).unwrap();
        set_login(&file, program, false).unwrap();
        assert!(!file.exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_program_in_an_odd_folder_is_quoted() {
        let line = exec(Path::new("/opt/my apps/100%/mandor"));
        assert_eq!(line, "Exec=\"/opt/my apps/100%%/mandor\" --headless");
    }

    #[test]
    fn something_that_listens_is_noticed() {
        let there = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", there.local_addr().unwrap());
        assert!(answers(&url));
        drop(there);
        assert!(!answers(&url));
        assert!(!answers("nowhere"));
    }
}
