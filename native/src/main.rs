//! mandor-native: a trial GPUI client of a running Mandor's remote API.
//!
//! MANDOR_URL (default http://127.0.0.1:7431), MANDOR_TOKEN or MANDOR_TOKEN_FILE,
//! MANDOR_SESSION (a session to open at start), MANDOR_READONLY=1 (never write),
//! MANDOR_TERM_CORE=alacritty|ghostty when both are built.
//! `mandor-native --bench-core <file>` times the emulator core alone on a capture.

mod api;
mod chat_model;
mod chat_view;
mod keys;
mod term;
mod term_view;
mod workspace;

use std::time::Instant;

use anyhow::{Result, bail};
use gpui::{
    App, AppContext as _, Bounds, Focusable as _, TaskExt as _, WindowBounds, WindowOptions, px,
    size,
};

use api::Api;
use workspace::{Router, UiMsg, Workspace};

fn bench_core(path: &str) -> Result<()> {
    let data = std::fs::read(path)?;
    let env = |k: &str| std::env::var(k).ok();
    let (cols, rows) = env("MANDOR_BENCH_SIZE")
        .and_then(|s| {
            let (c, r) = s.split_once('x')?;
            Some((c.parse().ok()?, r.parse().ok()?))
        })
        .unwrap_or((200, 50));
    let repeat: usize = env("MANDOR_BENCH_REPEAT")
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    for _ in 0..2 {
        let mut emu = term::new_emulator(cols, rows);
        let start = Instant::now();
        for _ in 0..repeat {
            for chunk in data.chunks(16 * 1024) {
                emu.write(chunk);
            }
        }
        let secs = start.elapsed().as_secs_f64();
        let mb = (data.len() * repeat) as f64 / 1e6;
        let mut frame = term::Frame::default();
        let snap = Instant::now();
        for _ in 0..100 {
            emu.snapshot(&mut frame);
        }
        println!(
            "CORE {} parse {mb:.1} MB in {secs:.3} s = {:.0} MB/s; snapshot {cols}x{rows} {:.3} ms",
            emu.name(),
            mb / secs,
            snap.elapsed().as_secs_f64() * 1000. / 100.
        );
        let mut out = String::new();
        for (i, c) in frame.cells.iter().enumerate() {
            if i % cols == 0 && i > 0 {
                out.push('\n');
            }
            if c.flags & term::flags::SPACER == 0 {
                out.push_str(if c.text.is_empty() { " " } else { &c.text });
            }
        }
        out.push_str(&format!("\ncursor {:?}\n", frame.cursor));
        for (i, c) in frame.cells.iter().enumerate() {
            if c.fg != frame.default_fg || c.bg != frame.default_bg || c.flags != 0 {
                out.push_str(&format!(
                    "{},{} {:?} fg {:?} bg {:?} flags {}\n",
                    i / cols,
                    i % cols,
                    c.text,
                    c.fg,
                    c.bg,
                    c.flags
                ));
            }
        }
        std::fs::write(format!("/tmp/mandor-core-{}.txt", emu.name()), out)?;
    }
    Ok(())
}

pub static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn main() -> Result<()> {
    STARTED.get_or_init(Instant::now);
    env_logger::init();
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--bench-core") {
        let Some(path) = args.get(2) else {
            bail!("usage: mandor-native --bench-core <file>")
        };
        return bench_core(path);
    }
    let base = std::env::var("MANDOR_URL").unwrap_or("http://127.0.0.1:7431".into());
    let readonly = std::env::var("MANDOR_READONLY").is_ok_and(|v| v == "1");
    let api = Api::new(base, api::token_from_env()?, readonly);
    let initial = std::env::var("MANDOR_SESSION").ok();

    let router = Router::default();
    let (ui_tx, ui_rx) = futures::channel::mpsc::unbounded();
    {
        let (api2, router, router2, ui2) = (api.clone(), router.clone(), router.clone(), ui_tx);
        let ui = ui2.clone();
        let capture = std::sync::Mutex::new(
            std::env::var("MANDOR_CAPTURE")
                .ok()
                .and_then(|path| std::fs::File::create(path).ok()),
        );
        api.start_events(
            move |ev| workspace::route_event(&ev.name, &ev.payload, &api2, &router, &ui, &capture),
            move || {
                log::info!("socket connected");
                router2.connected();
                let _ = ui2.unbounded_send(UiMsg::Reload);
            },
        );
    }

    let started = Instant::now();
    gpui_platform::application().run(move |cx: &mut App| {
        gpui_component::init(cx);
        gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
        let (w, h) = std::env::var("MANDOR_WINDOW")
            .ok()
            .and_then(|s| {
                let (w, h) = s.split_once('x')?;
                Some((w.parse().ok()?, h.parse().ok()?))
            })
            .unwrap_or((1340., 760.));
        let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| Workspace::new(api, router, initial, ui_rx, cx));
                window.focus(&view.read(cx).focus_handle(cx), cx);
                cx.new(|cx| gpui_component::Root::new(view, window, cx))
            },
        )
        .detach_and_log_err(cx);
        println!("WINDOW {} ms", started.elapsed().as_millis());
        cx.activate(true);
    });
    Ok(())
}
