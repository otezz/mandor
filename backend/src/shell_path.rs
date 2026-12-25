//! The PATH of the user's shell, for a Mandor that wasn't started from one.

use std::path::PathBuf;

/// Cache file for the resolved login-shell PATH (see `ensure_tools_on_path`), under
/// the platform cache dir, like `incognito_base`.
fn shell_path_cache() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let cache = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library").join("Caches"));
    #[cfg(not(target_os = "macos"))]
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")));
    cache.map(|c| c.join("mandor").join("shell-path"))
}

/// Ask the user's login shell for its PATH. Uses an *interactive* login shell
/// (`-lic`) so entries added in `~/.zshrc`/`~/.bashrc` (version managers (nvm,
/// cargo), `~/.local/bin`, etc.) are included; a non-interactive shell misses
/// them. That makes this SLOW (~1s with a heavy rc), so its result is cached.
fn probe_shell_path() -> String {
    use std::process::{Command, Stdio};
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    // Markers isolate PATH from any banner an interactive rc file might print.
    Command::new(&shell)
        .args(["-lic", "printf __MP__%s__MP__ \"$PATH\""])
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .and_then(|s| {
            let start = s.find("__MP__")? + 6;
            let end = s[start..].find("__MP__")? + start;
            Some(s[start..end].to_string())
        })
        .unwrap_or_default()
}

/// Merge a probed shell PATH with a few common user bin dirs and the current PATH
/// (de-duplicated) and set it on this process, so spawned children (the `claude`
/// PTY) resolve tools the same as an interactive terminal.
fn apply_resolved_path(shell_path: &str) {
    use std::collections::HashSet;
    let home = std::env::var("HOME").unwrap_or_default();
    let current = std::env::var("PATH").unwrap_or_default();
    let extras = [
        format!("{home}/.local/bin"),
        format!("{home}/.bun/bin"),
        format!("{home}/.npm-global/bin"),
        "/usr/local/bin".to_string(),
    ];
    let mut seen = HashSet::new();
    let mut parts = Vec::new();
    for p in shell_path
        .split(':')
        .map(str::to_string)
        .chain(extras)
        .chain(current.split(':').map(str::to_string))
    {
        if !p.is_empty() && seen.insert(p.clone()) {
            parts.push(p);
        }
    }
    if !parts.is_empty() {
        std::env::set_var("PATH", parts.join(":"));
    }
}

/// GUI launches (from a .desktop entry) don't inherit the shell's PATH, so tools
/// installed under e.g. ~/.local/bin (`claude`) or version managers aren't found
/// and spawning fails with "No such file or directory". Resolve the login shell's
/// PATH and merge it into this process.
///
/// Probing the shell is slow (~1s with a heavy interactive rc) and it ran on the
/// main thread *before* the UI, so every launch stalled. The probe's result is now
/// cached: after the first launch the cached PATH is applied instantly, and the
/// cache is refreshed in the background (a file write only, never touching this
/// process's env, so no cross-thread `set_var`) when it's more than a day old.
pub fn ensure_tools_on_path() {
    let cache = shell_path_cache();

    // Fast path: apply the cached PATH without waiting on the login shell.
    if let Some(path) = cache.as_ref().filter(|p| p.exists()) {
        if let Ok(sp) = std::fs::read_to_string(path) {
            apply_resolved_path(&sp);
            let stale = std::fs::metadata(path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .map_or(true, |age| age.as_secs() > 24 * 60 * 60);
            if stale {
                let path = path.clone();
                std::thread::spawn(move || write_shell_path_cache(&path, &probe_shell_path()));
            }
            return;
        }
    }

    // First launch (no cache): probe synchronously so the first session resolves
    // tools, then cache the result for subsequent launches.
    let sp = probe_shell_path();
    apply_resolved_path(&sp);
    if let Some(path) = cache {
        write_shell_path_cache(&path, &sp);
    }
}

fn write_shell_path_cache(path: &std::path::Path, shell_path: &str) {
    if shell_path.is_empty() {
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, shell_path);
}
