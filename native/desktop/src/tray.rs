//! The icon in the tray, while the window is to stay there when it is closed.

use std::sync::Mutex;

use mandor_ui::app::App;
use rune::{AppHandle, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

const ICON: &[u8] = include_bytes!("../icons/tray.png");
const SHOW: &str = "show";
const OLD: &str = "old";
const QUIT: &str = "quit";

/// The icon is there as long as this is.
static TRAY: Mutex<Option<Tray>> = Mutex::new(None);

fn make(window: AppHandle<App>) -> Result<Tray, rune::TrayError> {
    let item = |id: &str, label: &str| TrayItem::Action {
        id: id.into(),
        label: label.into(),
        enabled: true,
    };
    let old = crate::own_mandor().then(|| item(OLD, "Open the old window"));
    let menu = [item(SHOW, "Show window")]
        .into_iter()
        .chain(old)
        .chain([item(QUIT, "Close this window for good")]);
    let spec = TraySpec::new(crate::ID, "Mandor", TrayIcon::from_png(ICON)?)
        .tooltip("Mandor")
        .menu(menu.collect());
    Tray::new(spec, move |event| match event {
        TrayEvent::Activate { token: Some(token) } => window.activate(token),
        TrayEvent::Activate { token: None } => window.open(),
        TrayEvent::Menu(id) if id == SHOW => window.open(),
        TrayEvent::Menu(id) if id == OLD => window.update(|app, _| app.show_own_window()),
        TrayEvent::Menu(id) if id == QUIT => window.quit(),
        _ => {}
    })
}

pub fn show(on: bool, window: &AppHandle<App>) {
    let mut tray = TRAY.lock().unwrap_or_else(|e| e.into_inner());
    if on == tray.is_some() {
        return;
    }
    *tray = None;
    if on {
        match make(window.clone()) {
            Ok(made) => *tray = Some(made),
            Err(e) => log::warn!("no tray: {e}"),
        }
    }
}
