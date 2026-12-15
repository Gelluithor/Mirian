//! Security response headers, including a strict Content-Security-Policy.

use axum::extract::{Request, State};
use axum::http::{HeaderName, HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};

use crate::AppState;

/// Precomputed security headers.
#[derive(Debug)]
pub struct SecurityHeaders {
    csp: HeaderValue,
}

impl SecurityHeaders {
    /// Builds the policy from the embedded frontend.
    ///
    /// Inline scripts in `index.html` and static `style="…"` attributes found in the
    /// JavaScript bundles (such as `SvelteKit`'s screen-reader route announcer) are
    /// allowed by their exact SHA-256 hash only; `'unsafe-inline'` is never used.
    pub fn for_index(index_html: Option<&str>) -> Self {
        Self::new(index_html, &[])
    }

    /// Like [`Self::for_index`], with the contents of the bundled JavaScript files.
    pub fn new(index_html: Option<&str>, scripts: &[&str]) -> Self {
        let script_hashes: Vec<String> = index_html
            .map(inline_scripts)
            .unwrap_or_default()
            .into_iter()
            .map(hash)
            .collect();
        let mut style_hashes: Vec<String> = scripts
            .iter()
            .flat_map(|js| style_attributes(js))
            .map(hash)
            .collect();
        style_hashes.sort();
        style_hashes.dedup();
        let policy = csp_policy(&script_hashes, &style_hashes);
        let csp = HeaderValue::from_str(&policy)
            .unwrap_or_else(|_| HeaderValue::from_static("default-src 'none'"));
        Self { csp }
    }

    /// The Content-Security-Policy header value.
    pub fn csp(&self) -> &HeaderValue {
        &self.csp
    }
}

fn hash(content: &str) -> String {
    format!("'sha256-{}'", STANDARD.encode(Sha256::digest(content)))
}

fn source_list(hashes: &[String], unsafe_hashes: bool) -> String {
    let mut list = String::from("'self'");
    if unsafe_hashes && !hashes.is_empty() {
        list.push_str(" 'unsafe-hashes'");
    }
    for hash in hashes {
        list.push(' ');
        list.push_str(hash);
    }
    list
}

fn csp_policy(script_hashes: &[String], style_attr_hashes: &[String]) -> String {
    [
        "default-src 'none'".to_owned(),
        format!("script-src {}", source_list(script_hashes, false)),
        format!("style-src {}", source_list(style_attr_hashes, true)),
        "img-src 'self' data:".to_owned(),
        "font-src 'self'".to_owned(),
        "connect-src 'self'".to_owned(),
        "manifest-src 'self'".to_owned(),
        "base-uri 'none'".to_owned(),
        "form-action 'self'".to_owned(),
        "frame-ancestors 'none'".to_owned(),
    ]
    .join("; ")
}

/// Returns the bodies of `<script>` elements without a `src` attribute.
fn inline_scripts(html: &str) -> Vec<&str> {
    let mut scripts = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<script") {
        let after = &rest[start..];
        let Some(tag_end) = after.find('>') else {
            break;
        };
        let tag = &after[..tag_end];
        let body_and_rest = &after[tag_end + 1..];
        let Some(close) = body_and_rest.find("</script>") else {
            break;
        };
        if !tag.contains(" src=") {
            scripts.push(&body_and_rest[..close]);
        }
        rest = &body_and_rest[close + "</script>".len()..];
    }
    scripts
}

/// Returns static `style="…"` attribute values in compiled Svelte templates.
fn style_attributes(js: &str) -> Vec<&str> {
    const MARKER: &str = "style=\"";
    let mut values = Vec::new();
    let mut rest = js;
    while let Some(start) = rest.find(MARKER) {
        let after = &rest[start + MARKER.len()..];
        let Some(end) = after.find('"') else { break };
        let value = &after[..end];
        // Skip values built from template expressions; those are not static.
        if !value.contains("${") && !value.contains('\\') {
            values.push(value);
        }
        rest = &after[end + 1..];
    }
    values
}

/// Header every state-changing API request must carry. A cross-site form or `<img>`
/// cannot add custom headers, and cross-origin `fetch` with one needs a CORS preflight,
/// which the panel never grants.
pub const CSRF_HEADER: &str = "x-mirian-csrf";

/// Middleware: CSRF protection for state-changing requests (on top of `SameSite=Strict`).
/// Requires [`CSRF_HEADER`] and, when the browser sends `Origin`, that it matches the
/// requested host: the `Host` header over HTTP/1.1, the `:authority` pseudo-header (which
/// ends up in the request URI) over HTTP/2, where browsers send no `Host`.
pub async fn csrf(request: Request, next: Next) -> Response {
    use axum::http::Method;
    use axum::response::IntoResponse;

    if matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    ) {
        return next.run(request).await;
    }
    let headers = request.headers();
    let has_token = headers.contains_key(CSRF_HEADER);
    let origin_ok = match headers.get(header::ORIGIN) {
        None => true,
        Some(origin) => {
            let host = headers
                .get(header::HOST)
                .and_then(|h| h.to_str().ok())
                .or_else(|| {
                    request
                        .uri()
                        .authority()
                        .map(axum::http::uri::Authority::as_str)
                });
            origin
                .to_str()
                .ok()
                .and_then(|o| o.split_once("://").map(|(_, rest)| rest))
                .is_some_and(|origin_host| Some(origin_host) == host)
        }
    };
    if has_token && origin_ok {
        next.run(request).await
    } else {
        crate::error::ApiError::Forbidden {
            code: "csrf",
            message: "Request blocked by cross-site request forgery protection.",
        }
        .into_response()
    }
}

/// Middleware adding security headers to every response.
pub async fn apply_headers(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        state.security.csp().clone(),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        HeaderName::from_static("cross-origin-opener-policy"),
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static("camera=(), microphone=(), geolocation=(), payment=(), usb=()"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_inline_scripts_only() {
        let html = r#"<head><script src="/a.js"></script><script>boot()</script>
            <script type="module">x()</script></head>"#;
        assert_eq!(inline_scripts(html), vec!["boot()", "x()"]);
    }

    #[test]
    fn policy_contains_hashes_and_is_strict() {
        let headers = SecurityHeaders::for_index(Some("<script>boot()</script>"));
        let csp = headers.csp().to_str().unwrap();
        let expected = STANDARD.encode(Sha256::digest("boot()"));
        assert!(csp.contains(&format!("'sha256-{expected}'")));
        assert!(csp.contains("default-src 'none'"));
        assert!(csp.contains("frame-ancestors 'none'"));
        assert!(!csp.contains("unsafe-inline"));
        assert!(!csp.contains("unsafe-eval"));
    }

    #[test]
    fn policy_without_frontend_has_no_hashes() {
        let headers = SecurityHeaders::for_index(None);
        let csp = headers.csp().to_str().unwrap();
        assert!(csp.contains("script-src 'self';"));
        assert!(csp.contains("style-src 'self';"));
        assert!(!csp.contains("unsafe-hashes"));
    }

    #[test]
    fn static_style_attributes_are_allowed_by_hash() {
        let js = r#"var a=r(`<div id="svelte-announcer" style="position: absolute; left: 0"></div>`);
            var b=`<p style="${x}"></p>`;"#;
        assert_eq!(style_attributes(js), vec!["position: absolute; left: 0"]);
        let headers = SecurityHeaders::new(None, &[js]);
        let csp = headers.csp().to_str().unwrap();
        let expected = STANDARD.encode(Sha256::digest("position: absolute; left: 0"));
        assert!(csp.contains(&format!(
            "style-src 'self' 'unsafe-hashes' 'sha256-{expected}'"
        )));
        assert!(!csp.contains("unsafe-inline"));
    }
}
