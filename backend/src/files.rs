//! What clients need of this computer's files.

/// Installed monospace font families, for the terminal-font picker. Uses fontdb
/// (pure-Rust, cross-platform) so it works the same on Linux, macOS, and Windows
/// without shelling out to fontconfig. The blocking scan runs off the main thread.
pub async fn list_fonts() -> Result<Vec<String>, String> {
    crate::task::spawn_blocking(|| {
        use std::collections::BTreeSet;
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        let mut families = BTreeSet::new();
        for face in db.faces() {
            if !face.monospaced {
                continue;
            }
            if let Some((name, _)) = face.families.first() {
                let name = name.trim();
                if !name.is_empty() {
                    families.insert(name.to_string());
                }
            }
        }
        families.into_iter().collect::<Vec<_>>()
    })
    .await
    .map_err(|e| e.to_string())
}

/// Read a small audio file as base64 so a client can play it.
pub async fn read_audio_data(path: String) -> Result<String, String> {
    read_base64(path, 5, "audio").await
}

async fn read_base64(path: String, max_mb: u64, what: &'static str) -> Result<String, String> {
    use base64::Engine as _;
    crate::task::spawn_blocking(move || {
        let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
        if meta.len() > max_mb * 1_000_000 {
            return Err(format!("{what} file too large (max {max_mb} MB)"));
        }
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
    })
    .await
    .map_err(|e| e.to_string())?
}
