mod backup;
mod posts;
mod preview;
mod settings;
mod templates;
mod uploads;

use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde_json::json;

use crate::AppState;
use crate::auth;
use crate::db::queries;

pub fn router(state: AppState) -> Router<AppState> {
    let upload_limit = state.config.max_upload_bytes().saturating_add(1024 * 1024);

    let upload_route = Router::new()
        .route(
            "/api/admin/upload-image",
            post(uploads::upload_image_handler),
        )
        .layer(DefaultBodyLimit::max(upload_limit));

    let import_route = Router::new()
        .route("/api/admin/import", post(backup::import_backup))
        .layer(DefaultBodyLimit::max(20 * 1024 * 1024));

    Router::new()
        .route(
            "/api/admin/posts",
            get(posts::list_posts).post(posts::create_post),
        )
        .route(
            "/api/admin/posts/{id}",
            get(posts::get_post)
                .put(posts::update_post)
                .delete(posts::delete_post),
        )
        .route(
            "/api/admin/posts/{id}/revisions",
            get(posts::list_revisions),
        )
        .route(
            "/api/admin/posts/{id}/revisions/{rev_id}",
            get(posts::get_revision),
        )
        .route(
            "/api/admin/posts/{id}/revisions/{rev_id}/restore",
            post(posts::restore_revision),
        )
        .route(
            "/api/admin/posts/{id}/preview-token",
            get(posts::list_preview_tokens)
                .post(posts::create_preview_token)
                .delete(posts::revoke_preview_tokens),
        )
        .route("/api/admin/preview", post(preview::preview_html))
        .route("/api/admin/preview/pdf", post(preview::preview_pdf))
        .route(
            "/api/admin/template",
            get(templates::get_template).put(templates::update_template),
        )
        .route(
            "/api/admin/template/default",
            get(templates::get_default_template),
        )
        .route(
            "/api/admin/template/rollback/{version}",
            post(templates::rollback_template),
        )
        .route(
            "/api/admin/recompile/status",
            get(templates::recompile_status),
        )
        .route(
            "/api/admin/settings",
            get(settings::get_settings).put(settings::update_settings),
        )
        .route(
            "/api/admin/settings/test-uploader",
            post(uploads::test_uploader),
        )
        .route("/api/admin/account/sessions", get(settings::list_sessions))
        .route(
            "/api/admin/account/sessions/others",
            delete(settings::revoke_other_sessions),
        )
        .route(
            "/api/admin/account/password",
            put(settings::change_password),
        )
        .route("/api/admin/export", get(backup::export_all))
        .merge(upload_route)
        .merge(import_route)
        .route_layer(middleware::from_fn_with_state(state, admin_guard))
}

async fn admin_guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    let token = match auth::extract_session_token_from_headers(headers) {
        Some(t) => t,
        None => {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "Authentication required" })),
            )
                .into_response();
        }
    };

    let token_hash = auth::hash_session_token(&token);
    let session_ok = matches!(
        queries::get_valid_session(&state.pool, &token_hash).await,
        Ok(Some(_))
    );
    if !session_ok {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Invalid or expired session" })),
        )
            .into_response();
    }

    if !auth::is_safe_method(req.method()) {
        if !auth::verify_same_origin(headers, state.config.trust_proxy_headers) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "Cross-origin request rejected" })),
            )
                .into_response();
        }
        if !auth::verify_csrf_header(headers) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "Missing or invalid X-Requested-With header" })),
            )
                .into_response();
        }
        if !auth::verify_csrf_token(headers, &token) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "Missing or invalid X-CSRF-Token header" })),
            )
                .into_response();
        }
    }

    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::posts::{is_reserved_page_slug, normalize_published_at};
    use super::uploads::sniff_image_mime;

    #[test]
    fn sniff_image_mime_validates_magic_bytes_strictly() {
        assert_eq!(
            sniff_image_mime(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"),
            Some("image/png")
        );
        assert_eq!(
            sniff_image_mime(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some("image/jpeg")
        );
        assert_eq!(sniff_image_mime(b"GIF89a\x01\x00"), Some("image/gif"));
        assert_eq!(
            sniff_image_mime(b"RIFF\x10\x00\x00\x00WEBP"),
            Some("image/webp")
        );
        assert_eq!(
            sniff_image_mime(b"\x00\x00\x00\x1cftypavif\x00\x00\x00\x00"),
            Some("image/avif")
        );
        assert_eq!(
            sniff_image_mime(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"),
            Some("image/svg+xml")
        );
        assert_eq!(
            sniff_image_mime(b"<!DOCTYPE html><html><svg></svg></html>"),
            None
        );
        assert_eq!(sniff_image_mime(b"<script>alert(1)</script>"), None);
    }

    #[test]
    fn reserved_page_slugs_are_rejected() {
        for slug in [
            "admin",
            "API",
            "posts",
            "p",
            "archives",
            "tags",
            "search",
            "preview",
            "static",
            "rss.xml",
            "feed.xml",
            "sitemap.xml",
            "robots.txt",
            "healthz",
        ] {
            assert!(
                is_reserved_page_slug(slug),
                "expected {slug} to be reserved"
            );
        }
        assert!(!is_reserved_page_slug("about"));
        assert!(!is_reserved_page_slug("now"));
        assert!(!is_reserved_page_slug("links"));
    }

    #[test]
    fn normalize_published_at_handles_empty_offsets_and_invalid() {
        assert_eq!(normalize_published_at(None).unwrap(), None);
        assert_eq!(
            normalize_published_at(Some("   ".to_string())).unwrap(),
            None
        );
        let normalized = normalize_published_at(Some("2026-06-01T16:30:00+08:00".to_string()))
            .unwrap()
            .unwrap();
        assert_eq!(normalized, "2026-06-01T08:30:00+00:00");
        assert!(normalize_published_at(Some("not-a-timestamp".to_string())).is_err());
    }
}
