use axum::Json;
use axum::extract::State;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;

use crate::AppState;
use crate::db::queries;
use crate::typst_engine::{DocMeta, remote_images};

#[derive(Debug, Deserialize)]
pub(super) struct PreviewRequest {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub published_at: Option<String>,
    #[serde(default)]
    pub source_typ: String,
    pub template_code: Option<String>,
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

async fn resolve_preview_template(
    state: &AppState,
    override_code: Option<&str>,
) -> anyhow::Result<String> {
    if let Some(code) = override_code.filter(|s| !s.trim().is_empty()) {
        return Ok(code.to_string());
    }
    let active = queries::get_active_template(&state.pool)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Active template not found"))?;
    Ok(active.typst_code)
}

pub(super) async fn preview_html(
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

pub(super) async fn preview_pdf(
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
