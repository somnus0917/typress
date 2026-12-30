use axum::extract::Path;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use rust_embed::RustEmbed;

use crate::AppState;

#[derive(RustEmbed)]
#[folder = "static/"]
struct StaticAssets;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/static/{*path}", get(serve_static))
        .route("/admin", get(serve_admin_index))
        .route("/admin/", get(serve_admin_index))
        .route("/admin/{*path}", get(serve_admin_spa))
}

async fn serve_static(Path(path): Path<String>) -> Response {
    let cleaned = path.trim_start_matches('/');
    serve_embedded(cleaned, "public, max-age=86400")
}

async fn serve_admin_index() -> Response {
    serve_embedded("admin/index.html", "no-cache")
}

async fn serve_admin_spa(Path(path): Path<String>) -> Response {
    let cleaned = path.trim_start_matches('/');
    let candidate = format!("admin/{cleaned}");
    if StaticAssets::get(&candidate).is_some() {
        let cache = if cleaned.ends_with(".html") {
            "no-cache"
        } else {
            "public, max-age=3600"
        };
        serve_embedded(&candidate, cache)
    } else {
        serve_embedded("admin/index.html", "no-cache")
    }
}

fn serve_embedded(path: &str, cache_control: &'static str) -> Response {
    match StaticAssets::get(path) {
        Some(content) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            let mut resp = (StatusCode::OK, content.data.into_owned()).into_response();
            resp.headers_mut().insert(
                CONTENT_TYPE,
                HeaderValue::from_str(mime.as_ref())
                    .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
            );
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
            resp
        }
        None => (StatusCode::NOT_FOUND, "Not Found").into_response(),
    }
}
