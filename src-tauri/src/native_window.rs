//! The window of `native/`, which takes the place of the one in `ui/` where it is installed
//! beside this program. It comes in through remote access, so without that the old one is shown.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const NAME: &str = "mandor-native";

/// Asks for the window in `ui/` all the same.
pub const OLD_WINDOW: &str = "--old-window";

pub fn program() -> Option<PathBuf> {
    let own = std::env::current_exe().ok()?;
    beside(&own, crate::store::get_remote_config().enabled)
}

fn beside(own: &Path, reachable: bool) -> Option<PathBuf> {
    let native = own.with_file_name(NAME);
    (reachable && native.is_file()).then_some(native)
}

/// Opens it, or brings it to the front: there is one at a time.
pub fn show(program: &Path) {
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    match command.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => eprintln!("[mandor] can't open {}: {e}", program.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_the_one_beside_this_program_and_needs_remote_access() {
        let dir = std::env::temp_dir().join(format!("mandor-native-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // How Linux names a running program that an update has replaced.
        let own = dir.join("mandor (deleted)");
        assert_eq!(beside(&own, true), None);
        std::fs::write(dir.join(NAME), "").unwrap();
        assert_eq!(beside(&own, true), Some(dir.join(NAME)));
        assert_eq!(beside(&own, false), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
