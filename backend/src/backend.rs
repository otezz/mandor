//! The backend's life: from the one lock on its data to the end of its sessions.

use std::fs::File;
use std::sync::OnceLock;

use crate::app::App;
use crate::store::{RemoteConfig, Running};

/// Held as long as this process lives.
static LOCK: OnceLock<File> = OnceLock::new();

/// Tells this process from any other Mandor.
pub fn instance() -> &'static str {
    static INSTANCE: OnceLock<String> = OnceLock::new();
    INSTANCE.get_or_init(crate::mcp::new_key)
}

/// Two of them would write over each other's sessions.
fn lock() -> Result<(), String> {
    let folder = crate::store::store_dir().ok_or("there is no home folder")?;
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let file = folder.join("lock");
    let file = File::create(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    match file.try_lock() {
        Ok(()) => {
            let _ = LOCK.set(file);
            Ok(())
        }
        Err(std::fs::TryLockError::WouldBlock) => Err("it is running already".into()),
        Err(std::fs::TryLockError::Error(e)) => Err(e.to_string()),
    }
}

/// Runs until it is told to end, and calls `ready` once clients can connect.
pub fn run(config: RemoteConfig, ready: impl FnOnce()) -> Result<(), String> {
    lock()?;
    // Before the threads, as these change the environment.
    crate::service::notice();
    #[cfg(unix)]
    crate::shell_path::ensure_tools_on_path();
    // Nothing incognito outlives a restart; these are from a crash.
    crate::pty::sweep_incognito_dirs();
    #[cfg(target_os = "macos")]
    let _ = notify_rust::set_application("com.otezz.mandor");

    let app = App::default();
    let store = crate::store::read(app.state(), "");
    let claude = store["settings"]["claudePath"].as_str();
    crate::pty::set_claude_path(app.state(), claude.map(str::to_owned));
    crate::task::block_on(async {
        let listener = crate::webserver::bind(&config).await?;
        crate::store::set_running(&Running {
            instance: instance().to_owned(),
            port: config.port,
            token: config.token.clone(),
        })?;
        ready();
        crate::mcp::spawn(app.clone());
        crate::client_api::spawn_idle_sweep(app.clone());
        crate::runtime::spawn_status_ticker(app.clone());
        crate::pull_requests::check_all(app.clone());
        let own = app.clone();
        crate::task::spawn(async move {
            crate::cut_off::go_on_after_start(&own).await;
            crate::client_api::resume_on_start(own).await;
        });
        tokio::select! {
            ended = crate::webserver::serve(app.clone(), listener, config) => ended,
            () = told_to_end() => Ok(()),
        }
    })
    .inspect(|()| crate::restart::quit(&app))
}

#[cfg(unix)]
async fn told_to_end() {
    use tokio::signal::unix::{signal, SignalKind};
    let on = |kind| signal(kind).expect("signals can be heard");
    let mut stop = on(SignalKind::terminate());
    let mut interrupt = on(SignalKind::interrupt());
    let mut hang_up = on(SignalKind::hangup());
    tokio::select! {
        _ = stop.recv() => {}
        _ = interrupt.recv() => {}
        _ = hang_up.recv() => {}
    }
}

#[cfg(not(unix))]
async fn told_to_end() {
    let _ = tokio::signal::ctrl_c().await;
}
