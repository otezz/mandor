//! The editors, terminals and browser of this computer, which sessions' folders open in.

use std::path::PathBuf;

use crate::app::App;
use crate::chat::ChatState;

/// Open an http(s) URL in the default browser (used for a session's PR link).
pub fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("refusing to open non-http url".into());
    }
    #[cfg(target_os = "linux")]
    let mut cmd = {
        let mut c = crate::service::apart("xdg-open");
        c.arg(&url);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(&url);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        // `start` is a cmd builtin; the empty "" is the window-title arg it expects.
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", "", &url]);
        c
    };
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Opens the window at `link`, or brings the one there is to the front: it gets what a second
/// start was given. `token` is the desktop's leave to come to the front.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn open_window(
    window: &std::path::Path,
    link: Option<String>,
    token: Option<String>,
) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    const TOKEN: &str = "XDG_ACTIVATION_TOKEN";
    let program = window.to_str().ok_or("the window's path isn't text")?;
    let token = token.as_deref().map(|t| (TOKEN, t));
    let mut cmd = crate::service::apart_with(program, token);
    if token.is_none() {
        // One that Mandor itself was started with is used up.
        cmd.env_remove(TOKEN);
    }
    let child = cmd
        .args(link)
        .env_remove("DESKTOP_STARTUP_ID")
        // Ctrl+C in Mandor's terminal isn't for the window.
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("couldn't run `{program}`: {e}"))?;
    reap_in_background(child);
    Ok(())
}

/// GUI editors whose CLI opens a folder passed as its last argument.
const KNOWN_EDITORS: &[(&str, &str)] = &[
    ("VS Code", "code"),
    ("VS Code Insiders", "code-insiders"),
    ("VSCodium", "codium"),
    ("Cursor", "cursor"),
    ("Windsurf", "windsurf"),
    ("Zed", "zed"),
    ("Zed", "zeditor"), // the name some Linux distros package it under
    ("Sublime Text", "subl"),
    ("IntelliJ IDEA", "idea"),
    ("WebStorm", "webstorm"),
    ("PyCharm", "pycharm"),
    ("PhpStorm", "phpstorm"),
    ("GoLand", "goland"),
    ("RustRover", "rustrover"),
    ("Rider", "rider"),
    ("CLion", "clion"),
];

#[derive(serde::Serialize)]
pub struct Editor {
    name: &'static str,
    command: &'static str,
    /// A `data:` URL; none where the app's icon can't be found.
    icon: Option<String>,
}

fn with_icons(apps: Vec<Editor>) -> Vec<Editor> {
    #[cfg(target_os = "linux")]
    {
        let dirs = crate::appicon::data_dirs();
        return apps
            .into_iter()
            .map(|a| Editor {
                icon: crate::appicon::icon_for(a.command, &dirs),
                ..a
            })
            .collect();
    }
    #[allow(unreachable_code)]
    apps
}

/// The known editors installed here, for the "Open in editor" dropdown.
pub async fn detect_editors() -> Vec<Editor> {
    crate::task::spawn_blocking(|| with_icons(installed_editors(&path_dirs())))
        .await
        .unwrap_or_default()
}

fn installed_editors(dirs: &[PathBuf]) -> Vec<Editor> {
    let mut found: Vec<Editor> = Vec::new();
    for &(name, command) in KNOWN_EDITORS {
        if found.iter().any(|e| e.name == name) {
            continue;
        }
        if dirs.iter().any(|d| is_program(d, command)) {
            found.push(Editor {
                name,
                command,
                icon: None,
            });
        }
    }
    // Without the optional `code` CLI, launch_editor still opens the app bundle.
    #[cfg(target_os = "macos")]
    if !found.iter().any(|e| e.command == "code")
        && std::path::Path::new("/Applications/Visual Studio Code.app").exists()
    {
        found.insert(
            0,
            Editor {
                name: "VS Code",
                command: "code",
                icon: None,
            },
        );
    }
    found
}

fn is_program(dir: &std::path::Path, name: &str) -> bool {
    #[cfg(target_os = "windows")]
    return ["exe", "cmd", "bat"]
        .iter()
        .any(|ext| dir.join(format!("{name}.{ext}")).is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(dir.join(name))
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
}

/// `editor` is a command line such as `code`, `cursor` or `zed -n`; the folder is
/// appended as the last argument. Blank means `code`.
fn launch_editor(path: &str, editor: Option<String>) -> Result<(), String> {
    if !std::path::Path::new(path).is_dir() {
        return Err(format!("folder not found: {path}"));
    }
    let editor = editor
        .filter(|e| !e.trim().is_empty())
        .unwrap_or_else(|| "code".into());
    let mut words = shell_words::split(&editor).map_err(|e| format!("editor command: {e}"))?;
    if words.is_empty() {
        return Err("editor command is empty".into());
    }
    let program = words.remove(0);
    // Windows editor launchers are .cmd shims, which only cmd can run.
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", &program]);
        c
    };
    #[cfg(not(target_os = "windows"))]
    let mut cmd = crate::service::apart(&program);
    cmd.args(&words)
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let child = match cmd.spawn() {
        Ok(child) => child,
        // VS Code's `code` CLI is an optional extra install on macOS.
        #[cfg(target_os = "macos")]
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && program == "code" => {
            let status = std::process::Command::new("open")
                .args(["-a", "Visual Studio Code", path])
                .status()
                .map_err(|e| format!("couldn't open VS Code: {e}"))?;
            return if status.success() {
                Ok(())
            } else {
                Err("VS Code isn't installed; set your editor in Settings".into())
            };
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("editor command `{program}` not found on PATH"));
        }
        Err(e) => return Err(format!("couldn't run `{program}`: {e}")),
    };
    reap_in_background(child);
    Ok(())
}

// Reap a launched app once it exits (editor CLIs return quickly) so it doesn't
// linger as a zombie for the life of Mandor.
fn reap_in_background(mut child: std::process::Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

/// `terminal` is a command line in which `{path}` stands for the folder, which is
/// also the working directory, so a terminal without a directory flag still lands
/// there. Blank means the first detected terminal.
fn launch_any_terminal(path: &str, terminal: Option<String>) -> Result<(), String> {
    let terminal = match terminal.filter(|t| !t.trim().is_empty()) {
        Some(t) => t,
        None => installed_terminals(&path_dirs())
            .first()
            .map(|t| t.command.to_string())
            .ok_or("no terminal found; set one in Settings")?,
    };
    launch_terminal(path, &terminal)
}

/// Open the folder a session works in, `with` the "editor" or the "terminal"
/// from the settings: a client names no command of its own to run.
pub async fn open_session_folder(
    app: App,
    profile_id: Option<String>,
    id: String,
    with: String,
) -> Result<(), String> {
    crate::task::spawn_blocking(move || {
        let profile = profile_id.as_deref();
        let path = app
            .state::<ChatState>()
            .folder(&id)
            .or_else(|| crate::sessions::last_session_cwd(&id, profile))
            .or_else(|| {
                let (_, entries) = crate::mcp::gather(&app, profile);
                entries.into_iter().find(|e| e.id == id)?.folder
            })
            .ok_or("no such session")?;
        let store = crate::store::read(app.state(), profile.unwrap_or(""));
        let command = |key: &str| store["settings"][key].as_str().map(str::to_string);
        match with.as_str() {
            "editor" => launch_editor(&path, command("editorCommand")),
            "terminal" => launch_any_terminal(&path, command("terminalCommand")),
            _ => Err("with must be \"editor\" or \"terminal\"".into()),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(target_os = "linux")]
const KNOWN_TERMINALS: &[KnownTerminal] = &[
    // Separate process per window: a single-instance Ghostty ignores the flags.
    // An `initial-command` from the user's config may not care for the folder;
    // the empty one starts their shell.
    KnownTerminal::program(
        "Ghostty",
        "ghostty --gtk-single-instance=false --working-directory={path} --initial-command=",
    ),
    KnownTerminal::program("Ptyxis", "ptyxis --new-window --working-directory={path}"),
    KnownTerminal::program("GNOME Console", "kgx --working-directory={path}"),
    KnownTerminal::program(
        "GNOME Terminal",
        "gnome-terminal --working-directory={path}",
    ),
    KnownTerminal::program("Konsole", "konsole --workdir {path}"),
    KnownTerminal::program("kitty", "kitty --directory {path}"),
    KnownTerminal::program("Alacritty", "alacritty --working-directory {path}"),
    KnownTerminal::program("WezTerm", "wezterm start --cwd {path}"),
    KnownTerminal::program("foot", "foot --working-directory={path}"),
    KnownTerminal::program("Tilix", "tilix --working-directory={path}"),
    KnownTerminal::program("Terminator", "terminator --working-directory={path}"),
    KnownTerminal::program("Xfce Terminal", "xfce4-terminal --working-directory={path}"),
    KnownTerminal::program("XTerm", "xterm"),
];

#[cfg(target_os = "macos")]
const KNOWN_TERMINALS: &[KnownTerminal] = &[
    KnownTerminal::app(
        "Ghostty",
        "open -na Ghostty --args --working-directory={path} --initial-command=",
        "/Applications/Ghostty.app",
    ),
    KnownTerminal::app("iTerm", "open -a iTerm {path}", "/Applications/iTerm.app"),
    KnownTerminal::app(
        "WezTerm",
        "open -na WezTerm --args start --cwd {path}",
        "/Applications/WezTerm.app",
    ),
    KnownTerminal::app(
        "Terminal",
        "open -a Terminal {path}",
        "/System/Applications/Utilities/Terminal.app",
    ),
];

#[cfg(target_os = "windows")]
const KNOWN_TERMINALS: &[KnownTerminal] =
    &[KnownTerminal::program("Windows Terminal", "wt -d {path}")];

struct KnownTerminal {
    name: &'static str,
    command: &'static str,
    // macOS apps are found by bundle; everything else by its program on PATH.
    app_path: Option<&'static str>,
}

impl KnownTerminal {
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    const fn program(name: &'static str, command: &'static str) -> Self {
        Self {
            name,
            command,
            app_path: None,
        }
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    const fn app(name: &'static str, command: &'static str, app_path: &'static str) -> Self {
        Self {
            name,
            command,
            app_path: Some(app_path),
        }
    }
}

/// The known terminals installed here, for the "Open in terminal" dropdown.
pub async fn detect_terminals() -> Vec<Editor> {
    crate::task::spawn_blocking(|| with_icons(installed_terminals(&path_dirs())))
        .await
        .unwrap_or_default()
}

fn path_dirs() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).collect()
}

fn installed_terminals(dirs: &[PathBuf]) -> Vec<Editor> {
    KNOWN_TERMINALS
        .iter()
        .filter(|t| match t.app_path {
            Some(app) => std::path::Path::new(app).exists(),
            None => t
                .command
                .split_whitespace()
                .next()
                .is_some_and(|program| dirs.iter().any(|d| is_program(d, program))),
        })
        .map(|t| Editor {
            name: t.name,
            command: t.command,
            icon: None,
        })
        .collect()
}

/// Splits a terminal command line and puts the folder in place of `{path}`.
/// Substituted per word, after splitting, so a folder with spaces stays one
/// argument.
fn terminal_args(command: &str, path: &str) -> Result<Vec<String>, String> {
    let words = shell_words::split(command).map_err(|e| format!("terminal command: {e}"))?;
    if words.is_empty() {
        return Err("terminal command is empty".into());
    }
    Ok(words.iter().map(|w| w.replace("{path}", path)).collect())
}

fn launch_terminal(path: &str, terminal: &str) -> Result<(), String> {
    if !std::path::Path::new(path).is_dir() {
        return Err(format!("folder not found: {path}"));
    }
    let mut words = terminal_args(terminal, path)?;
    let program = words.remove(0);
    let child = crate::service::apart(&program)
        .args(&words)
        .current_dir(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                format!("terminal command `{program}` not found on PATH")
            }
            _ => format!("couldn't run `{program}`: {e}"),
        })?;
    reap_in_background(child);
    Ok(())
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use super::installed_terminals;
    use super::{installed_editors, launch_editor, terminal_args};

    fn tmp() -> String {
        std::env::temp_dir().to_string_lossy().into_owned()
    }

    #[test]
    #[cfg(unix)]
    fn detects_executable_editors_once_per_name() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("mandor-editors-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let make = |name: &str, mode: u32| {
            let p = dir.join(name);
            std::fs::write(&p, "").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        make("zed", 0o755);
        make("zeditor", 0o755);
        make("cursor", 0o644); // not executable
        make("unrelated", 0o755);
        std::fs::create_dir(dir.join("subl")).unwrap(); // a directory, not a program
        let found = installed_editors(std::slice::from_ref(&dir));
        let _ = std::fs::remove_dir_all(&dir);
        let names: Vec<_> = found.iter().map(|e| (e.name, e.command)).collect();
        #[cfg(not(target_os = "macos"))]
        assert_eq!(names, [("Zed", "zed")]);
        #[cfg(target_os = "macos")]
        assert!(names.contains(&("Zed", "zed")) && !names.contains(&("Zed", "zeditor")));
    }

    #[test]
    fn terminal_path_stays_one_argument() {
        let args = terminal_args("ghostty --working-directory={path}", "/tmp/a b").unwrap();
        assert_eq!(args, ["ghostty", "--working-directory=/tmp/a b"]);
        let args = terminal_args("konsole --workdir {path}", "/tmp/a b").unwrap();
        assert_eq!(args, ["konsole", "--workdir", "/tmp/a b"]);
        assert_eq!(terminal_args("xterm", "/x").unwrap(), ["xterm"]);
        assert!(terminal_args("  ", "/x").is_err());
        assert!(terminal_args("\"open", "/x").is_err());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn detects_terminals_by_their_program() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("mandor-terms-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["ptyxis", "ghostty"] {
            let p = dir.join(name);
            std::fs::write(&p, "").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let found = installed_terminals(std::slice::from_ref(&dir));
        let _ = std::fs::remove_dir_all(&dir);
        let names: Vec<_> = found.iter().map(|t| t.name).collect();
        assert_eq!(names, ["Ghostty", "Ptyxis"]); // table order, not PATH order
    }

    #[test]
    #[cfg(unix)]
    fn terminal_starts_in_the_folder() {
        let dir = std::env::temp_dir().join(format!("mandor-term cwd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        // Records both the working directory and the substituted argument.
        super::launch_terminal(&path, "sh -c 'pwd > out; echo \"$0\" >> out' {path}").unwrap();
        let out = dir.join("out");
        let mut text = String::new();
        for _ in 0..50 {
            text = std::fs::read_to_string(&out).unwrap_or_default();
            if text.lines().count() == 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = std::fs::remove_dir_all(&dir);
        let real = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text:?}");
        assert!(
            lines[0].starts_with(real.to_str().unwrap())
                && lines[0].ends_with(&*dir.file_name().unwrap().to_string_lossy())
        );
        assert_eq!(lines[1], path);
    }

    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn the_window_gets_the_link_as_one_argument_and_the_token() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("mandor-window {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let window = dir.join("window");
        let script = "#!/bin/sh\ncd \"${0%/*}\"\n\
                      echo \"$#|$1|$XDG_ACTIVATION_TOKEN\" > new && mv new out\n";
        std::fs::write(&window, script).unwrap();
        std::fs::set_permissions(&window, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = dir.join("out");
        let started = |link: Option<&str>, token: Option<&str>| {
            let _ = std::fs::remove_file(&out);
            super::open_window(&window, link.map(Into::into), token.map(Into::into)).unwrap();
            for _ in 0..100 {
                if let Ok(text) = std::fs::read_to_string(&out) {
                    return text;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            String::new()
        };
        let odd = "mandor://session/a b;$(c)";
        assert_eq!(started(Some(odd), Some("t1")), format!("1|{odd}|t1\n"));
        assert_eq!(started(None, None), "0||\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn terminal_reports_unknown_command() {
        let err = super::launch_terminal(&tmp(), "mandor-no-such-term {path}").unwrap_err();
        assert!(err.contains("`mandor-no-such-term` not found"), "{err}");
    }

    #[test]
    fn editor_rejects_missing_folder() {
        let err = launch_editor("/definitely/not/a/folder", None).unwrap_err();
        assert!(err.contains("folder not found"), "{err}");
    }

    #[test]
    #[cfg(not(target_os = "windows"))] // there it runs via `cmd /C`
    fn editor_reports_unknown_command() {
        let err = launch_editor(&tmp(), Some("mandor-no-such-editor --flag".into())).unwrap_err();
        assert!(err.contains("`mandor-no-such-editor` not found"), "{err}");
    }

    #[test]
    fn editor_rejects_unbalanced_quotes() {
        let err = launch_editor(&tmp(), Some("\"unterminated".into())).unwrap_err();
        assert!(err.starts_with("editor command:"), "{err}");
    }
}
