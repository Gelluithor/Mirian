//! Frontend (`SvelteKit` static build) embedded into the binary.

use std::borrow::Cow;

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../web/build/"]
#[allow_missing = true]
struct Frontend;

const INDEX: &str = "index.html";

/// Returns true when the frontend build was embedded.
pub fn frontend_present() -> bool {
    Frontend::get(INDEX).is_some()
}

/// The SPA entry document, if embedded.
pub fn index_html() -> Option<String> {
    Frontend::get(INDEX).map(|f| String::from_utf8_lossy(&f.data).into_owned())
}

/// Contents of all embedded JavaScript files.
pub fn scripts() -> Vec<String> {
    Frontend::iter()
        .filter(|path| path.ends_with(".js"))
        .filter_map(|path| Frontend::get(&path))
        .map(|file| String::from_utf8_lossy(&file.data).into_owned())
        .collect()
}

/// Serves an embedded file, falling back to `index.html` for client-side routes.
pub async fn serve(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');

    if !path.is_empty() {
        if let Some(file) = Frontend::get(path) {
            return file_response(path, file.data);
        }
        if looks_like_asset(path) {
            return StatusCode::NOT_FOUND.into_response();
        }
    }

    match Frontend::get(INDEX) {
        Some(file) => file_response(INDEX, file.data),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Mirian frontend is not included in this build. Run `npm run build` in web/ and rebuild.",
        )
            .into_response(),
    }
}

/// Paths that name a file rather than an app route must not fall back to the SPA.
fn looks_like_asset(path: &str) -> bool {
    path.starts_with("_app/")
        || path
            .rsplit('/')
            .next()
            .is_some_and(|last| last.contains('.'))
}

fn file_response(path: &str, data: Cow<'static, [u8]>) -> Response {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let cache = if path.starts_with("_app/immutable/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let mut response = Response::new(Body::from(data));
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(mime.as_ref()) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}

#[cfg(test)]
mod tests {
    use super::looks_like_asset;

    #[test]
    fn routes_fall_back_assets_do_not() {
        assert!(!looks_like_asset("settings"));
        assert!(!looks_like_asset("bitcoin/peers"));
        assert!(looks_like_asset("_app/version.json"));
        assert!(looks_like_asset("_app/immutable/missing"));
        assert!(looks_like_asset("favicon.svg"));
    }
}
