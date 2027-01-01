use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use rust_embed::RustEmbed;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::AppState;

#[derive(RustEmbed)]
#[folder = "static/"]
struct StaticAssets;

#[derive(Debug, Deserialize)]
struct StaticAssetQuery {
    v: Option<String>,
}

/// Compute a deterministic 12-char hex SHA-256 fingerprint across all embedded static assets.
pub fn assets_fingerprint() -> String {
    let mut paths: Vec<String> = StaticAssets::iter().map(|p| p.into_owned()).collect();
    paths.sort();

    let mut hasher = Sha256::new();
    for path in paths {
        hasher.update(path.as_bytes());
        hasher.update([0u8]);
        if let Some(file) = StaticAssets::get(&path) {
            hasher.update(file.data.as_ref());
        }
        hasher.update([0xffu8]);
    }
    let full = hex::encode(hasher.finalize());
    full[..12].to_string()
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/static/{*path}", get(serve_static))
        .route("/admin", get(serve_admin_index))
        .route("/admin/", get(serve_admin_index))
        .route("/admin/{*path}", get(serve_admin_spa))
}

async fn serve_static(
    State(state): State<AppState>,
    Path(path): Path<String>,
    Query(query): Query<StaticAssetQuery>,
    headers: HeaderMap,
) -> Response {
    let cleaned = path.trim_start_matches('/');
    let cache_control = if query.v.as_deref() == Some(state.asset_version.as_str()) {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=86400"
    };
    serve_embedded(cleaned, cache_control, &headers)
}

async fn serve_admin_index(State(state): State<AppState>, headers: HeaderMap) -> Response {
    serve_admin_html(&state.asset_version, &headers)
}

async fn serve_admin_spa(
    State(state): State<AppState>,
    Path(path): Path<String>,
    headers: HeaderMap,
) -> Response {
    let cleaned = path.trim_start_matches('/');
    let candidate = format!("admin/{cleaned}");
    if StaticAssets::get(&candidate).is_some() {
        if cleaned == "index.html" {
            return serve_admin_html(&state.asset_version, &headers);
        }
        let cache = if cleaned.ends_with(".html") {
            "no-cache"
        } else {
            "public, max-age=3600"
        };
        serve_embedded(&candidate, cache, &headers)
    } else {
        serve_admin_html(&state.asset_version, &headers)
    }
}

fn serve_admin_html(asset_version: &str, headers: &HeaderMap) -> Response {
    match StaticAssets::get("admin/index.html") {
        Some(content) => {
            let html = String::from_utf8_lossy(content.data.as_ref())
                .replace(
                    "href=\"/static/css/blog.css\"",
                    &format!("href=\"/static/css/blog.css?v={asset_version}\""),
                )
                .replace(
                    "href=\"/static/admin/admin.css\"",
                    &format!("href=\"/static/admin/admin.css?v={asset_version}\""),
                )
                .replace(
                    "src=\"/static/admin/theme-init.js\"",
                    &format!("src=\"/static/admin/theme-init.js?v={asset_version}\""),
                )
                .replace(
                    "src=\"/static/admin/admin.js\"",
                    &format!("src=\"/static/admin/admin.js?v={asset_version}\""),
                );
            serve_bytes(
                html.as_bytes(),
                "text/html; charset=utf-8",
                "no-cache",
                headers,
            )
        }
        None => (StatusCode::NOT_FOUND, "Not Found").into_response(),
    }
}

fn etag_matches(headers: &HeaderMap, etag: &str) -> bool {
    let Some(inm) = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let unquoted = etag.trim_matches('"');
    inm.split(',').map(str::trim).any(|candidate| {
        if candidate == "*" {
            return true;
        }
        let clean = candidate.strip_prefix("W/").unwrap_or(candidate).trim();
        clean == etag || clean.trim_matches('"') == unquoted
    })
}

fn serve_bytes(
    bytes: &[u8],
    mime: &str,
    cache_control: &'static str,
    headers: &HeaderMap,
) -> Response {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hex::encode(hasher.finalize());
    let etag = format!("\"sha256-{}\"", &digest[..16]);

    if etag_matches(headers, &etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        if let Ok(val) = HeaderValue::from_str(&etag) {
            resp.headers_mut().insert(ETAG, val);
        }
        resp.headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
        return resp;
    }

    let mut resp = (StatusCode::OK, bytes.to_vec()).into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_str(mime)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
    if let Ok(val) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(ETAG, val);
    }
    resp
}

fn serve_embedded(path: &str, cache_control: &'static str, headers: &HeaderMap) -> Response {
    match StaticAssets::get(path) {
        Some(content) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            serve_bytes(content.data.as_ref(), mime.as_ref(), cache_control, headers)
        }
        None => (StatusCode::NOT_FOUND, "Not Found").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assets_fingerprint_is_deterministic_12_hex() {
        let fp1 = assets_fingerprint();
        let fp2 = assets_fingerprint();
        assert_eq!(fp1, fp2);
        assert_eq!(fp1.len(), 12);
        assert!(fp1.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn etag_matching_variants() {
        let etag = "\"sha256-0123456789abcdef\"";
        let mut headers = HeaderMap::new();
        assert!(!etag_matches(&headers, etag));

        headers.insert(IF_NONE_MATCH, HeaderValue::from_static(etag));
        assert!(etag_matches(&headers, etag));

        headers.insert(
            IF_NONE_MATCH,
            HeaderValue::from_static("W/\"sha256-0123456789abcdef\""),
        );
        assert!(etag_matches(&headers, etag));

        headers.insert(
            IF_NONE_MATCH,
            HeaderValue::from_static("\"other\", \"sha256-0123456789abcdef\""),
        );
        assert!(etag_matches(&headers, etag));

        headers.insert(IF_NONE_MATCH, HeaderValue::from_static("*"));
        assert!(etag_matches(&headers, etag));
    }
}
