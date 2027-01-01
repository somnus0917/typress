use axum::Json;
use axum::extract::{Path, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, ETAG, LAST_MODIFIED};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::db::models::{Post, PostWithTags};
use crate::db::queries;
use crate::typst_engine::{TypstEngine, remote_images};

use super::pages::render_html_not_found;
use super::{
    build_doc_meta, check_not_modified, format_http_date, load_site_chrome, not_modified_response,
    parse_rfc3339_utc,
};

const MEDIA_CACHE_CONTROL: &str = "public, max-age=3600";

async fn render_post_pdf(
    state: &AppState,
    post_with_tags: PostWithTags,
    headers: &HeaderMap,
) -> Response {
    if post_with_tags.post.allow_pdf == 0 {
        return (StatusCode::NOT_FOUND, "PDF export disabled for this post").into_response();
    }

    let chrome = load_site_chrome(state).await;
    let meta = build_doc_meta(&post_with_tags.post, &post_with_tags.tags, &chrome.settings);
    let post = post_with_tags.post;
    let pdf_cache_hash =
        TypstEngine::compute_pdf_cache_hash(&post.source_typ, post.template_version, &meta);
    let etag_value = format!("\"{pdf_cache_hash}\"");
    let published_raw = post.published_at.as_deref().unwrap_or(&post.created_at);
    let last_modified =
        parse_rfc3339_utc(&post.updated_at).or_else(|| parse_rfc3339_utc(published_raw));

    if check_not_modified(headers, &etag_value, last_modified) {
        return not_modified_response(&etag_value, last_modified, MEDIA_CACHE_CONTROL);
    }

    let tpl = match queries::get_template_by_version(&state.pool, post.template_version).await {
        Ok(Some(t)) => t,
        _ => match queries::get_active_template(&state.pool).await {
            Ok(Some(t)) => t,
            _ => {
                tracing::error!(slug = %post.slug, "Active template not found while serving PDF");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Active template not found",
                )
                    .into_response();
            }
        },
    };

    let allowed_hosts =
        remote_images::parse_allowed_hosts(&chrome.settings.pdf_allowed_image_hosts);

    match state
        .engine
        .get_or_compile_cached_pdf_with_meta(
            &post.slug,
            &pdf_cache_hash,
            &post.source_typ,
            &tpl.typst_code,
            &allowed_hosts,
            &meta,
        )
        .await
    {
        Ok(pdf_bytes) => {
            let safe_slug: String = post
                .slug
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            let filename = if safe_slug.is_empty() {
                "post.pdf".to_string()
            } else {
                format!("{safe_slug}.pdf")
            };

            let mut resp = (StatusCode::OK, pdf_bytes).into_response();
            resp.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/pdf"));
            if let Ok(cd) = HeaderValue::from_str(&format!("inline; filename=\"{filename}\"")) {
                resp.headers_mut().insert(CONTENT_DISPOSITION, cd);
            }
            if let Ok(etag) = HeaderValue::from_str(&etag_value) {
                resp.headers_mut().insert(ETAG, etag);
            }
            if let Some(lm) = last_modified
                && let Ok(val) = HeaderValue::from_str(&format_http_date(lm))
            {
                resp.headers_mut().insert(LAST_MODIFIED, val);
            }
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static(MEDIA_CACHE_CONTROL));
            resp
        }
        Err(err) => {
            tracing::error!(error = %err, slug = %post.slug, "PDF compilation failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("PDF generation failed: {err}"),
            )
                .into_response()
        }
    }
}

pub(super) async fn post_pdf_handler(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    let post_with_tags = match queries::get_published_post_by_slug(&state.pool, &slug).await {
        Ok(Some(p)) => p,
        Ok(None) => {
            let chrome = load_site_chrome(&state).await;
            return render_html_not_found(chrome, &state.asset_version);
        }
        Err(err) => {
            tracing::error!(error = %err, slug = %slug, "Failed to load post for PDF");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    render_post_pdf(&state, post_with_tags, &headers).await
}

pub(super) async fn page_pdf_handler(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    let post_with_tags = match queries::get_published_page_by_slug(&state.pool, &slug).await {
        Ok(Some(p)) => p,
        Ok(None) => {
            let chrome = load_site_chrome(&state).await;
            return render_html_not_found(chrome, &state.asset_version);
        }
        Err(err) => {
            tracing::error!(error = %err, slug = %slug, "Failed to load page for PDF");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    render_post_pdf(&state, post_with_tags, &headers).await
}

pub(super) async fn top_level_page_pdf_handler(
    state: State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    if slug == "api" {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "Not found" }))).into_response();
    }
    page_pdf_handler(state, Path(slug), headers).await
}

fn render_post_source(post: &Post, headers: &HeaderMap) -> Response {
    if post.allow_source == 0 {
        return (
            StatusCode::NOT_FOUND,
            "Source export disabled for this post",
        )
            .into_response();
    }

    let mut hasher = Sha256::new();
    hasher.update(post.source_typ.as_bytes());
    let digest = hex::encode(hasher.finalize());
    let etag_value = format!("\"src-{}\"", &digest[..16]);
    let published_raw = post.published_at.as_deref().unwrap_or(&post.created_at);
    let last_modified =
        parse_rfc3339_utc(&post.updated_at).or_else(|| parse_rfc3339_utc(published_raw));

    if check_not_modified(headers, &etag_value, last_modified) {
        return not_modified_response(&etag_value, last_modified, MEDIA_CACHE_CONTROL);
    }

    let safe_slug: String = post
        .slug
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let filename = if safe_slug.is_empty() {
        "source.typ".to_string()
    } else {
        format!("{safe_slug}.typ")
    };

    let mut resp = (StatusCode::OK, post.source_typ.clone()).into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    if let Ok(cd) = HeaderValue::from_str(&format!("inline; filename=\"{filename}\"")) {
        resp.headers_mut().insert(CONTENT_DISPOSITION, cd);
    }
    if let Ok(etag) = HeaderValue::from_str(&etag_value) {
        resp.headers_mut().insert(ETAG, etag);
    }
    if let Some(lm) = last_modified
        && let Ok(val) = HeaderValue::from_str(&format_http_date(lm))
    {
        resp.headers_mut().insert(LAST_MODIFIED, val);
    }
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static(MEDIA_CACHE_CONTROL));
    resp
}

pub(super) async fn post_source_handler(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    let post_with_tags = match queries::get_published_post_by_slug(&state.pool, &slug).await {
        Ok(Some(p)) => p,
        Ok(None) => {
            let chrome = load_site_chrome(&state).await;
            return render_html_not_found(chrome, &state.asset_version);
        }
        Err(err) => {
            tracing::error!(error = %err, slug = %slug, "Failed to load post source");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    render_post_source(&post_with_tags.post, &headers)
}

pub(super) async fn page_source_handler(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    let post_with_tags = match queries::get_published_page_by_slug(&state.pool, &slug).await {
        Ok(Some(p)) => p,
        Ok(None) => {
            let chrome = load_site_chrome(&state).await;
            return render_html_not_found(chrome, &state.asset_version);
        }
        Err(err) => {
            tracing::error!(error = %err, slug = %slug, "Failed to load page source");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    render_post_source(&post_with_tags.post, &headers)
}

pub(super) async fn top_level_page_source_handler(
    state: State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    if slug == "api" {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "Not found" }))).into_response();
    }
    page_source_handler(state, Path(slug), headers).await
}
