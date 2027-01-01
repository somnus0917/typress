use std::sync::atomic::Ordering;

use argon2::password_hash::rand_core::{OsRng, RngCore};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, RETRY_AFTER};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth;
use crate::db::models::{NewPost, PostFilter, SiteSettings, UpdatePost};
use crate::db::queries;
use crate::typst_engine::html_post::extract_plain_text_from_html;
use crate::typst_engine::{remote_images, DocMeta, TypstEngine};
use crate::uploader::{self, UploaderConfig};
use crate::{
    AppState, RecompileFailure, RecompileStatus, DEFAULT_CUSTOM_CSS, DEFAULT_GLOBAL_TEMPLATE,
};

const RESERVED_PAGE_SLUGS: &[&str] = &[
    "admin",
    "api",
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
];

pub fn router(state: AppState) -> Router<AppState> {
    let upload_limit = state.config.max_upload_bytes().saturating_add(1024 * 1024);

    let upload_route = Router::new()
        .route("/api/admin/upload-image", post(upload_image_handler))
        .layer(DefaultBodyLimit::max(upload_limit));

    let import_route = Router::new()
        .route("/api/admin/import", post(import_backup))
        .layer(DefaultBodyLimit::max(20 * 1024 * 1024));

    Router::new()
        .route("/api/admin/posts", get(list_posts).post(create_post))
        .route(
            "/api/admin/posts/{id}",
            get(get_post).put(update_post).delete(delete_post),
        )
        .route("/api/admin/posts/{id}/revisions", get(list_revisions))
        .route(
            "/api/admin/posts/{id}/revisions/{rev_id}",
            get(get_revision),
        )
        .route(
            "/api/admin/posts/{id}/revisions/{rev_id}/restore",
            post(restore_revision),
        )
        .route(
            "/api/admin/posts/{id}/preview-token",
            get(list_preview_tokens)
                .post(create_preview_token)
                .delete(revoke_preview_tokens),
        )
        .route("/api/admin/preview", post(preview_html))
        .route("/api/admin/preview/pdf", post(preview_pdf))
        .route("/api/admin/template", get(get_template).put(update_template))
        .route("/api/admin/template/default", get(get_default_template))
        .route(
            "/api/admin/template/rollback/{version}",
            post(rollback_template),
        )
        .route("/api/admin/recompile/status", get(recompile_status))
        .route(
            "/api/admin/settings",
            get(get_settings).put(update_settings),
        )
        .route("/api/admin/settings/test-uploader", post(test_uploader))
        .route("/api/admin/account/sessions", get(list_sessions))
        .route(
            "/api/admin/account/sessions/others",
            delete(revoke_other_sessions),
        )
        .route("/api/admin/account/password", put(change_password))
        .route("/api/admin/export", get(export_all))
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

    if !auth::is_safe_method(req.method()) && !auth::verify_csrf_header(headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Missing or invalid X-Requested-With header" })),
        )
            .into_response();
    }

    next.run(req).await
}

#[derive(Debug, Deserialize)]
struct AdminPostsQuery {
    status: Option<String>,
    kind: Option<String>,
    tag: Option<String>,
    q: Option<String>,
    page: Option<i64>,
    per_page: Option<i64>,
}

async fn list_posts(
    State(state): State<AppState>,
    Query(query): Query<AdminPostsQuery>,
) -> Response {
    let page = query.page.unwrap_or(1).max(1);
    let per_page = query.per_page.unwrap_or(20).clamp(1, 100);
    let kind = query
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|k| matches!(*k, "post" | "page"))
        .map(str::to_string);
    let filter = PostFilter {
        status: query.status,
        kind,
        tag: query.tag,
        q: query.q,
        page,
        per_page,
    };

    match queries::list_post_summaries(&state.pool, &filter).await {
        Ok((items, total)) => {
            let total_pages = ((total + per_page - 1) / per_page).max(1);
            let clamped_page = page.clamp(1, total_pages);
            (
                StatusCode::OK,
                Json(json!({
                    "items": items,
                    "posts": items,
                    "total": total,
                    "page": clamped_page,
                    "per_page": per_page,
                    "total_pages": total_pages,
                })),
            )
                .into_response()
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to list admin posts");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response()
        }
    }
}

async fn get_post(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    match queries::get_post_by_id(&state.pool, id).await {
        Ok(Some(post)) => (StatusCode::OK, Json(post)).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Post not found" })),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(error = %err, post_id = id, "Failed to load admin post");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response()
        }
    }
}

#[derive(Debug, Deserialize)]
struct PostPayload {
    title: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    source_typ: String,
    #[serde(default = "default_status")]
    status: String,
    #[serde(default = "default_kind")]
    kind: String,
    #[serde(default)]
    pinned: bool,
    #[serde(default = "default_true")]
    allow_pdf: bool,
    #[serde(default)]
    allow_source: bool,
    #[serde(default)]
    tags: Vec<String>,
    published_at: Option<String>,
}

fn default_status() -> String {
    "draft".to_string()
}

fn default_kind() -> String {
    "post".to_string()
}

fn default_true() -> bool {
    true
}

fn sanitize_slug(raw: &str, fallback_title: &str) -> String {
    let candidate = if raw.trim().is_empty() {
        fallback_title
    } else {
        raw
    };
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in candidate.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_' || ch == '/')
            && !prev_dash
            && !out.is_empty()
        {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        format!("post-{}", Utc::now().timestamp())
    } else {
        trimmed
    }
}

fn normalize_status(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("published") {
        "published"
    } else {
        "draft"
    }
}

fn normalize_kind(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("page") {
        "page"
    } else {
        "post"
    }
}

fn is_reserved_page_slug(slug: &str) -> bool {
    let lower = slug.trim().to_ascii_lowercase();
    RESERVED_PAGE_SLUGS.contains(&lower.as_str())
}

fn normalize_published_at(raw: Option<String>) -> Result<Option<String>, String> {
    match raw {
        None => Ok(None),
        Some(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            let dt = DateTime::parse_from_rfc3339(trimmed).map_err(|_| {
                "Invalid published_at timestamp (expected RFC3339 format)".to_string()
            })?;
            Ok(Some(dt.with_timezone(&Utc).to_rfc3339()))
        }
    }
}

async fn create_post(State(state): State<AppState>, Json(payload): Json<PostPayload>) -> Response {
    let title = payload.title.trim().to_string();
    if title.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Title is required" })),
        )
            .into_response();
    }

    let slug = sanitize_slug(&payload.slug, &title);
    let status = normalize_status(&payload.status).to_string();
    let kind = normalize_kind(&payload.kind).to_string();

    if kind == "page" && (is_reserved_page_slug(&slug) || is_reserved_page_slug(&payload.slug)) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("Slug '{}' is reserved and cannot be used for a standalone page", slug)
            })),
        )
            .into_response();
    }

    let published_at = match normalize_published_at(payload.published_at) {
        Ok(v) => v,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response();
        }
    };

    let active_tpl = match queries::get_active_template(&state.pool).await {
        Ok(Some(t)) => t,
        Ok(None) => {
            tracing::error!("Active template not found in create_post");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Active template not found" })),
            )
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to load active template in create_post");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Active template not found" })),
            )
                .into_response();
        }
    };

    let chrome = crate::routes::public::load_site_chrome(&state).await;
    let now_date = Utc::now().format("%Y-%m-%d").to_string();
    let pub_date = published_at
        .as_deref()
        .map(crate::routes::public::format_date_display)
        .unwrap_or_else(|| now_date.clone());
    let meta = DocMeta {
        title: title.clone(),
        summary: payload.summary.clone(),
        author: chrome.settings.author_name.clone(),
        published_at: pub_date,
        updated_at: now_date,
        slug: slug.clone(),
        tags: payload.tags.clone(),
    };

    let compiled = state
        .engine
        .compile_html_with_meta(&payload.source_typ, &active_tpl.typst_code, &meta)
        .await;
    if !compiled.ok && status == "published" {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "Typst compilation failed",
                "diagnostics": compiled.diagnostics,
            })),
        )
            .into_response();
    }

    let toc_json = serde_json::to_string(&compiled.toc).unwrap_or_else(|_| "[]".to_string());
    let plain_text = extract_plain_text_from_html(&compiled.html);
    let content_hash = TypstEngine::compute_content_hash(&payload.source_typ, active_tpl.version);

    let input = NewPost {
        slug,
        title,
        summary: payload.summary,
        source_typ: payload.source_typ,
        rendered_html: compiled.html,
        toc_json,
        status,
        kind,
        pinned: payload.pinned,
        allow_pdf: payload.allow_pdf,
        allow_source: payload.allow_source,
        plain_text,
        template_version: active_tpl.version,
        content_hash,
        published_at,
        tags: payload.tags,
    };

    match queries::create_post(&state.pool, &input).await {
        Ok(created) => {
            state.invalidate_site_cache();
            (
                StatusCode::CREATED,
                Json(json!({
                    "post": created,
                    "diagnostics": compiled.diagnostics,
                    "compiled_ok": compiled.ok,
                    "id": created.post.id,
                    "slug": created.post.slug,
                })),
            )
                .into_response()
        }
        Err(err) => {
            let msg = err.to_string();
            let status_code = if msg.contains("UNIQUE constraint") {
                StatusCode::CONFLICT
            } else {
                tracing::error!(error = %err, "Failed to create post");
                StatusCode::INTERNAL_SERVER_ERROR
            };
            (status_code, Json(json!({ "error": msg }))).into_response()
        }
    }
}

async fn update_post(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(payload): Json<PostPayload>,
) -> Response {
    let existing = match queries::get_post_by_id(&state.pool, id).await {
        Ok(Some(p)) => p,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Post not found" })),
            )
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, post_id = id, "Failed to load post for update");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };

    let title = payload.title.trim().to_string();
    if title.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Title is required" })),
        )
            .into_response();
    }

    let old_slug = existing.post.slug.clone();
    let slug = sanitize_slug(&payload.slug, &title);
    let status = normalize_status(&payload.status).to_string();
    let kind = normalize_kind(&payload.kind).to_string();

    if kind == "page" && (is_reserved_page_slug(&slug) || is_reserved_page_slug(&payload.slug)) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("Slug '{}' is reserved and cannot be used for a standalone page", slug)
            })),
        )
            .into_response();
    }

    let published_at = match normalize_published_at(payload.published_at) {
        Ok(v) => v,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response();
        }
    };

    let active_tpl = match queries::get_active_template(&state.pool).await {
        Ok(Some(t)) => t,
        Ok(None) => {
            tracing::error!(post_id = id, "Active template not found in update_post");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Active template not found" })),
            )
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, post_id = id, "Failed to load active template in update_post");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Active template not found" })),
            )
                .into_response();
        }
    };

    let chrome = crate::routes::public::load_site_chrome(&state).await;
    let now_date = Utc::now().format("%Y-%m-%d").to_string();
    let pub_raw = published_at
        .as_deref()
        .or(existing.post.published_at.as_deref())
        .unwrap_or(&existing.post.created_at);
    let meta = DocMeta {
        title: title.clone(),
        summary: payload.summary.clone(),
        author: chrome.settings.author_name.clone(),
        published_at: crate::routes::public::format_date_display(pub_raw),
        updated_at: now_date,
        slug: slug.clone(),
        tags: payload.tags.clone(),
    };

    let compiled = state
        .engine
        .compile_html_with_meta(&payload.source_typ, &active_tpl.typst_code, &meta)
        .await;
    if !compiled.ok && status == "published" {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "Typst compilation failed",
                "diagnostics": compiled.diagnostics,
            })),
        )
            .into_response();
    }

    let toc_json = serde_json::to_string(&compiled.toc).unwrap_or_else(|_| "[]".to_string());
    let plain_text = extract_plain_text_from_html(&compiled.html);
    let content_hash = TypstEngine::compute_content_hash(&payload.source_typ, active_tpl.version);

    let input = UpdatePost {
        slug: slug.clone(),
        title,
        summary: payload.summary,
        source_typ: payload.source_typ,
        rendered_html: compiled.html,
        toc_json,
        status,
        kind,
        pinned: payload.pinned,
        allow_pdf: payload.allow_pdf,
        allow_source: payload.allow_source,
        plain_text,
        template_version: active_tpl.version,
        content_hash,
        published_at,
        tags: payload.tags,
    };

    match queries::update_post(&state.pool, id, &input).await {
        Ok(Some(updated)) => {
            state.engine.invalidate_pdf_cache_for_slug(&old_slug);
            if old_slug != updated.post.slug {
                state.engine.invalidate_pdf_cache_for_slug(&updated.post.slug);
            }
            state.invalidate_site_cache();
            (
                StatusCode::OK,
                Json(json!({
                    "post": updated,
                    "diagnostics": compiled.diagnostics,
                    "compiled_ok": compiled.ok,
                    "id": updated.post.id,
                    "slug": updated.post.slug,
                })),
            )
                .into_response()
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Post not found" })),
        )
            .into_response(),
        Err(err) => {
            let msg = err.to_string();
            let status_code = if msg.contains("UNIQUE constraint") {
                StatusCode::CONFLICT
            } else {
                tracing::error!(error = %err, post_id = id, "Failed to update post");
                StatusCode::INTERNAL_SERVER_ERROR
            };
            (status_code, Json(json!({ "error": msg }))).into_response()
        }
    }
}

async fn delete_post(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    match queries::delete_post(&state.pool, id).await {
        Ok(Some(deleted)) => {
            state.engine.invalidate_pdf_cache_for_slug(&deleted.slug);
            state.invalidate_site_cache();
            (StatusCode::OK, Json(json!({ "ok": true, "deleted_id": id }))).into_response()
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Post not found" })),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(error = %err, post_id = id, "Failed to delete post");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response()
        }
    }
}

async fn list_revisions(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    match queries::get_post_by_id(&state.pool, id).await {
        Ok(Some(_)) => {}
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Post not found" })),
            )
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, post_id = id, "Failed to load post for revisions list");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    }

    match queries::list_post_revisions(&state.pool, id, 30).await {
        Ok(revisions) => (StatusCode::OK, Json(json!({ "revisions": revisions }))).into_response(),
        Err(err) => {
            tracing::error!(error = %err, post_id = id, "Failed to list post revisions");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response()
        }
    }
}

async fn get_revision(
    State(state): State<AppState>,
    Path((id, rev_id)): Path<(i64, i64)>,
) -> Response {
    match queries::get_post_revision(&state.pool, id, rev_id).await {
        Ok(Some(rev)) => (StatusCode::OK, Json(rev)).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Revision not found" })),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(error = %err, post_id = id, rev_id = rev_id, "Failed to get post revision");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response()
        }
    }
}

async fn restore_revision(
    State(state): State<AppState>,
    Path((id, rev_id)): Path<(i64, i64)>,
) -> Response {
    let existing = match queries::get_post_by_id(&state.pool, id).await {
        Ok(Some(p)) => p,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Post not found" })),
            )
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, post_id = id, "Failed to load post for revision restore");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };

    let rev = match queries::get_post_revision(&state.pool, id, rev_id).await {
        Ok(Some(r)) => r,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Revision not found" })),
            )
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, post_id = id, rev_id = rev_id, "Failed to load revision for restore");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };

    let active_tpl = match queries::get_active_template(&state.pool).await {
        Ok(Some(t)) => t,
        Ok(None) => {
            tracing::error!(post_id = id, rev_id = rev_id, "Active template not found in restore_revision");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Active template not found" })),
            )
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, post_id = id, rev_id = rev_id, "Failed to load active template in restore_revision");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Active template not found" })),
            )
                .into_response();
        }
    };

    let chrome = crate::routes::public::load_site_chrome(&state).await;
    let tag_names: Vec<String> = existing.tags.iter().map(|t| t.name.clone()).collect();
    let pub_raw = existing
        .post
        .published_at
        .as_deref()
        .unwrap_or(&existing.post.created_at);
    let meta = DocMeta {
        title: rev.title.clone(),
        summary: rev.summary.clone(),
        author: chrome.settings.author_name.clone(),
        published_at: crate::routes::public::format_date_display(pub_raw),
        updated_at: Utc::now().format("%Y-%m-%d").to_string(),
        slug: existing.post.slug.clone(),
        tags: tag_names.clone(),
    };

    let compiled = state
        .engine
        .compile_html_with_meta(&rev.source_typ, &active_tpl.typst_code, &meta)
        .await;
    if !compiled.ok && existing.post.status == "published" {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": "Typst compilation failed for restored revision",
                "diagnostics": compiled.diagnostics,
            })),
        )
            .into_response();
    }

    let toc_json = serde_json::to_string(&compiled.toc).unwrap_or_else(|_| "[]".to_string());
    let plain_text = extract_plain_text_from_html(&compiled.html);
    let content_hash = TypstEngine::compute_content_hash(&rev.source_typ, active_tpl.version);

    let input = UpdatePost {
        slug: existing.post.slug.clone(),
        title: rev.title,
        summary: rev.summary,
        source_typ: rev.source_typ,
        rendered_html: compiled.html,
        toc_json,
        status: existing.post.status.clone(),
        kind: existing.post.kind.clone(),
        pinned: existing.post.pinned != 0,
        allow_pdf: existing.post.allow_pdf != 0,
        allow_source: existing.post.allow_source != 0,
        plain_text,
        template_version: active_tpl.version,
        content_hash,
        published_at: existing.post.published_at.clone(),
        tags: tag_names,
    };

    match queries::update_post(&state.pool, id, &input).await {
        Ok(Some(updated)) => {
            state
                .engine
                .invalidate_pdf_cache_for_slug(&existing.post.slug);
            state.invalidate_site_cache();
            (
                StatusCode::OK,
                Json(json!({
                    "ok": true,
                    "post": updated,
                    "diagnostics": compiled.diagnostics,
                })),
            )
                .into_response()
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Post not found" })),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(error = %err, post_id = id, rev_id = rev_id, "Failed to restore post revision");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response()
        }
    }
}

fn generate_preview_token() -> String {
    let mut raw = [0u8; 24];
    OsRng.fill_bytes(&mut raw);
    URL_SAFE_NO_PAD.encode(raw)
}

#[derive(Debug, Deserialize, Default)]
struct CreatePreviewTokenRequest {
    ttl_hours: Option<i64>,
}

async fn list_preview_tokens(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    match queries::get_post_by_id(&state.pool, id).await {
        Ok(Some(_)) => {}
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Post not found" })),
            )
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, post_id = id, "Failed to load post for preview tokens list");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    }

    match queries::list_valid_preview_tokens_for_post(&state.pool, id).await {
        Ok(tokens) => {
            let items: Vec<Value> = tokens
                .into_iter()
                .map(|t| {
                    let url = format!("/preview/{}", t.token);
                    json!({
                        "token": t.token,
                        "url": url,
                        "expires_at": t.expires_at,
                        "created_at": t.created_at,
                    })
                })
                .collect();
            (StatusCode::OK, Json(json!({ "tokens": items }))).into_response()
        }
        Err(err) => {
            tracing::error!(error = %err, post_id = id, "Failed to list preview tokens");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response()
        }
    }
}

async fn create_preview_token(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    body: Bytes,
) -> Response {
    match queries::get_post_by_id(&state.pool, id).await {
        Ok(Some(_)) => {}
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Post not found" })),
            )
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, post_id = id, "Failed to load post for preview token creation");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    }

    let payload: CreatePreviewTokenRequest = if body.is_empty() {
        CreatePreviewTokenRequest::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };
    let ttl_hours = payload.ttl_hours.unwrap_or(72).clamp(1, 720);
    let token = generate_preview_token();
    let expires_at = (Utc::now() + Duration::hours(ttl_hours)).to_rfc3339();

    match queries::create_preview_token(&state.pool, id, &token, &expires_at).await {
        Ok(created) => {
            let url = format!("/preview/{}", created.token);
            (
                StatusCode::OK,
                Json(json!({
                    "token": created.token,
                    "url": url,
                    "expires_at": created.expires_at,
                    "created_at": created.created_at,
                })),
            )
                .into_response()
        }
        Err(err) => {
            tracing::error!(error = %err, post_id = id, "Failed to create preview token");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response()
        }
    }
}

async fn revoke_preview_tokens(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    match queries::get_post_by_id(&state.pool, id).await {
        Ok(Some(_)) => {}
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Post not found" })),
            )
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, post_id = id, "Failed to load post for preview token revocation");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    }

    match queries::delete_preview_tokens_for_post(&state.pool, id).await {
        Ok(revoked) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "revoked": revoked })),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(error = %err, post_id = id, "Failed to revoke preview tokens");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response()
        }
    }
}

#[derive(Debug, Deserialize)]
struct PreviewRequest {
    #[serde(default)]
    title: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    tags: Vec<String>,
    published_at: Option<String>,
    #[serde(default)]
    source_typ: String,
    template_code: Option<String>,
}

fn build_preview_doc_meta(payload: &PreviewRequest, author_name: &str) -> DocMeta {
    let published_at = payload
        .published_at
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(crate::routes::public::format_date_display)
        .unwrap_or_default();
    let updated_at = Utc::now().format("%Y-%m-%d").to_string();
    DocMeta {
        title: payload.title.trim().to_string(),
        summary: payload.summary.trim().to_string(),
        author: author_name.to_string(),
        published_at,
        updated_at,
        slug: payload.slug.trim().to_string(),
        tags: payload.tags.clone(),
    }
}

async fn resolve_preview_template(state: &AppState, override_code: Option<&str>) -> anyhow::Result<String> {
    if let Some(code) = override_code.filter(|s| !s.trim().is_empty()) {
        return Ok(code.to_string());
    }
    let active = queries::get_active_template(&state.pool)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Active template not found"))?;
    Ok(active.typst_code)
}

async fn preview_html(
    State(state): State<AppState>,
    Json(payload): Json<PreviewRequest>,
) -> Response {
    let tpl_code = match resolve_preview_template(&state, payload.template_code.as_deref()).await {
        Ok(c) => c,
        Err(err) => {
            tracing::error!(error = %err, "Failed to resolve template for HTML preview");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": err.to_string(), "diagnostics": [] })),
            )
                .into_response();
        }
    };

    let chrome = crate::routes::public::load_site_chrome(&state).await;
    let meta = build_preview_doc_meta(&payload, &chrome.settings.author_name);
    let out = state
        .engine
        .compile_html_with_meta(&payload.source_typ, &tpl_code, &meta)
        .await;
    (
        StatusCode::OK,
        Json(json!({
            "ok": out.ok,
            "html": out.html,
            "toc": out.toc,
            "diagnostics": out.diagnostics,
            "custom_css": chrome.custom_css,
        })),
    )
        .into_response()
}

async fn preview_pdf(
    State(state): State<AppState>,
    Json(payload): Json<PreviewRequest>,
) -> Response {
    let tpl_code = match resolve_preview_template(&state, payload.template_code.as_deref()).await {
        Ok(c) => c,
        Err(err) => {
            tracing::error!(error = %err, "Failed to resolve template for PDF preview");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": err.to_string(), "diagnostics": [] })),
            )
                .into_response();
        }
    };

    let settings = queries::get_site_settings(&state.pool)
        .await
        .unwrap_or_default();
    let allowed_hosts = remote_images::parse_allowed_hosts(&settings.pdf_allowed_image_hosts);
    let meta = build_preview_doc_meta(&payload, &settings.author_name);

    let out = state
        .engine
        .compile_pdf_with_meta(&payload.source_typ, &tpl_code, &allowed_hosts, &meta)
        .await;

    if !out.ok {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": "PDF compilation failed",
                "diagnostics": out.diagnostics,
            })),
        )
            .into_response();
    }

    let mut resp = (StatusCode::OK, out.pdf).into_response();
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/pdf"));
    resp.headers_mut().insert(
        CONTENT_DISPOSITION,
        HeaderValue::from_static("inline; filename=\"preview.pdf\""),
    );
    resp
}

async fn get_default_template() -> Response {
    (
        StatusCode::OK,
        Json(json!({
            "typst_code": DEFAULT_GLOBAL_TEMPLATE,
            "custom_css": DEFAULT_CUSTOM_CSS,
        })),
    )
        .into_response()
}

async fn get_template(State(state): State<AppState>) -> Response {
    let active = queries::get_active_template(&state.pool).await;
    let history = queries::list_template_summaries(&state.pool, 50).await;

    match (active, history) {
        (Ok(Some(active_tpl)), Ok(hist)) => (
            StatusCode::OK,
            Json(json!({
                "active": active_tpl,
                "history": hist,
            })),
        )
            .into_response(),
        (active_res, history_res) => {
            tracing::error!(
                active_err = ?active_res.as_ref().err(),
                history_err = ?history_res.as_ref().err(),
                "Failed to load template"
            );
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Failed to load template" })),
            )
                .into_response()
        }
    }
}

#[derive(Debug, Deserialize)]
struct UpdateTemplateRequest {
    typst_code: String,
    #[serde(default)]
    custom_css: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    recompile_all: bool,
}

async fn update_template(
    State(state): State<AppState>,
    Json(payload): Json<UpdateTemplateRequest>,
) -> Response {
    if let Err(diags) = state.engine.validate_template(&payload.typst_code).await {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": "Template trial compilation failed",
                "diagnostics": diags,
            })),
        )
            .into_response();
    }

    let note = if payload.note.trim().is_empty() {
        "Updated template".to_string()
    } else {
        payload.note.trim().to_string()
    };

    let created = match queries::create_template_version(
        &state.pool,
        &payload.typst_code,
        &payload.custom_css,
        &note,
    )
    .await
    {
        Ok(t) => t,
        Err(err) => {
            tracing::error!(error = %err, "Failed to save template version");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };

    state.invalidate_site_cache();
    state.engine.invalidate_all_pdf_cache();

    let mut recompile_started = false;
    if payload.recompile_all {
        recompile_started = spawn_recompile_all(state.clone(), created.version, created.typst_code.clone());
    }

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "version": created.version,
            "template": created,
            "recompile_started": recompile_started,
        })),
    )
        .into_response()
}

#[derive(Debug, Deserialize, Default)]
struct RollbackRequest {
    #[serde(default)]
    recompile_all: bool,
    note: Option<String>,
}

async fn rollback_template(
    State(state): State<AppState>,
    Path(version): Path<i64>,
    body: Bytes,
) -> Response {
    let payload: RollbackRequest = if body.is_empty() {
        RollbackRequest::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };

    let target = match queries::get_template_by_version(&state.pool, version).await {
        Ok(Some(t)) => t,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": format!("Template version {version} not found") })),
            )
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, version = version, "Failed to load template version for rollback");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };

    let note = payload
        .note
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("Rollback to v{version}"));

    let created = match queries::create_template_version(
        &state.pool,
        &target.typst_code,
        &target.custom_css,
        &note,
    )
    .await
    {
        Ok(t) => t,
        Err(err) => {
            tracing::error!(error = %err, version = version, "Failed to create rollback template version");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };

    state.invalidate_site_cache();
    state.engine.invalidate_all_pdf_cache();

    let mut recompile_started = false;
    if payload.recompile_all {
        recompile_started = spawn_recompile_all(state.clone(), created.version, created.typst_code.clone());
    }

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "version": created.version,
            "template": created,
            "recompile_started": recompile_started,
        })),
    )
        .into_response()
}

fn is_recompile_stale(state: &AppState, generation: u64) -> bool {
    state.recompile_generation.load(Ordering::SeqCst) != generation
}

fn spawn_recompile_all(state: AppState, version: i64, template_code: String) -> bool {
    let generation = {
        let mut status = state.recompile_status.write();
        let generation = state.recompile_generation.fetch_add(1, Ordering::SeqCst) + 1;
        *status = RecompileStatus {
            running: true,
            total: 0,
            done: 0,
            failed: Vec::new(),
            started_at: Some(Utc::now().to_rfc3339()),
            finished_at: None,
        };
        generation
    };

    tokio::spawn(async move {
        if is_recompile_stale(&state, generation) {
            return;
        }

        let posts = match queries::list_all_published_full(&state.pool).await {
            Ok(p) => p,
            Err(err) => {
                let mut status = state.recompile_status.write();
                if !is_recompile_stale(&state, generation) {
                    status.running = false;
                    status.finished_at = Some(Utc::now().to_rfc3339());
                    status.failed.push(RecompileFailure {
                        post_id: 0,
                        slug: String::new(),
                        title: "Database query".to_string(),
                        error: err.to_string(),
                    });
                }
                return;
            }
        };

        let settings = queries::get_site_settings(&state.pool)
            .await
            .unwrap_or_default();

        {
            let mut status = state.recompile_status.write();
            if is_recompile_stale(&state, generation) {
                return;
            }
            status.total = posts.len();
        }

        for post in posts {
            if is_recompile_stale(&state, generation) {
                return;
            }

            let tags = queries::get_tags_for_post(&state.pool, post.id)
                .await
                .unwrap_or_default();
            let meta = crate::routes::public::build_doc_meta(&post, &tags, &settings);

            let compiled = state
                .engine
                .compile_html_with_meta(&post.source_typ, &template_code, &meta)
                .await;

            if is_recompile_stale(&state, generation) {
                return;
            }

            if compiled.ok {
                let toc_json =
                    serde_json::to_string(&compiled.toc).unwrap_or_else(|_| "[]".to_string());
                let plain_text = extract_plain_text_from_html(&compiled.html);
                let content_hash = TypstEngine::compute_content_hash(&post.source_typ, version);
                if let Err(err) = queries::update_post_compiled(
                    &state.pool,
                    post.id,
                    &compiled.html,
                    &toc_json,
                    &plain_text,
                    version,
                    &content_hash,
                )
                .await
                {
                    let mut status = state.recompile_status.write();
                    if state.recompile_generation.load(Ordering::SeqCst) != generation {
                        return;
                    }
                    status.failed.push(RecompileFailure {
                        post_id: post.id,
                        slug: post.slug.clone(),
                        title: post.title.clone(),
                        error: err.to_string(),
                    });
                } else {
                    state.engine.invalidate_pdf_cache_for_slug(&post.slug);
                }
            } else {
                let err_msg = compiled
                    .diagnostics
                    .iter()
                    .filter(|d| d.severity == "error")
                    .map(|d| d.message.as_str())
                    .collect::<Vec<_>>()
                    .join("; ");
                let mut status = state.recompile_status.write();
                if state.recompile_generation.load(Ordering::SeqCst) != generation {
                    return;
                }
                status.failed.push(RecompileFailure {
                    post_id: post.id,
                    slug: post.slug,
                    title: post.title,
                    error: if err_msg.is_empty() {
                        "Compilation failed".to_string()
                    } else {
                        err_msg
                    },
                });
            }

            let mut status = state.recompile_status.write();
            if state.recompile_generation.load(Ordering::SeqCst) != generation {
                return;
            }
            status.done += 1;
        }

        state.invalidate_site_cache();

        let mut status = state.recompile_status.write();
        if state.recompile_generation.load(Ordering::SeqCst) == generation {
            status.running = false;
            status.finished_at = Some(Utc::now().to_rfc3339());
        }
    });

    true
}

async fn recompile_status(State(state): State<AppState>) -> Json<RecompileStatus> {
    Json(state.recompile_status.read().clone())
}

fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if let Some(ext) = remote_images::detect_image_magic(bytes) {
        return match ext {
            "png" => Some("image/png"),
            "jpg" => Some("image/jpeg"),
            "gif" => Some("image/gif"),
            "webp" => Some("image/webp"),
            "svg" => Some("image/svg+xml"),
            _ => None,
        };
    }
    if bytes.len() >= 12
        && &bytes[4..8] == b"ftyp"
        && (&bytes[8..12] == b"avif" || &bytes[8..12] == b"avis")
    {
        return Some("image/avif");
    }
    None
}

async fn upload_image_handler(State(state): State<AppState>, mut multipart: Multipart) -> Response {
    let max_bytes = state.config.max_upload_bytes();
    let mut file_name = "image.png".to_string();
    let mut file_bytes: Option<Vec<u8>> = None;

    while let Ok(Some(field)) = multipart.next_field().await {
        if field.name() != Some("file") {
            continue;
        }
        if let Some(name) = field.file_name() {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                file_name = trimmed.to_string();
            }
        }
        match field.bytes().await {
            Ok(data) => {
                if data.len() > max_bytes {
                    return (
                        StatusCode::PAYLOAD_TOO_LARGE,
                        Json(json!({
                            "error": format!("File exceeds maximum size of {} MB", state.config.max_upload_mb)
                        })),
                    )
                        .into_response();
                }
                file_bytes = Some(data.to_vec());
            }
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": format!("Failed to read uploaded file: {err}") })),
                )
                    .into_response();
            }
        }
        break;
    }

    let Some(bytes) = file_bytes else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Missing multipart field 'file'" })),
        )
            .into_response();
    };

    if bytes.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Uploaded file is empty" })),
        )
            .into_response();
    }

    let Some(effective_mime) = sniff_image_mime(&bytes) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Unsupported or invalid image format" })),
        )
            .into_response();
    };

    let settings = queries::get_site_settings(&state.pool)
        .await
        .unwrap_or_default();
    let uploader_cfg: UploaderConfig =
        serde_json::from_str(&settings.uploader_config).unwrap_or_default();

    match uploader::upload_image(
        &state.upload_http_client,
        &uploader_cfg,
        &file_name,
        effective_mime,
        bytes,
    )
    .await
    {
        Ok(res) => (StatusCode::OK, Json(res)).into_response(),
        Err(err) => {
            tracing::error!(error = %err, "Image upload failed");
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": format!("Upload failed: {err}") })),
            )
                .into_response()
        }
    }
}

fn parse_uploader_config_value(val: &Value) -> Result<UploaderConfig, String> {
    match val {
        Value::String(s) => serde_json::from_str::<UploaderConfig>(s).map_err(|e| e.to_string()),
        other => serde_json::from_value::<UploaderConfig>(other.clone()).map_err(|e| e.to_string()),
    }
}

async fn get_settings(State(state): State<AppState>) -> Response {
    let settings = match queries::get_site_settings(&state.pool).await {
        Ok(s) => s,
        Err(err) => {
            tracing::error!(error = %err, "Failed to load site settings");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };

    let uploader_cfg: UploaderConfig =
        serde_json::from_str(&settings.uploader_config).unwrap_or_default();
    let masked = uploader_cfg.masked();

    (
        StatusCode::OK,
        Json(json!({
            "site_title": settings.site_title,
            "site_subtitle": settings.site_subtitle,
            "site_url": settings.site_url,
            "author_name": settings.author_name,
            "pdf_allowed_image_hosts": settings.pdf_allowed_image_hosts,
            "giscus_repo": settings.giscus_repo,
            "giscus_repo_id": settings.giscus_repo_id,
            "giscus_category": settings.giscus_category,
            "giscus_category_id": settings.giscus_category_id,
            "uploader_config": masked,
        })),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
struct UpdateSettingsRequest {
    site_title: String,
    site_subtitle: String,
    site_url: String,
    author_name: String,
    pdf_allowed_image_hosts: String,
    uploader_config: Value,
    #[serde(default)]
    giscus_repo: Option<String>,
    #[serde(default)]
    giscus_repo_id: Option<String>,
    #[serde(default)]
    giscus_category: Option<String>,
    #[serde(default)]
    giscus_category_id: Option<String>,
}

async fn update_settings(
    State(state): State<AppState>,
    Json(payload): Json<UpdateSettingsRequest>,
) -> Response {
    let existing = queries::get_site_settings(&state.pool)
        .await
        .unwrap_or_default();
    let existing_uploader: UploaderConfig =
        serde_json::from_str(&existing.uploader_config).unwrap_or_default();

    let mut incoming_uploader = match parse_uploader_config_value(&payload.uploader_config) {
        Ok(cfg) => cfg,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("Invalid uploader_config: {err}") })),
            )
                .into_response();
        }
    };
    incoming_uploader.merge_secrets(&existing_uploader);

    let uploader_json = match serde_json::to_string(&incoming_uploader) {
        Ok(s) => s,
        Err(err) => {
            tracing::error!(error = %err, "Failed to serialize uploader_config");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Serialization error: {err}") })),
            )
                .into_response();
        }
    };

    let updated = SiteSettings {
        site_title: payload.site_title.trim().to_string(),
        site_subtitle: payload.site_subtitle.trim().to_string(),
        site_url: payload.site_url.trim().trim_end_matches('/').to_string(),
        author_name: payload.author_name.trim().to_string(),
        pdf_allowed_image_hosts: payload.pdf_allowed_image_hosts.trim().to_string(),
        uploader_config: uploader_json,
        giscus_repo: payload
            .giscus_repo
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| existing.giscus_repo.clone()),
        giscus_repo_id: payload
            .giscus_repo_id
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| existing.giscus_repo_id.clone()),
        giscus_category: payload
            .giscus_category
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| existing.giscus_category.clone()),
        giscus_category_id: payload
            .giscus_category_id
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| existing.giscus_category_id.clone()),
    };

    if let Err(err) = queries::save_site_settings(&state.pool, &updated).await {
        tracing::error!(error = %err, "Failed to save site settings");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Database error: {err}") })),
        )
            .into_response();
    }

    state.invalidate_site_cache();
    if existing.author_name != updated.author_name
        || existing.pdf_allowed_image_hosts != updated.pdf_allowed_image_hosts
    {
        state.engine.invalidate_all_pdf_cache();
    }

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "site_title": updated.site_title,
            "site_subtitle": updated.site_subtitle,
            "site_url": updated.site_url,
            "author_name": updated.author_name,
            "pdf_allowed_image_hosts": updated.pdf_allowed_image_hosts,
            "giscus_repo": updated.giscus_repo,
            "giscus_repo_id": updated.giscus_repo_id,
            "giscus_category": updated.giscus_category,
            "giscus_category_id": updated.giscus_category_id,
            "uploader_config": incoming_uploader.masked(),
        })),
    )
        .into_response()
}

#[derive(Debug, Deserialize, Default)]
struct TestUploaderRequest {
    uploader_config: Option<Value>,
}

async fn test_uploader(State(state): State<AppState>, body: Bytes) -> Response {
    let existing = queries::get_site_settings(&state.pool)
        .await
        .unwrap_or_default();
    let existing_uploader: UploaderConfig =
        serde_json::from_str(&existing.uploader_config).unwrap_or_default();

    let payload: TestUploaderRequest = if body.is_empty() {
        TestUploaderRequest::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };

    let cfg = match payload.uploader_config {
        Some(val) => match parse_uploader_config_value(&val) {
            Ok(mut c) => {
                c.merge_secrets(&existing_uploader);
                c
            }
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "ok": false,
                        "status": Value::Null,
                        "message": format!("Invalid uploader_config: {err}"),
                    })),
                )
                    .into_response();
            }
        },
        None => existing_uploader,
    };

    let res = uploader::test_uploader(&state.upload_http_client, &cfg).await;
    (StatusCode::OK, Json(res)).into_response()
}

async fn list_sessions(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let current_hash =
        auth::extract_session_token_from_headers(&headers).map(|t| auth::hash_session_token(&t));
    let password_managed_by_env =
        state.config.admin_password.is_some() || state.config.admin_password_hash.is_some();

    match queries::list_valid_sessions(&state.pool).await {
        Ok(sessions) => {
            let items: Vec<Value> = sessions
                .into_iter()
                .map(|s| {
                    let id_prefix: String = s.token_hash.chars().take(12).collect();
                    let is_current = current_hash.as_deref() == Some(s.token_hash.as_str());
                    json!({
                        "id_prefix": id_prefix,
                        "created_at": s.created_at,
                        "expires_at": s.expires_at,
                        "is_current": is_current,
                    })
                })
                .collect();
            (
                StatusCode::OK,
                Json(json!({
                    "password_managed_by_env": password_managed_by_env,
                    "sessions": items,
                })),
            )
                .into_response()
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to list active sessions");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response()
        }
    }
}

async fn revoke_other_sessions(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(token) = auth::extract_session_token_from_headers(&headers) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Authentication required" })),
        )
            .into_response();
    };
    let current_hash = auth::hash_session_token(&token);

    match queries::delete_other_sessions(&state.pool, &current_hash).await {
        Ok(revoked) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "revoked": revoked })),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(error = %err, "Failed to revoke other sessions");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response()
        }
    }
}

#[derive(Debug, Deserialize)]
struct ChangePasswordRequest {
    current_password: String,
    new_password: String,
    #[serde(default)]
    revoke_other_sessions: bool,
}

async fn change_password(
    State(state): State<AppState>,
    extensions: axum::http::Extensions,
    headers: HeaderMap,
    Json(payload): Json<ChangePasswordRequest>,
) -> Response {
    if state.config.admin_password.is_some() || state.config.admin_password_hash.is_some() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "Admin password is managed via environment variables (ADMIN_PASSWORD / ADMIN_PASSWORD_HASH)"
            })),
        )
            .into_response();
    }

    if payload.new_password.len() < 8 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "New password must be at least 8 characters long" })),
        )
            .into_response();
    }
    if payload.new_password.len() > 256 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "New password must be at most 256 characters long" })),
        )
            .into_response();
    }

    let peer_ip = extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip());
    let pw_key = format!(
        "pwchange:{}",
        auth::extract_client_key_with_peer(&headers, peer_ip, state.config.trust_proxy_headers)
    );
    if let Err(retry_after) = state.login_limiter.lock().check_allowed(&pw_key) {
        let mut resp = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "error": format!("Too many password attempts. Please retry in {retry_after} seconds."),
                "retry_after": retry_after,
            })),
        )
            .into_response();
        if let Ok(val) = HeaderValue::from_str(&retry_after.to_string()) {
            resp.headers_mut().insert(RETRY_AFTER, val);
        }
        return resp;
    }

    let current_hash = state.admin_password_hash.read().clone();
    let candidate_current = payload.current_password.clone();
    let current_ok = tokio::task::spawn_blocking(move || {
        auth::verify_password(&candidate_current, &current_hash)
    })
    .await
    .unwrap_or(false);

    if !current_ok {
        state.login_limiter.lock().record_failure(&pw_key);
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Current password is incorrect" })),
        )
            .into_response();
    }
    state.login_limiter.lock().record_success(&pw_key);

    let candidate_new = payload.new_password.clone();
    let new_hash = match tokio::task::spawn_blocking(move || auth::hash_password(&candidate_new))
        .await
    {
        Ok(Ok(h)) => h,
        Ok(Err(err)) => {
            tracing::error!(error = %err, "Failed to hash new admin password");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Failed to hash password: {err}") })),
            )
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, "Password hashing task panicked");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Failed to hash password: {err}") })),
            )
                .into_response();
        }
    };

    if let Err(err) =
        queries::set_setting(&state.pool, auth::ADMIN_PASSWORD_HASH_SETTING, &new_hash).await
    {
        tracing::error!(error = %err, "Failed to save new admin password hash");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Failed to save password: {err}") })),
        )
            .into_response();
    }

    *state.admin_password_hash.write() = new_hash;

    let mut revoked: u64 = 0;
    if payload.revoke_other_sessions {
        if let Some(token) = auth::extract_session_token_from_headers(&headers) {
            let current_token_hash = auth::hash_session_token(&token);
            if let Ok(count) =
                queries::delete_other_sessions(&state.pool, &current_token_hash).await
            {
                revoked = count;
            }
        }
    }

    (
        StatusCode::OK,
        Json(json!({ "ok": true, "revoked": revoked })),
    )
        .into_response()
}

async fn export_all(State(state): State<AppState>) -> Response {
    let settings = match queries::get_site_settings(&state.pool).await {
        Ok(s) => s,
        Err(err) => {
            tracing::error!(error = %err, "Failed to load site settings for export");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };
    let templates = match queries::list_all_templates(&state.pool).await {
        Ok(t) => t,
        Err(err) => {
            tracing::error!(error = %err, "Failed to load templates for export");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };
    let posts = match queries::list_all_posts_with_tags(&state.pool).await {
        Ok(p) => p,
        Err(err) => {
            tracing::error!(error = %err, "Failed to load posts for export");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };

    let uploader_cfg: UploaderConfig =
        serde_json::from_str(&settings.uploader_config).unwrap_or_default();
    let masked_uploader = uploader_cfg.masked();
    let now = Utc::now();

    let export_payload = json!({
        "format_version": 1,
        "exported_at": now.to_rfc3339(),
        "settings": {
            "site_title": settings.site_title,
            "site_subtitle": settings.site_subtitle,
            "site_url": settings.site_url,
            "author_name": settings.author_name,
            "pdf_allowed_image_hosts": settings.pdf_allowed_image_hosts,
            "giscus_repo": settings.giscus_repo,
            "giscus_repo_id": settings.giscus_repo_id,
            "giscus_category": settings.giscus_category,
            "giscus_category_id": settings.giscus_category_id,
            "uploader_config": masked_uploader,
        },
        "templates": templates,
        "posts": posts,
    });

    let body = match serde_json::to_vec_pretty(&export_payload) {
        Ok(b) => b,
        Err(err) => {
            tracing::error!(error = %err, "Failed to serialize export JSON");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Serialization error: {err}") })),
            )
                .into_response();
        }
    };

    let filename = format!("typress-export-{}.json", now.format("%Y%m%d"));
    let mut resp = (StatusCode::OK, body).into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    if let Ok(cd) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        resp.headers_mut().insert(CONTENT_DISPOSITION, cd);
    }
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

#[derive(Debug, Deserialize)]
struct ImportBackupWrapper {
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    import_settings: bool,
    #[serde(default)]
    import_templates: bool,
    backup: ExportBundle,
}

#[derive(Debug, Deserialize)]
struct ExportBundle {
    format_version: i64,
    #[serde(default)]
    settings: Option<ImportSettingsPayload>,
    #[serde(default)]
    templates: Vec<ImportTemplatePayload>,
    #[serde(default)]
    posts: Vec<ImportPostPayload>,
}

#[derive(Debug, Deserialize)]
struct ImportSettingsPayload {
    #[serde(default)]
    site_title: Option<String>,
    #[serde(default)]
    site_subtitle: Option<String>,
    #[serde(default)]
    site_url: Option<String>,
    #[serde(default)]
    author_name: Option<String>,
    #[serde(default)]
    pdf_allowed_image_hosts: Option<String>,
    #[serde(default)]
    uploader_config: Option<Value>,
    #[serde(default)]
    giscus_repo: Option<String>,
    #[serde(default)]
    giscus_repo_id: Option<String>,
    #[serde(default)]
    giscus_category: Option<String>,
    #[serde(default)]
    giscus_category_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ImportTemplatePayload {
    typst_code: String,
    #[serde(default)]
    custom_css: String,
    #[serde(default)]
    is_active: i64,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ImportTag {
    Name(String),
    Obj { name: String },
}

impl ImportTag {
    fn into_name(self) -> String {
        match self {
            ImportTag::Name(s) => s,
            ImportTag::Obj { name } => name,
        }
    }
}

#[derive(Debug, Deserialize)]
struct ImportPostPayload {
    title: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    source_typ: String,
    #[serde(default = "default_status")]
    status: String,
    #[serde(default = "default_kind")]
    kind: String,
    #[serde(default)]
    pinned: Value,
    #[serde(default)]
    allow_pdf: Option<Value>,
    #[serde(default)]
    allow_source: Value,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    tags: Vec<ImportTag>,
}

fn json_value_to_bool(val: &Value, default: bool) -> bool {
    match val {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64().map(|v| v != 0).unwrap_or(default),
        Value::String(s) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Value::Null => default,
        _ => default,
    }
}

async fn import_backup(State(state): State<AppState>, Json(raw): Json<Value>) -> Response {
    let (mode, import_settings, import_templates, bundle): (String, bool, bool, ExportBundle) =
        if raw.get("backup").is_some() {
            match serde_json::from_value::<ImportBackupWrapper>(raw) {
                Ok(w) => {
                    let m = match w.mode.as_deref().map(str::trim) {
                        Some("overwrite") => "overwrite".to_string(),
                        Some("skip_existing") | Some("") | None => "skip_existing".to_string(),
                        Some(other) => {
                            return (
                                StatusCode::BAD_REQUEST,
                                Json(json!({ "error": format!("Invalid import mode: {other}") })),
                            )
                                .into_response();
                        }
                    };
                    (m, w.import_settings, w.import_templates, w.backup)
                }
                Err(err) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": format!("Invalid backup wrapper: {err}") })),
                    )
                        .into_response();
                }
            }
        } else {
            match serde_json::from_value::<ExportBundle>(raw) {
                Ok(b) => ("skip_existing".to_string(), false, false, b),
                Err(err) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": format!("Invalid backup JSON: {err}") })),
                    )
                        .into_response();
                }
            }
        };

    if bundle.format_version != 1 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("Unsupported backup format_version: {} (expected 1)", bundle.format_version)
            })),
        )
            .into_response();
    }

    if bundle.posts.len() > 5000 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("Too many posts in backup ({} > 5000 limit)", bundle.posts.len())
            })),
        )
            .into_response();
    }

    let mut warnings: Vec<String> = Vec::new();
    let mut template_imported = false;
    let mut settings_imported = false;
    let mut created_posts: usize = 0;
    let mut updated_posts: usize = 0;
    let mut skipped_posts: usize = 0;

    if import_templates && !bundle.templates.is_empty() {
        let candidate = bundle
            .templates
            .iter()
            .rev()
            .find(|t| t.is_active != 0)
            .or_else(|| bundle.templates.last());
        if let Some(tpl) = candidate {
            if let Err(diags) = state.engine.validate_template(&tpl.typst_code).await {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "ok": false,
                        "error": "Imported template failed trial compilation",
                        "diagnostics": diags,
                    })),
                )
                    .into_response();
            }
            if let Err(err) = queries::create_template_version(
                &state.pool,
                &tpl.typst_code,
                &tpl.custom_css,
                "Imported from backup",
            )
            .await
            {
                tracing::error!(error = %err, "Failed to save imported template");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Database error: {err}") })),
                )
                    .into_response();
            }
            template_imported = true;
        }
    }

    if import_settings {
        if let Some(incoming_settings) = bundle.settings {
            let existing = match queries::get_site_settings(&state.pool).await {
                Ok(s) => s,
                Err(err) => {
                    tracing::error!(error = %err, "Failed to load existing settings during import");
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "error": format!("Database error: {err}") })),
                    )
                        .into_response();
                }
            };
            let existing_uploader: UploaderConfig =
                serde_json::from_str(&existing.uploader_config).unwrap_or_default();

            let uploader_json = if let Some(val) = incoming_settings.uploader_config {
                match parse_uploader_config_value(&val) {
                    Ok(mut cfg) => {
                        cfg.merge_secrets(&existing_uploader);
                        match serde_json::to_string(&cfg) {
                            Ok(s) => s,
                            Err(err) => {
                                tracing::error!(error = %err, "Failed to serialize imported uploader_config");
                                return (
                                    StatusCode::INTERNAL_SERVER_ERROR,
                                    Json(json!({ "error": format!("Serialization error: {err}") })),
                                )
                                    .into_response();
                            }
                        }
                    }
                    Err(err) => {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({ "error": format!("Invalid imported uploader_config: {err}") })),
                        )
                            .into_response();
                    }
                }
            } else {
                existing.uploader_config.clone()
            };

            let updated_settings = SiteSettings {
                site_title: incoming_settings
                    .site_title
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| existing.site_title.clone()),
                site_subtitle: incoming_settings
                    .site_subtitle
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|| existing.site_subtitle.clone()),
                site_url: incoming_settings
                    .site_url
                    .map(|s| s.trim().trim_end_matches('/').to_string())
                    .unwrap_or_else(|| existing.site_url.clone()),
                author_name: incoming_settings
                    .author_name
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|| existing.author_name.clone()),
                pdf_allowed_image_hosts: incoming_settings
                    .pdf_allowed_image_hosts
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|| existing.pdf_allowed_image_hosts.clone()),
                uploader_config: uploader_json,
                giscus_repo: incoming_settings
                    .giscus_repo
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|| existing.giscus_repo.clone()),
                giscus_repo_id: incoming_settings
                    .giscus_repo_id
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|| existing.giscus_repo_id.clone()),
                giscus_category: incoming_settings
                    .giscus_category
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|| existing.giscus_category.clone()),
                giscus_category_id: incoming_settings
                    .giscus_category_id
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|| existing.giscus_category_id.clone()),
            };

            if let Err(err) = queries::save_site_settings(&state.pool, &updated_settings).await {
                tracing::error!(error = %err, "Failed to save imported site settings");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Database error: {err}") })),
                )
                    .into_response();
            }
            settings_imported = true;
        }
    }

    let active_tpl = match queries::get_active_template(&state.pool).await {
        Ok(Some(t)) => t,
        Ok(None) => {
            tracing::error!("Active template not found during backup import");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Active template not found" })),
            )
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to load active template during backup import");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Active template not found" })),
            )
                .into_response();
        }
    };
    let settings = queries::get_site_settings(&state.pool)
        .await
        .unwrap_or_default();
    let now_date = Utc::now().format("%Y-%m-%d").to_string();

    for p in bundle.posts {
        let title = p.title.trim().to_string();
        if title.is_empty() {
            warnings.push("跳过一篇标题为空的文章记录".to_string());
            skipped_posts += 1;
            continue;
        }
        let slug = sanitize_slug(&p.slug, &title);
        let kind = normalize_kind(&p.kind).to_string();
        if kind == "page" && (is_reserved_page_slug(&slug) || is_reserved_page_slug(&p.slug)) {
            warnings.push(format!(
                "独立页面《{title}》使用了保留 slug「{slug}」，已跳过"
            ));
            skipped_posts += 1;
            continue;
        }

        let existing = match queries::get_post_by_slug(&state.pool, &slug).await {
            Ok(e) => e,
            Err(err) => {
                tracing::error!(error = %err, slug = %slug, "Failed to check existing post during import");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Database error: {err}") })),
                )
                    .into_response();
            }
        };

        if existing.is_some() && mode == "skip_existing" {
            skipped_posts += 1;
            continue;
        }

        let mut status = normalize_status(&p.status).to_string();
        let published_at = match normalize_published_at(p.published_at) {
            Ok(v) => v,
            Err(_) => {
                warnings.push(format!(
                    "《{title}》({slug}) 的发布时间格式无效，已忽略该时间字段"
                ));
                None
            }
        };
        let pinned = json_value_to_bool(&p.pinned, false);
        let allow_pdf = p
            .allow_pdf
            .as_ref()
            .map(|v| json_value_to_bool(v, true))
            .unwrap_or(true);
        let allow_source = json_value_to_bool(&p.allow_source, false);
        let tags: Vec<String> = p
            .tags
            .into_iter()
            .map(ImportTag::into_name)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let pub_date = published_at
            .as_deref()
            .map(crate::routes::public::format_date_display)
            .unwrap_or_else(|| now_date.clone());
        let meta = DocMeta {
            title: title.clone(),
            summary: p.summary.clone(),
            author: settings.author_name.clone(),
            published_at: pub_date,
            updated_at: now_date.clone(),
            slug: slug.clone(),
            tags: tags.clone(),
        };

        let compiled = state
            .engine
            .compile_html_with_meta(&p.source_typ, &active_tpl.typst_code, &meta)
            .await;
        if !compiled.ok && status == "published" {
            status = "draft".to_string();
            warnings.push(format!(
                "《{title}》({slug}) 编译失败，已自动降级保存为草稿"
            ));
        }

        let toc_json = serde_json::to_string(&compiled.toc).unwrap_or_else(|_| "[]".to_string());
        let plain_text = extract_plain_text_from_html(&compiled.html);
        let content_hash = TypstEngine::compute_content_hash(&p.source_typ, active_tpl.version);

        if let Some(ex) = existing {
            let input = UpdatePost {
                slug: slug.clone(),
                title,
                summary: p.summary,
                source_typ: p.source_typ,
                rendered_html: compiled.html,
                toc_json,
                status,
                kind,
                pinned,
                allow_pdf,
                allow_source,
                plain_text,
                template_version: active_tpl.version,
                content_hash,
                published_at,
                tags,
            };
            if let Err(err) = queries::update_post(&state.pool, ex.post.id, &input).await {
                tracing::error!(error = %err, slug = %slug, "Failed to overwrite post during import");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Database error: {err}") })),
                )
                    .into_response();
            }
            updated_posts += 1;
        } else {
            let input = NewPost {
                slug: slug.clone(),
                title,
                summary: p.summary,
                source_typ: p.source_typ,
                rendered_html: compiled.html,
                toc_json,
                status,
                kind,
                pinned,
                allow_pdf,
                allow_source,
                plain_text,
                template_version: active_tpl.version,
                content_hash,
                published_at,
                tags,
            };
            if let Err(err) = queries::create_post(&state.pool, &input).await {
                tracing::error!(error = %err, slug = %slug, "Failed to create post during import");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Database error: {err}") })),
                )
                    .into_response();
            }
            created_posts += 1;
        }
    }

    state.invalidate_site_cache();
    state.engine.invalidate_all_pdf_cache();

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "created_posts": created_posts,
            "updated_posts": updated_posts,
            "skipped_posts": skipped_posts,
            "template_imported": template_imported,
            "settings_imported": settings_imported,
            "warnings": warnings,
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniff_image_mime_validates_magic_bytes_strictly() {
        assert_eq!(
            sniff_image_mime(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"),
            Some("image/png")
        );
        assert_eq!(sniff_image_mime(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(sniff_image_mime(b"GIF89a\x01\x00"), Some("image/gif"));
        assert_eq!(sniff_image_mime(b"RIFF\x10\x00\x00\x00WEBP"), Some("image/webp"));
        assert_eq!(
            sniff_image_mime(b"\x00\x00\x00\x1cftypavif\x00\x00\x00\x00"),
            Some("image/avif")
        );
        assert_eq!(
            sniff_image_mime(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"),
            Some("image/svg+xml")
        );
        assert_eq!(sniff_image_mime(b"<!DOCTYPE html><html><svg></svg></html>"), None);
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
            assert!(is_reserved_page_slug(slug), "expected {slug} to be reserved");
        }
        assert!(!is_reserved_page_slug("about"));
        assert!(!is_reserved_page_slug("now"));
        assert!(!is_reserved_page_slug("links"));
    }

    #[test]
    fn normalize_published_at_handles_empty_offsets_and_invalid() {
        assert_eq!(normalize_published_at(None).unwrap(), None);
        assert_eq!(normalize_published_at(Some("   ".to_string())).unwrap(), None);
        let normalized = normalize_published_at(Some("2026-06-01T16:30:00+08:00".to_string()))
            .unwrap()
            .unwrap();
        assert_eq!(normalized, "2026-06-01T08:30:00+00:00");
        assert!(normalize_published_at(Some("not-a-timestamp".to_string())).is_err());
    }
}
