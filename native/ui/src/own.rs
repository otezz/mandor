//! The Mandor on this computer: whether it runs, and starting it.
//!
//! `MANDOR_PROGRAM` names another program than the installed one.

use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};

use crate::api::access;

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
    let beside = std::env::current_exe().ok();
    let beside = beside.map(|own| own.with_file_name("mandor"));
    beside
        .into_iter()
        .chain([PathBuf::from(known)])
        .chain(on_path)
        .find(|p| p.is_file())
}

/// Whether something answers at `url`, an address of this computer.
fn answers(url: &str) -> bool {
    let place = url.trim_start_matches("http://").trim_end_matches('/');
    let found = place.to_socket_addrs().ok().and_then(|mut a| a.next());
    found.is_some_and(|at| TcpStream::connect_timeout(&at, Duration::from_secs(2)).is_ok())
}

pub fn is_reachable() -> bool {
    access(env).is_ok_and(|(url, _)| answers(&url))
}

/// Starts Mandor so that it outlives this program. Nothing happens when it runs already.
pub fn start() -> Result<()> {
    let program = program().context("Mandor isn't installed on this computer")?;
    let mut command = Command::new(&program);
    command.arg("start");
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
    // It ends once Mandor runs, and somebody has to notice.
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
