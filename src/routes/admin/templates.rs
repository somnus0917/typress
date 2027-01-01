use std::sync::atomic::Ordering;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;

use crate::db::queries;
use crate::typst_engine::TypstEngine;
use crate::typst_engine::html_post::extract_plain_text_from_html;
use crate::{
    AppState, DEFAULT_CUSTOM_CSS, DEFAULT_GLOBAL_TEMPLATE, RecompileFailure, RecompileStatus,
};

pub(super) async fn get_default_template() -> Response {
    (
        StatusCode::OK,
        Json(json!({
            "typst_code": DEFAULT_GLOBAL_TEMPLATE,
            "custom_css": DEFAULT_CUSTOM_CSS,
        })),
    )
        .into_response()
}

pub(super) async fn get_template(State(state): State<AppState>) -> Response {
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
pub(super) struct UpdateTemplateRequest {
    pub typst_code: String,
    #[serde(default)]
    pub custom_css: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub recompile_all: bool,
}

pub(super) async fn update_template(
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
        recompile_started =
            spawn_recompile_all(state.clone(), created.version, created.typst_code.clone());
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

pub(super) async fn rollback_template(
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
        recompile_started =
            spawn_recompile_all(state.clone(), created.version, created.typst_code.clone());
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

pub(super) async fn recompile_status(State(state): State<AppState>) -> Json<RecompileStatus> {
    Json(state.recompile_status.read().clone())
}
