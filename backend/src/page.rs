//! The page a browser gets at `/`: the interface of `native/`, its files at
//! `/app/`. It is there when `native/web/pack.ts` ran before the build,
//! compressed as it is sent, as the program alone is 25 MB otherwise. What a
//! browser asks for beside it (icon, manifest, notification worker) comes from
//! `native/web/static/`.

use std::io::Read;

use axum::{
    http::{header, HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Redirect, Response},
    routing::get,
    Router,
};
use tower_http::compression::CompressionLayer;

use crate::webserver::{asset_etag, etag_matches};

const FILES: &str = "/app/";
const INDEX: &str = "index.html";

#[derive(rust_embed::RustEmbed)]
#[folder = "../native/web/dist"]
#[allow_missing = true]
struct Page;

#[derive(rust_embed::RustEmbed)]
#[folder = "../native/web/static"]
struct Beside;

pub fn mount<S: Clone + Send + Sync + 'static>(router: Router<S>) -> Router<S> {
    let compressed = CompressionLayer::new;
    router
        .route("/", get(index).layer(compressed()))
        .route("/app/{*path}", get(file).layer(compressed()))
        .route("/new", get(moved))
        .route("/new/", get(moved))
        .route("/old", get(moved))
        .route("/old/", get(moved))
        .fallback(get(beside))
}

/// Where a page put on a home screen may still start from.
async fn moved(uri: Uri) -> Redirect {
    let query = uri.query().map(|q| format!("?{q}")).unwrap_or_default();
    Redirect::temporary(&format!("/{query}"))
}

async fn index(headers: HeaderMap) -> Response {
    match Page::get(&format!("{INDEX}.br")) {
        Some(page) => send(INDEX, page, headers).await,
        None => {
            let why = "This build of Mandor has no page: see native/web/pack.ts.";
            (StatusCode::NOT_FOUND, why).into_response()
        }
    }
}

async fn beside(uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path().trim_start_matches('/');
    let Some(file) = Beside::get(path) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let cache = kept(&file);
    if etag_matches(&headers, &cache[0].1) {
        return (StatusCode::NOT_MODIFIED, cache).into_response();
    }
    (content_type(path), cache, file.data.into_owned()).into_response()
}

/// Asked again on every load, so that an update shows at once; unchanged costs only a 304.
fn kept(file: &rust_embed::EmbeddedFile) -> [(header::HeaderName, String); 2] {
    [
        (header::ETAG, asset_etag(&file.metadata.sha256_hash())),
        (header::CACHE_CONTROL, "no-cache".to_string()),
    ]
}

fn content_type(path: &str) -> [(header::HeaderName, String); 1] {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    [(header::CONTENT_TYPE, mime.as_ref().to_string())]
}

async fn file(uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path().strip_prefix(FILES).unwrap_or_default();
    match Page::get(&format!("{path}.br")) {
        Some(packed) => send(path, packed, headers).await,
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

async fn send(path: &str, packed: rust_embed::EmbeddedFile, headers: HeaderMap) -> Response {
    let cache = (kept(&packed), [(header::VARY, "accept-encoding")]);
    if etag_matches(&headers, &cache.0[0].1) {
        return (StatusCode::NOT_MODIFIED, cache.0, cache.1).into_response();
    }
    let kind = content_type(path);
    let packed = packed.data.into_owned();
    if takes_brotli(&headers) {
        let coding = [(header::CONTENT_ENCODING, "br")];
        return (kind, coding, cache.0, cache.1, packed).into_response();
    }
    // Browsers ask for brotli only over https or on this computer.
    match crate::task::spawn_blocking(move || unpacked(&packed)).await {
        Ok(Ok(plain)) => (kind, cache.0, cache.1, plain).into_response(),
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

    fn ask(port: u16, path: &str, header: &str) -> String {
        use std::io::Write;
        let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            c,
            "GET {path} HTTP/1.1\r\nHost: x\r\n{header}Connection: close\r\n\r\n"
        )
        .unwrap();
        let mut answer = Vec::new();
        c.read_to_end(&mut answer).unwrap();
        String::from_utf8_lossy(&answer).into_owned()
    }

    #[tokio::test]
    async fn the_page_and_what_is_beside_it() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, mount(Router::new())).await });
        tokio::task::spawn_blocking(move || {
            let page = ask(port, "/", "");
            // Whether it was packed before this build.
            let status = if Page::get("index.html.br").is_some() {
                "HTTP/1.1 200"
            } else {
                "HTTP/1.1 404"
            };
            assert!(page.starts_with(status), "{page}");

            let worker = ask(port, "/sw.js", "");
            assert!(worker.starts_with("HTTP/1.1 200"), "{worker}");
            assert!(worker.contains("javascript"));
            assert!(worker.contains("cache-control: no-cache"));
            let etag = worker.lines().find_map(|l| l.strip_prefix("etag: "));
            let again = ask(
                port,
                "/sw.js",
                &format!("If-None-Match: {}\r\n", etag.unwrap()),
            );
            assert!(again.starts_with("HTTP/1.1 304"), "{again}");
            for path in [
                "/manifest.webmanifest",
                "/favicon.png",
                "/icons/icon-192.png",
            ] {
                assert!(ask(port, path, "").starts_with("HTTP/1.1 200"), "{path}");
            }

            assert!(ask(port, "/new/?token=a", "").contains("location: /?token=a\r\n"));
            assert!(ask(port, "/old/", "").contains("location: /\r\n"));
            assert!(ask(port, "/app/none.js", "").starts_with("HTTP/1.1 404"));
            assert!(ask(port, "/none", "").starts_with("HTTP/1.1 404"));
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
