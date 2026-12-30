use std::sync::atomic::Ordering;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth;
use crate::db::models::{NewPost, PostFilter, SiteSettings, UpdatePost};
use crate::db::queries;
use crate::typst_engine::{remote_images, TypstEngine};
use crate::uploader::{self, UploaderConfig};
use crate::{AppState, RecompileFailure, RecompileStatus};

pub fn router(state: AppState) -> Router<AppState> {
    let upload_limit = state.config.max_upload_bytes().saturating_add(1024 * 1024);

    let upload_route = Router::new()
        .route("/api/admin/upload-image", post(upload_image_handler))
        .layer(DefaultBodyLimit::max(upload_limit));

    Router::new()
        .route("/api/admin/posts", get(list_posts).post(create_post))
        .route(
            "/api/admin/posts/{id}",
            get(get_post).put(update_post).delete(delete_post),
        )
        .route("/api/admin/preview", post(preview_html))
        .route("/api/admin/preview/pdf", post(preview_pdf))
        .route("/api/admin/template", get(get_template).put(update_template))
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
        .merge(upload_route)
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
    let filter = PostFilter {
        status: query.status,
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
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Database error: {err}") })),
        )
            .into_response(),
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
    #[serde(default = "default_true")]
    allow_pdf: bool,
    #[serde(default)]
    tags: Vec<String>,
    published_at: Option<String>,
}

fn default_status() -> String {
    "draft".to_string()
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

    let active_tpl = match queries::get_active_template(&state.pool).await {
        Ok(Some(t)) => t,
        _ => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Active template not found" })),
            )
                .into_response();
        }
    };

    let compiled = state
        .engine
        .compile_html(&payload.source_typ, &active_tpl.typst_code)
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
    let content_hash = TypstEngine::compute_content_hash(&payload.source_typ, active_tpl.version);

    let input = NewPost {
        slug,
        title,
        summary: payload.summary,
        source_typ: payload.source_typ,
        rendered_html: compiled.html,
        toc_json,
        status,
        allow_pdf: payload.allow_pdf,
        template_version: active_tpl.version,
        content_hash,
        published_at: payload.published_at,
        tags: payload.tags,
    };

    match queries::create_post(&state.pool, &input).await {
        Ok(created) => (
            StatusCode::CREATED,
            Json(json!({
                "post": created,
                "diagnostics": compiled.diagnostics,
                "compiled_ok": compiled.ok,
                "id": created.post.id,
                "slug": created.post.slug,
            })),
        )
            .into_response(),
        Err(err) => {
            let msg = err.to_string();
            let status_code = if msg.contains("UNIQUE constraint") {
                StatusCode::CONFLICT
            } else {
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

    let active_tpl = match queries::get_active_template(&state.pool).await {
        Ok(Some(t)) => t,
        _ => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Active template not found" })),
            )
                .into_response();
        }
    };

    let compiled = state
        .engine
        .compile_html(&payload.source_typ, &active_tpl.typst_code)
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
    let content_hash = TypstEngine::compute_content_hash(&payload.source_typ, active_tpl.version);

    let input = UpdatePost {
        slug: slug.clone(),
        title,
        summary: payload.summary,
        source_typ: payload.source_typ,
        rendered_html: compiled.html,
        toc_json,
        status,
        allow_pdf: payload.allow_pdf,
        template_version: active_tpl.version,
        content_hash,
        published_at: payload.published_at,
        tags: payload.tags,
    };

    match queries::update_post(&state.pool, id, &input).await {
        Ok(Some(updated)) => {
            state.engine.invalidate_pdf_cache_for_slug(&old_slug);
            if old_slug != updated.post.slug {
                state.engine.invalidate_pdf_cache_for_slug(&updated.post.slug);
            }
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
            (StatusCode::OK, Json(json!({ "ok": true, "deleted_id": id }))).into_response()
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Post not found" })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Database error: {err}") })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct PreviewRequest {
    #[serde(default)]
    #[allow(dead_code)]
    title: String,
    #[serde(default)]
    source_typ: String,
    template_code: Option<String>,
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
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": err.to_string(), "diagnostics": [] })),
            )
                .into_response();
        }
    };

    let out = state
        .engine
        .compile_html(&payload.source_typ, &tpl_code)
        .await;
    let chrome = crate::routes::public::load_site_chrome(&state).await;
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

    let out = state
        .engine
        .compile_pdf(&payload.source_typ, &tpl_code, &allowed_hosts)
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
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Failed to load template" })),
        )
            .into_response(),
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
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };

    state.invalidate_site_cache();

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
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };

    state.invalidate_site_cache();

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

            let compiled = state
                .engine
                .compile_html(&post.source_typ, &template_code)
                .await;

            if is_recompile_stale(&state, generation) {
                return;
            }

            if compiled.ok {
                let toc_json =
                    serde_json::to_string(&compiled.toc).unwrap_or_else(|_| "[]".to_string());
                let content_hash = TypstEngine::compute_content_hash(&post.source_typ, version);
                if let Err(err) = queries::update_post_compiled(
                    &state.pool,
                    post.id,
                    &compiled.html,
                    &toc_json,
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
    };

    if let Err(err) = queries::save_site_settings(&state.pool, &updated).await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Database error: {err}") })),
        )
            .into_response();
    }

    state.invalidate_site_cache();

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "site_title": updated.site_title,
            "site_subtitle": updated.site_subtitle,
            "site_url": updated.site_url,
            "author_name": updated.author_name,
            "pdf_allowed_image_hosts": updated.pdf_allowed_image_hosts,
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
}
