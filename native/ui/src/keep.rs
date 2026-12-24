//! What a window writes down for the next time: in files, or in a browser's own storage.

use std::io;
use std::path::Path;

#[cfg(not(target_arch = "wasm32"))]
pub fn read(file: &Path) -> Option<Vec<u8>> {
    std::fs::read(file).ok()
}

/// All of it or nothing, also when the program ends meanwhile.
#[cfg(not(target_arch = "wasm32"))]
pub fn write(file: &Path, bytes: &[u8]) -> io::Result<()> {
    std::fs::create_dir_all(file.parent().unwrap_or(file))?;
    let new = file.with_extension("new");
    std::fs::write(&new, bytes)?;
    std::fs::rename(&new, file)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn remove(file: &Path) {
    let _ = std::fs::remove_file(file);
}

#[cfg(target_arch = "wasm32")]
fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

#[cfg(target_arch = "wasm32")]
pub fn read(file: &Path) -> Option<Vec<u8>> {
    let kept = storage()?.get_item(file.to_str()?).ok()??;
    Some(kept.into_bytes())
}

#[cfg(target_arch = "wasm32")]
pub fn write(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let words = std::str::from_utf8(bytes).map_err(io::Error::other)?;
    let (storage, name) = storage()
        .zip(file.to_str())
        .ok_or(io::ErrorKind::Unsupported)?;
    let kept = storage.set_item(name, words);
    kept.map_err(|_| io::Error::other("the browser has no room for it"))
}

#[cfg(target_arch = "wasm32")]
pub fn remove(file: &Path) {
    if let Some((storage, name)) = storage().zip(file.to_str()) {
        let _ = storage.remove_item(name);
    }
}
