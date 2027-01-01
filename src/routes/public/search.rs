use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use crate::AppState;
use crate::db::queries;

use super::templates::{
    SearchResultView, SearchTemplate, render_template, to_nav_page_views, to_search_result_view,
};
use super::{load_site_chrome, normalized_base_url};

#[derive(Debug, Deserialize)]
pub(super) struct SearchQuery {
    pub q: Option<String>,
    pub limit: Option<i64>,
}

pub(super) async fn search_page_handler(
    State(state): State<AppState>,
    Query(query): Query<SearchQuery>,
) -> Response {
    let chrome = load_site_chrome(&state).await;
    let query_str = query.q.unwrap_or_default().trim().to_string();
    let limit = query.limit.unwrap_or(20).clamp(1, 50);

    let results = if query_str.is_empty() {
        Vec::new()
    } else {
        match queries::search_published_posts(&state.pool, &query_str, limit).await {
            Ok(rows) => rows.into_iter().map(to_search_result_view).collect(),
            Err(err) => {
                tracing::error!(error = %err, q = %query_str, "Search query failed");
                return (StatusCode::INTERNAL_SERVER_ERROR, "Search error").into_response();
            }
        }
    };

    let base_url = normalized_base_url(&chrome.settings.site_url);
    let canonical_url = format!("{base_url}/search");
    let page_title = if query_str.is_empty() {
        "搜索".to_string()
    } else {
        format!("搜索: {query_str}")
    };
    let nav_pages = to_nav_page_views(&chrome.nav_pages);

    let tpl = SearchTemplate {
        meta_description: chrome.settings.site_subtitle.clone(),
        site_title: chrome.settings.site_title,
        site_subtitle: chrome.settings.site_subtitle,
        author_name: chrome.settings.author_name,
        custom_css: chrome.custom_css,
        asset_version: state.asset_version.as_ref().clone(),
        page_title,
        canonical_url,
        og_type: "website".to_string(),
        active_nav: "search".to_string(),
        nav_pages,
        query: query_str,
        results,
    };
    render_template(&tpl, StatusCode::OK)
}

pub(super) async fn search_api_handler(
    State(state): State<AppState>,
    Query(query): Query<SearchQuery>,
) -> Response {
    let query_str = query.q.unwrap_or_default().trim().to_string();
    let limit = query.limit.unwrap_or(10).clamp(1, 50);

    if query_str.is_empty() {
        return (
            StatusCode::OK,
            Json(json!({
                "query": "",
                "results": [],
            })),
        )
            .into_response();
    }

    match queries::search_published_posts(&state.pool, &query_str, limit).await {
        Ok(rows) => {
            let results: Vec<SearchResultView> =
                rows.into_iter().map(to_search_result_view).collect();
            (
                StatusCode::OK,
                Json(json!({
                    "query": query_str,
                    "results": results,
                })),
            )
                .into_response()
        }
        Err(err) => {
            tracing::error!(error = %err, q = %query_str, "API search query failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Search failed" })),
            )
                .into_response()
        }
    }
}
