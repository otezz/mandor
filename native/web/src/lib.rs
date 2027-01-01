//! Mandor in a browser. The page has to come from a Mandor, which lets it in by a cookie.
#![cfg(target_arch = "wasm32")]

#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    mandor_ui::browser::run(mandor_ui::built!());
}
