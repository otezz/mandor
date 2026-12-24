//! Work beside the interface: on a thread of its own, or, in a browser, whenever there is time.

use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
pub fn run(work: impl AsyncFnOnce() + Send + 'static) {
    std::thread::spawn(move || futures::executor::block_on(work()));
}

#[cfg(target_arch = "wasm32")]
pub fn run(work: impl AsyncFnOnce() + 'static) {
    js_sys::futures::spawn_local(async move { work().await });
}

/// Only for `run`: on a thread it blocks.
#[cfg(not(target_arch = "wasm32"))]
pub async fn sleep(time: Duration) {
    std::thread::sleep(time);
}

#[cfg(target_arch = "wasm32")]
pub async fn sleep(time: Duration) {
    let until = js_sys::Promise::new(&mut |done, _| {
        let after = i32::try_from(time.as_millis()).unwrap_or(i32::MAX);
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&done, after);
        }
    });
    let _ = js_sys::futures::JsFuture::from(until).await;
}
