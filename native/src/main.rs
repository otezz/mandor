//! mandor-native: a trial GPUI client of a running Mandor's remote API.
//!
//! MANDOR_URL (default http://127.0.0.1:7431), MANDOR_TOKEN or MANDOR_TOKEN_FILE,
//! MANDOR_SESSION (default: the first live terminal session),
//! MANDOR_TERM_CORE=alacritty|ghostty when both are built.
//! `mandor-native --bench-core <file>` times the emulator core alone on a capture.

mod api;
mod keys;
mod term;
mod term_view;

use std::time::Instant;

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use gpui::{
    App, AppContext as _, Bounds, Focusable as _, TaskExt as _, WindowBounds, WindowOptions, px,
    size,
};
use serde_json::json;

use api::Api;
use term_view::{Shared, TermView};

fn pick_session(api: &Api) -> Result<String> {
    if let Ok(id) = std::env::var("MANDOR_SESSION") {
        return Ok(id);
    }
    let list = api.invoke("session_list", json!({}))?;
    list["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["kind"] == "terminal" && s["live"] == true)
        .and_then(|s| s["id"].as_str())
        .map(str::to_owned)
        .context("no live terminal session; set MANDOR_SESSION")
}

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

fn main() -> Result<()> {
    env_logger::init();
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--bench-core") {
        let Some(path) = args.get(2) else {
            bail!("usage: mandor-native --bench-core <file>")
        };
        return bench_core(path);
    }
    let base = std::env::var("MANDOR_URL").unwrap_or("http://127.0.0.1:7431".into());
    let api = Api::new(base, api::token_from_env()?);
    let id = pick_session(&api)?;
    println!("SESSION {id}");

    let (wake_tx, wake_rx) = futures::channel::mpsc::unbounded();
    let shared = Shared::new(term::new_emulator(80, 24), wake_tx);
    {
        let (shared, api2, id) = (shared.clone(), api.clone(), id.clone());
        let on_connect = shared.clone();
        let capture = std::sync::Mutex::new(
            std::env::var("MANDOR_CAPTURE")
                .ok()
                .and_then(|path| std::fs::File::create(path).ok()),
        );
        api.start_events(
            move |ev| {
                if ev.name == "pty-output" && ev.payload["id"] == id.as_str() {
                    let b64 = ev.payload["b64"].as_str().unwrap_or_default();
                    match base64::engine::general_purpose::STANDARD.decode(b64) {
                        Ok(bytes) => {
                            if let Some(f) = capture.lock().unwrap().as_mut() {
                                let _ = std::io::Write::write_all(f, &bytes);
                            }
                            shared.feed(&bytes, &api2, &id)
                        }
                        Err(e) => log::warn!("bad pty-output: {e}"),
                    }
                }
            },
            move || {
                log::info!("socket connected");
                on_connect.connected();
            },
        );
    }

    let started = Instant::now();
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| TermView::new(api, id, shared, wake_rx, window, cx));
                window.focus(&view.read(cx).focus_handle(cx), cx);
                view
            },
        )
        .detach_and_log_err(cx);
        println!("WINDOW {} ms", started.elapsed().as_millis());
        cx.activate(true);
    });
    Ok(())
}
