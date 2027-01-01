use argon2::password_hash::rand_core::{OsRng, RngCore};
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::db::models::{NewPost, PostFilter, UpdatePost};
use crate::db::queries;
use crate::typst_engine::html_post::extract_plain_text_from_html;
use crate::typst_engine::{DocMeta, TypstEngine};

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

#[derive(Debug, Deserialize)]
pub(super) struct AdminPostsQuery {
    pub status: Option<String>,
    pub kind: Option<String>,
    pub tag: Option<String>,
    pub q: Option<String>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

pub(super) async fn list_posts(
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

pub(super) async fn get_post(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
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
pub(super) struct PostPayload {
    pub title: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub source_typ: String,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default = "default_true")]
    pub allow_pdf: bool,
    #[serde(default)]
    pub allow_source: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    pub published_at: Option<String>,
}

pub(super) fn default_status() -> String {
    "draft".to_string()
}

pub(super) fn default_kind() -> String {
    "post".to_string()
}

fn default_true() -> bool {
    true
}

pub(super) fn sanitize_slug(raw: &str, fallback_title: &str) -> String {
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

pub(super) fn normalize_status(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("published") {
        "published"
    } else {
        "draft"
    }
}

pub(super) fn normalize_kind(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("page") {
        "page"
    } else {
        "post"
    }
}

pub(super) fn is_reserved_page_slug(slug: &str) -> bool {
    let lower = slug.trim().to_ascii_lowercase();
    RESERVED_PAGE_SLUGS.contains(&lower.as_str())
}

pub(super) fn normalize_published_at(raw: Option<String>) -> Result<Option<String>, String> {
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

pub(super) async fn create_post(
    State(state): State<AppState>,
    Json(payload): Json<PostPayload>,
) -> Response {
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

pub(super) async fn update_post(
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
                state
                    .engine
                    .invalidate_pdf_cache_for_slug(&updated.post.slug);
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

pub(super) async fn delete_post(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    match queries::delete_post(&state.pool, id).await {
        Ok(Some(deleted)) => {
            state.engine.invalidate_pdf_cache_for_slug(&deleted.slug);
            state.invalidate_site_cache();
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "deleted_id": id })),
            )
                .into_response()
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

pub(super) async fn list_revisions(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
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

pub(super) async fn get_revision(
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

pub(super) async fn restore_revision(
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
            tracing::error!(
                post_id = id,
                rev_id = rev_id,
                "Active template not found in restore_revision"
            );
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

pub(super) async fn list_preview_tokens(
    State(state): State<AppState>,
    Path(id): Path<i64>,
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

pub(super) async fn create_preview_token(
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

pub(super) async fn revoke_preview_tokens(
    State(state): State<AppState>,
    Path(id): Path<i64>,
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
