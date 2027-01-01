//! Mandor's native interface: the views and everything behind them that isn't tied to a
//! platform. A program supplies the window (`desktop/`).
//!
//! Views are built only from `components`, which are the only code that reads `style`.

pub mod api;
pub mod app;
#[cfg(target_arch = "wasm32")]
pub mod browser;
pub mod chat;
pub mod components;
pub mod conversation;
pub mod demo;
pub mod find;
pub mod gallery;
mod keep;
pub mod limits;
#[cfg(not(target_arch = "wasm32"))]
pub mod own;
pub mod phone;
pub mod pictures;
pub mod sessions;
pub mod settings;
pub mod start;
pub mod style;
mod task;
pub mod term;
pub mod terminal;
pub mod theme;
pub mod typing;
pub mod version;
pub mod views;
mod when;
