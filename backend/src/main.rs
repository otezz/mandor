//! Mandor's backend, and the commands that start and stop it. Its window (`native/`), the page a
//! browser gets and the phones are all clients of its API, see docs/api.md.

mod app;
#[cfg(target_os = "linux")]
mod appicon;
mod backend;
mod chat;
mod cli;
mod client_api;
mod client_store;
mod compaction;
mod cut_off;
mod files;
mod limits;
mod machine_link;
mod machines;
mod mcp;
mod notifier;
mod older;
mod outbox;
mod page;
mod programs;
mod pty;
mod pull_requests;
mod push;
mod qr;
mod restart;
mod runtime;
mod service;
mod session_tools;
mod sessions;
#[cfg(unix)]
mod shell_path;
mod store;
mod task;
mod unsent;
mod version;
mod webserver;
mod worktree;

fn main() -> std::process::ExitCode {
    // glibc gives each thread that allocates its own 64 MB malloc arena, and the
    // many runtime and session threads left about 200 MB of mostly empty arenas
    // after a day. Two arenas cut that to about 80 MB. Runs before any thread
    // starts; MALLOC_ARENA_MAX in the environment still wins.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    if std::env::var_os("MALLOC_ARENA_MAX").is_none() {
        unsafe { libc::mallopt(libc::M_ARENA_MAX, 2) };
    }
    cli::run()
}
