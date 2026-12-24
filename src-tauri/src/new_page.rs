//! The interface of `native/` as a page, beside the one in `ui/`, at `/new/`.
//! It is there when `native/web/pack.ts` ran before the build, compressed as
//! it is sent: the program alone is 25 MB otherwise.

use std::io::Read;

use axum::{
    http::{header, HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Redirect, Response},
    routing::get,
    Router,
};
use tower_http::compression::CompressionLayer;

use crate::webserver::{asset_etag, etag_matches};

const AT: &str = "/new/";

#[derive(rust_embed::RustEmbed)]
#[folder = "../native/web/dist"]
#[allow_missing = true]
struct Page;

pub fn mount<S: Clone + Send + Sync + 'static>(router: Router<S>) -> Router<S> {
    let page = || get(file).layer(CompressionLayer::new());
    router
        .route("/new", get(|| async { Redirect::temporary(AT) }))
        .route(AT, page())
        .route("/new/{*path}", page())
}

async fn file(uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path().strip_prefix(AT).unwrap_or_default();
    let path = if path.is_empty() { "index.html" } else { path };
    let Some(packed) = Page::get(&format!("{path}.br")) else {
        return (StatusCode::NOT_FOUND, "this Mandor has no such page").into_response();
    };
    let etag = asset_etag(&packed.metadata.sha256_hash());
    let cache = [
        (header::ETAG, etag.clone()),
        (header::CACHE_CONTROL, "no-cache".to_string()),
        (header::VARY, "accept-encoding".to_string()),
    ];
    if etag_matches(&headers, &etag) {
        return (StatusCode::NOT_MODIFIED, cache).into_response();
    }
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let kind = [(header::CONTENT_TYPE, mime.as_ref().to_string())];
    let packed = packed.data.into_owned();
    if takes_brotli(&headers) {
        let coding = [(header::CONTENT_ENCODING, "br")];
        return (kind, coding, cache, packed).into_response();
    }
    // Browsers ask for brotli only over https or on this computer.
    match tauri::async_runtime::spawn_blocking(move || unpacked(&packed)).await {
        Ok(Ok(plain)) => (kind, cache, plain).into_response(),
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

fn takes_brotli(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|coding| {
            let mut parts = coding.split(';').map(str::trim);
            parts.next() == Some("br") && !parts.any(|p| matches!(p, "q=0" | "q=0.0"))
        })
}

fn unpacked(packed: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut plain = Vec::new();
    brotli_decompressor::Decompressor::new(packed, 1 << 16).read_to_end(&mut plain)?;
    Ok(plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brotli_goes_only_to_who_takes_it() {
        let takes = |v: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT_ENCODING, v.parse().unwrap());
            takes_brotli(&headers)
        };
        assert!(takes("gzip, deflate, br, zstd"));
        assert!(takes("br;q=0.8"));
        assert!(!takes("gzip, deflate"));
        assert!(!takes("gzip, br;q=0"));
        assert!(!takes_brotli(&HeaderMap::new()));
    }

    #[test]
    fn unpacks_what_was_packed() {
        // "hello" as an uncompressed brotli block.
        let packed = [0x0b, 0x02, 0x80, b'h', b'e', b'l', b'l', b'o', 0x03];
        assert_eq!(unpacked(&packed).unwrap(), b"hello");
        assert!(unpacked(b"\xff\xff").is_err());
    }
}
