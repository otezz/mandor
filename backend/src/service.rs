//! Mandor as a service of the user's systemd: one owner for the backend, whether it starts with
//! the computer or with the window. On a Mac, a login item starts it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

pub const UNIT: &str = "mandor.service";
/// Set in the unit.
const MARK: &str = "MANDOR_SERVICE";

static THIS: AtomicBool = AtomicBool::new(false);

/// Whether this process is the service's. Its sessions mustn't take themselves for it.
/// Called before there are threads, as it changes the environment.
pub fn notice() {
    THIS.store(std::env::var_os(MARK).is_some(), Ordering::Relaxed);
    std::env::remove_var(MARK);
    if is_a_trial(cfg!(debug_assertions), own_data()) {
        std::env::set_var("DISABLE_AUTOUPDATER", "1");
    }
}

/// One whose claude mustn't update itself: that puts the update in XDG_DATA_HOME, but points
/// the user's own ~/.local/bin/claude at it.
fn is_a_trial(debug: bool, own_data: bool) -> bool {
    debug || !own_data
}

pub fn is_this() -> bool {
    THIS.load(Ordering::Relaxed)
}

fn systemctl(args: &[&str]) -> Result<String, String> {
    run(Command::new("systemctl").arg("--user").args(args))
}

fn run(command: &mut Command) -> Result<String, String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let out = command.stdin(Stdio::null()).output();
    let out = out.map_err(|e| format!("{name}: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let why = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    Err(if why.is_empty() {
        format!("{name} failed")
    } else {
        why
    })
}

/// A Mandor with other data, as for a test, is none of the service's business.
pub fn own_data() -> bool {
    let usual = std::env::home_dir().map(|h| h.join(".local/share"));
    let set = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty());
    set.is_none_or(|d| Some(PathBuf::from(d)) == usual)
}

fn there() -> bool {
    cfg!(target_os = "linux") && own_data() && systemctl(&["cat", UNIT]).is_ok()
}

/// Starts it as the service; false where there is none.
pub fn start() -> Result<bool, String> {
    if !there() {
        return Ok(false);
    }
    // One that failed too often stays down otherwise.
    let _ = systemctl(&["reset-failed", UNIT]);
    systemctl(&["start", UNIT]).map(|_| true)
}

pub fn restart() -> Result<(), String> {
    systemctl(&["--no-block", "restart", UNIT]).map(drop)
}

fn unit(program: &Path) -> String {
    let program = program.to_string_lossy();
    let program = program.replace('\\', "\\\\").replace('"', "\\\"");
    let program = program.replace('%', "%%").replace('$', "$$");
    include_str!("../../package/linux/mandor.service")
        .replace("/usr/bin/mandor", &format!("\"{program}\""))
}

/// Whether it starts with the computer; `None` where that can't be set.
pub fn at_boot() -> Option<bool> {
    if cfg!(target_os = "macos") {
        return Some(starts_at_login(&login_items()?));
    }
    if !cfg!(target_os = "linux") || !own_data() {
        return None;
    }
    let state = Command::new("systemctl")
        .args(["--user", "is-enabled", UNIT])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    Some(state.status.success())
}

/// What runs now stays as it is.
pub fn set_at_boot(on: bool) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        let items = login_items().ok_or("there is no home folder")?;
        return set_login_item(&items, on);
    }
    if !cfg!(target_os = "linux") || !own_data() {
        return Err("this can't be set here".into());
    }
    if !on {
        return if there() {
            systemctl(&["disable", UNIT]).map(drop)
        } else {
            Ok(())
        };
    }
    if !there() {
        let program = crate::restart::own_program().map_err(|e| e.to_string())?;
        let folder = config_folder().ok_or("there is no home folder")?;
        write(&folder.join("systemd/user").join(UNIT), &unit(&program))?;
        systemctl(&["daemon-reload"])?;
    }
    systemctl(&["enable", UNIT])?;
    leave_autostart();
    // Without this the user's services start when the user logs in.
    run(Command::new("loginctl").arg("enable-linger"))
        .map_err(|e| format!("it starts when you log in, not before: {e}"))?;
    Ok(())
}

/// How Mandor started at login before; it would open the window as well.
fn leave_autostart() {
    if let Some(folder) = config_folder() {
        let _ = std::fs::remove_file(folder.join("autostart/Mandor.desktop"));
    }
}

fn config_folder() -> Option<PathBuf> {
    let set = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let set = set.filter(|p| p.is_absolute());
    set.or_else(|| Some(std::env::home_dir()?.join(".config")))
}

fn write(file: &Path, words: &str) -> Result<(), String> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    std::fs::write(file, words).map_err(|e| format!("{}: {e}", file.display()))
}

fn login_items() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join("Library/LaunchAgents"))
}

const LOGIN_ITEM: &str = "com.otezz.mandor.plist";
/// From before 0.13. It starts this one as well, so it counts, but both together would start two.
const OLDER_LOGIN_ITEM: &str = "Mandor.plist";

fn starts_at_login(items: &Path) -> bool {
    [LOGIN_ITEM, OLDER_LOGIN_ITEM]
        .iter()
        .any(|name| items.join(name).is_file())
}

/// Only the file: loading it would start a second one, and unloading it end this one.
fn set_login_item(items: &Path, on: bool) -> Result<(), String> {
    let remove = |name| match std::fs::remove_file(items.join(name)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    };
    if on {
        let program = crate::restart::own_program().map_err(|e| e.to_string())?;
        write(&items.join(LOGIN_ITEM), &plist(&program))?;
    } else {
        remove(LOGIN_ITEM)?;
    }
    remove(OLDER_LOGIN_ITEM)
}

fn plist(program: &Path) -> String {
    let program = program.to_string_lossy().replace('&', "&amp;");
    let program = program.replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.otezz.mandor</string>
    <key>ProgramArguments</key>
    <array>
        <string>{program}</string>
        <string>serve</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#
    )
}

/// What a session needs of the desktop. A service that started before the login has none of it.
const OF_THE_DESKTOP: [&str; 6] = [
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_TYPE",
    "SSH_AUTH_SOCK",
];

/// What the desktop has told systemd since this service started, for a new session.
pub fn desktop_env() -> Vec<(String, String)> {
    if !is_this() || std::env::var_os("SSH_AUTH_SOCK").is_some() && has_display() {
        return Vec::new();
    }
    let known = systemctl(&["show-environment"]).unwrap_or_default();
    missing(&known, |name| std::env::var_os(name).is_some())
}

fn has_display() -> bool {
    ["WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .any(|v| std::env::var_os(v).is_some())
}

fn missing(known: &str, has: impl Fn(&str) -> bool) -> Vec<(String, String)> {
    let vars = known.lines().filter_map(|l| l.split_once('='));
    vars.filter(|(name, _)| OF_THE_DESKTOP.contains(name) && !has(name))
        // systemd quotes a value with odd characters for a shell; those are left out.
        .filter(|(_, value)| !value.starts_with("$'"))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// A command for a program with a window. It isn't to end with this service, and gets the
/// desktop's environment from systemd.
pub fn apart(program: &str) -> Command {
    apart_with(program, None)
}

/// The same, with a variable more in its environment.
pub fn apart_with(program: &str, set: Option<(&str, &str)>) -> Command {
    let mut command = match is_this() {
        true => as_a_unit(program, set.map(|(name, _)| name)),
        false => Command::new(program),
    };
    command.envs(set);
    command
}

/// `passed` is a variable of the command's own environment that the program gets too.
fn as_a_unit(program: &str, passed: Option<&str>) -> Command {
    let mut command = Command::new("systemd-run");
    command.args(["--user", "--quiet", "--collect", "--same-dir"]);
    // Zed's command, for one, starts the editor and ends, which would take the editor along.
    command.arg("--property=KillMode=process");
    if let Some(path) = std::env::var_os("PATH") {
        let mut set = std::ffi::OsString::from("--setenv=PATH=");
        set.push(path);
        command.arg(set);
    }
    if let Some(name) = passed {
        command.arg(format!("--setenv={name}"));
    }
    command.arg("--").arg(program);
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_installed_mandor_lets_claude_update() {
        assert!(!is_a_trial(false, true));
        assert!(is_a_trial(true, true) && is_a_trial(false, false));
    }

    #[test]
    fn a_session_gets_what_the_desktop_added_later() {
        let known = "HOME=/home/me\nWAYLAND_DISPLAY=wayland-0\nDISPLAY=:0\nSSH_AUTH_SOCK=$'a b'\n\
                     XDG_CURRENT_DESKTOP=GNOME\n";
        let new = missing(known, |name| name == "DISPLAY");
        let new: Vec<_> = new.iter().map(|(n, v)| format!("{n}={v}")).collect();
        assert_eq!(
            new,
            ["WAYLAND_DISPLAY=wayland-0", "XDG_CURRENT_DESKTOP=GNOME"]
        );
    }

    #[test]
    fn the_unit_names_the_program() {
        let own = unit(Path::new("/opt/my apps/100%/mandor"));
        assert!(own.contains("\nExecStart=\"/opt/my apps/100%%/mandor\" serve\n"));
        assert!(own.contains(&format!("\nEnvironment={MARK}=1\n")));
    }

    #[test]
    fn the_login_item_names_the_program() {
        let item = plist(Path::new("/Applications/A & B.app/mandor"));
        assert!(item.contains("<string>/Applications/A &amp; B.app/mandor</string>"));
    }

    #[test]
    fn the_login_item_takes_the_place_of_the_older_one() {
        let items = std::env::temp_dir().join(format!("mandor-login-{}", std::process::id()));
        std::fs::create_dir_all(&items).unwrap();
        let there = |name: &str| items.join(name).is_file();
        assert!(!starts_at_login(&items));
        std::fs::write(items.join(OLDER_LOGIN_ITEM), "").unwrap();
        assert!(starts_at_login(&items));
        set_login_item(&items, true).unwrap();
        assert!(there(LOGIN_ITEM) && !there(OLDER_LOGIN_ITEM) && starts_at_login(&items));
        std::fs::write(items.join(OLDER_LOGIN_ITEM), "").unwrap();
        set_login_item(&items, false).unwrap();
        assert!(!starts_at_login(&items));
        set_login_item(&items, false).unwrap();
        std::fs::remove_dir_all(&items).unwrap();
    }

    #[test]
    fn programs_start_directly_without_the_service() {
        assert_eq!(apart("code").get_program(), "code");
        assert!(desktop_env().is_empty());
    }

    #[test]
    fn what_a_launcher_started_outlives_it() {
        let command = as_a_unit("zed", None);
        let args: Vec<_> = command.get_args().collect();
        assert!(args.contains(&"--property=KillMode=process".as_ref()));
        assert_eq!(args[args.len() - 2..], ["--", "zed"]);
    }

    #[test]
    fn a_variable_is_passed_on_before_the_program() {
        let command = as_a_unit("zed", Some("TOKEN"));
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args[args.len() - 3..], ["--setenv=TOKEN", "--", "zed"]);
    }
}
