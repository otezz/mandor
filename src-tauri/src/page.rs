//! The page a browser gets at `/`: the interface of `native/`, its files at
//! `/app/`. It is there when `native/web/pack.ts` ran before the build,
//! compressed as it is sent, as the program alone is 25 MB otherwise. Without
//! it, `/` is the page of the old window, `ui/`, which is always at `/old/`.

use std::io::Read;

use axum::{
    http::{header, HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Redirect, Response},
    routing::get,
    Router,
};
use tower_http::compression::CompressionLayer;

use crate::webserver::{asset, asset_etag, etag_matches};

const FILES: &str = "/app/";
const INDEX: &str = "index.html";

#[derive(rust_embed::RustEmbed)]
#[folder = "../native/web/dist"]
#[allow_missing = true]
struct Page;

pub fn mount<S: Clone + Send + Sync + 'static>(router: Router<S>) -> Router<S> {
    let compressed = CompressionLayer::new;
    router
        .route("/", get(index).layer(compressed()))
        .route("/app/{*path}", get(file).layer(compressed()))
        .route("/old", get(|| async { Redirect::temporary("/old/") }))
        .route("/old/", get(old).layer(compressed()))
        .route("/old/{*path}", get(old).layer(compressed()))
        .route("/new", get(moved))
        .route("/new/", get(moved))
}

/// Where the page was while the old one was still at `/`.
async fn moved(uri: Uri) -> Redirect {
    let query = uri.query().map(|q| format!("?{q}")).unwrap_or_default();
    Redirect::temporary(&format!("/{query}"))
}

async fn index(headers: HeaderMap) -> Response {
    match Page::get(&format!("{INDEX}.br")) {
        Some(page) => send(INDEX, page, headers).await,
        None => asset(INDEX, &headers),
    }
}

async fn old(uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path().strip_prefix("/old/").unwrap_or_default();
    asset(if path.is_empty() { INDEX } else { path }, &headers)
}

async fn file(uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path().strip_prefix(FILES).unwrap_or_default();
    match Page::get(&format!("{path}.br")) {
        Some(packed) => send(path, packed, headers).await,
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

async fn send(path: &str, packed: rust_embed::EmbeddedFile, headers: HeaderMap) -> Response {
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

    fn ask(port: u16, path: &str) -> String {
        use std::io::Write;
        let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            c,
            "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut answer = Vec::new();
        c.read_to_end(&mut answer).unwrap();
        String::from_utf8_lossy(&answer).into_owned()
    }

    #[tokio::test]
    async fn both_pages_have_their_address() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, mount(Router::new())).await });
        tokio::task::spawn_blocking(move || {
            let old = "vendor/xterm.css";
            let page = ask(port, "/");
            assert!(page.starts_with("HTTP/1.1 200"), "{page}");
            // Which one depends on whether the new one was packed before this build.
            assert_eq!(page.contains(old), Page::get("index.html.br").is_none());
            assert!(ask(port, "/old/").contains("text/html"));
            assert!(ask(port, "/old/app.js").contains("javascript"));
            assert!(ask(port, "/old").contains("location: /old/\r\n"));
            assert!(ask(port, "/new/?token=a").contains("location: /?token=a\r\n"));
            assert!(ask(port, "/new").contains("location: /\r\n"));
            assert!(ask(port, "/app/none.js").starts_with("HTTP/1.1 404"));
            assert!(ask(port, "/old/none.js").starts_with("HTTP/1.1 404"));
        })
        .await
        .unwrap();
    }

    #[test]
    fn unpacks_what_was_packed() {
        // "hello" as an uncompressed brotli block.
        let packed = [0x0b, 0x02, 0x80, b'h', b'e', b'l', b'l', b'o', 0x03];
        assert_eq!(unpacked(&packed).unwrap(), b"hello");
        assert!(unpacked(b"\xff\xff").is_err());
    }
}
