use std::collections::BTreeMap;
use std::time::Instant;

use askama::Template;
use axum::Json;
use axum::extract::{OriginalUri, Path, Query, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Datelike};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::cache::CachedPage;
use crate::db::models::{ArchivePostRow, Post};
use crate::db::queries;
use crate::typst_engine::TocItem;
use crate::{AppState, SiteChromeCache};

use super::templates::{
    AdjacentPostView, ArchiveMonthGroup, ArchivePostView, ArchiveYearGroup, ArchivesTemplate,
    IndexTemplate, NotFoundTemplate, PostDetailTemplate, TagDetailTemplate, TagsTemplate,
    count_post_words, estimate_reading_minutes, pagination_meta, render_template,
    to_nav_page_views, to_post_card, to_tag_count_view, to_tag_view,
};
use super::{
    POSTS_PER_PAGE, compute_body_etag, format_date_display, load_site_chrome, normalized_base_url,
    parse_rfc3339_utc, respond_with_cached_page,
};

const HTML_CACHE_CONTROL: &str = "public, max-age=60, must-revalidate";

#[derive(Debug, Deserialize)]
pub(super) struct PageQuery {
    pub page: Option<i64>,
}

fn cache_and_respond(
    state: &AppState,
    cache_key: String,
    entry: CachedPage,
    headers: &HeaderMap,
) -> Response {
    let resp = respond_with_cached_page(&entry, headers);
    state.page_cache.write().insert(cache_key, entry);
    resp
}

pub(super) async fn index_handler(
    State(state): State<AppState>,
    Query(query): Query<PageQuery>,
    headers: HeaderMap,
) -> Response {
    let requested_page = query.page.unwrap_or(1).max(1);
    let cache_key = format!("index:{requested_page}");
    if let Some(entry) = state.page_cache.read().get(&cache_key) {
        return respond_with_cached_page(&entry, &headers);
    }

    let chrome = load_site_chrome(&state).await;

    let (items, total) = match queries::list_published_post_summaries(
        &state.pool,
        requested_page,
        POSTS_PER_PAGE,
        None,
    )
    .await
    {
        Ok(res) => res,
        Err(err) => {
            tracing::error!(error = %err, "Failed to load index posts");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    let tags = queries::list_tags_with_counts(&state.pool, true)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(to_tag_count_view)
        .collect();

    let (page, total_pages, has_prev, has_next, prev_page, next_page) =
        pagination_meta(requested_page, total, POSTS_PER_PAGE);

    let base_url = normalized_base_url(&chrome.settings.site_url);
    let canonical_url = if page > 1 {
        format!("{base_url}/?page={page}")
    } else {
        format!("{base_url}/")
    };
    let nav_pages = to_nav_page_views(&chrome.nav_pages);

    let tpl = IndexTemplate {
        meta_description: chrome.settings.site_subtitle.clone(),
        site_title: chrome.settings.site_title,
        site_subtitle: chrome.settings.site_subtitle,
        author_name: chrome.settings.author_name,
        custom_css: chrome.custom_css,
        asset_version: state.asset_version.as_ref().clone(),
        page_title: String::new(),
        canonical_url,
        og_type: "website".to_string(),
        active_nav: "home".to_string(),
        nav_pages,
        posts: items.into_iter().map(to_post_card).collect(),
        tags,
        page,
        total_pages,
        has_prev,
        has_next,
        prev_page,
        next_page,
    };

    match tpl.render() {
        Ok(html) => {
            let body = html.into_bytes();
            let etag = compute_body_etag("idx", &body);
            let entry = CachedPage {
                body,
                content_type: "text/html; charset=utf-8",
                etag,
                last_modified: None,
                cache_control: HTML_CACHE_CONTROL,
                cached_at: Instant::now(),
                expires_at: chrome.next_scheduled_publish_at,
            };
            cache_and_respond(&state, cache_key, entry, &headers)
        }
        Err(err) => {
            tracing::error!(error = %err, "Askama template render error");
            (StatusCode::INTERNAL_SERVER_ERROR, "Template render error").into_response()
        }
    }
}

fn compute_detail_etag(
    post: &Post,
    chrome: &SiteChromeCache,
    asset_version: &str,
    prev_post: Option<&AdjacentPostView>,
    next_post: Option<&AdjacentPostView>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(post.kind.as_bytes());
    hasher.update(b"|");
    hasher.update(post.content_hash.as_bytes());
    hasher.update(b"|");
    hasher.update(post.updated_at.as_bytes());
    hasher.update(b"|");
    hasher.update(post.allow_pdf.to_string().as_bytes());
    hasher.update(b"|");
    hasher.update(post.allow_source.to_string().as_bytes());
    hasher.update(b"|");
    hasher.update(chrome.template_version.to_string().as_bytes());
    hasher.update(b"|");
    hasher.update(chrome.settings.site_title.as_bytes());
    hasher.update(b"|");
    hasher.update(chrome.settings.site_subtitle.as_bytes());
    hasher.update(b"|");
    hasher.update(chrome.settings.author_name.as_bytes());
    hasher.update(b"|");
    hasher.update(chrome.settings.site_url.as_bytes());
    hasher.update(b"|");
    hasher.update(chrome.settings.giscus_repo.as_bytes());
    hasher.update(b"|");
    hasher.update(chrome.settings.giscus_repo_id.as_bytes());
    hasher.update(b"|");
    hasher.update(chrome.settings.giscus_category.as_bytes());
    hasher.update(b"|");
    hasher.update(chrome.settings.giscus_category_id.as_bytes());
    hasher.update(b"|");
    for np in &chrome.nav_pages {
        hasher.update(np.slug.as_bytes());
        hasher.update(b":");
        hasher.update(np.title.as_bytes());
        hasher.update(b";");
    }
    hasher.update(b"|");
    hasher.update(asset_version.as_bytes());
    hasher.update(b"|");
    if let Some(prev) = prev_post {
        hasher.update(prev.slug.as_bytes());
        hasher.update(b":");
        hasher.update(prev.title.as_bytes());
    }
    hasher.update(b"|");
    if let Some(next) = next_post {
        hasher.update(next.slug.as_bytes());
        hasher.update(b":");
        hasher.update(next.title.as_bytes());
    }
    let digest = hex::encode(hasher.finalize());
    format!("\"{}\"", &digest[..16])
}

pub(super) async fn post_detail_handler(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    let cache_key = format!("post:{slug}");
    if let Some(entry) = state.page_cache.read().get(&cache_key) {
        return respond_with_cached_page(&entry, &headers);
    }

    let chrome = load_site_chrome(&state).await;
    let post = match queries::get_published_post_by_slug(&state.pool, &slug).await {
        Ok(Some(p)) => p,
        Ok(None) => return render_html_not_found(chrome, &state.asset_version),
        Err(err) => {
            tracing::error!(error = %err, slug = %slug, "Failed to load post");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    let published_raw = post
        .post
        .published_at
        .as_deref()
        .unwrap_or(&post.post.created_at);

    let (prev_raw, next_raw) =
        queries::get_adjacent_published_posts(&state.pool, post.post.id, published_raw)
            .await
            .unwrap_or((None, None));
    let prev_post = prev_raw.map(|p| AdjacentPostView {
        slug: p.slug,
        title: p.title,
    });
    let next_post = next_raw.map(|p| AdjacentPostView {
        slug: p.slug,
        title: p.title,
    });

    let etag_value = compute_detail_etag(
        &post.post,
        &chrome,
        &state.asset_version,
        prev_post.as_ref(),
        next_post.as_ref(),
    );
    let last_modified =
        parse_rfc3339_utc(&post.post.updated_at).or_else(|| parse_rfc3339_utc(published_raw));

    if super::check_not_modified(&headers, &etag_value, last_modified) {
        return super::not_modified_response(&etag_value, last_modified, HTML_CACHE_CONTROL);
    }

    let toc: Vec<TocItem> = serde_json::from_str(&post.post.toc_json).unwrap_or_default();
    let word_count = count_post_words(&post.post);
    let reading_minutes = estimate_reading_minutes(word_count);

    let base_url = normalized_base_url(&chrome.settings.site_url);
    let canonical_url = format!("{base_url}/posts/{}", post.post.slug);
    let pdf_url = format!("/posts/{}/pdf", post.post.slug);
    let source_url = format!("/posts/{}/source.typ", post.post.slug);
    let published_at_display = format_date_display(published_raw);
    let updated_at_display = format_date_display(&post.post.updated_at);
    let meta_description = if !post.post.summary.trim().is_empty() {
        post.post.summary.clone()
    } else {
        chrome.settings.site_subtitle.clone()
    };
    let nav_pages = to_nav_page_views(&chrome.nav_pages);

    let tpl = PostDetailTemplate {
        page_title: post.post.title.clone(),
        site_title: chrome.settings.site_title,
        site_subtitle: chrome.settings.site_subtitle,
        author_name: chrome.settings.author_name,
        custom_css: chrome.custom_css,
        asset_version: state.asset_version.as_ref().clone(),
        meta_description,
        canonical_url,
        og_type: "article".to_string(),
        active_nav: "home".to_string(),
        nav_pages,
        post_title: post.post.title,
        post_slug: post.post.slug,
        post_summary: post.post.summary,
        published_at_display,
        updated_at_display,
        rendered_html: post.post.rendered_html,
        toc,
        tags: post.tags.into_iter().map(to_tag_view).collect(),
        allow_pdf: post.post.allow_pdf != 0,
        allow_source: post.post.allow_source != 0,
        is_page: false,
        pdf_url,
        source_url,
        preview_banner: String::new(),
        giscus_repo: chrome.settings.giscus_repo,
        giscus_repo_id: chrome.settings.giscus_repo_id,
        giscus_category: chrome.settings.giscus_category,
        giscus_category_id: chrome.settings.giscus_category_id,
        word_count,
        reading_minutes,
        uncompiled_preview: false,
        prev_post,
        next_post,
    };

    match tpl.render() {
        Ok(html) => {
            let entry = CachedPage {
                body: html.into_bytes(),
                content_type: "text/html; charset=utf-8",
                etag: etag_value,
                last_modified,
                cache_control: HTML_CACHE_CONTROL,
                cached_at: Instant::now(),
                expires_at: chrome.next_scheduled_publish_at,
            };
            cache_and_respond(&state, cache_key, entry, &headers)
        }
        Err(err) => {
            tracing::error!(error = %err, "Askama template render error");
            (StatusCode::INTERNAL_SERVER_ERROR, "Template render error").into_response()
        }
    }
}

pub(super) async fn page_detail_handler(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    let cache_key = format!("page:{slug}");
    if let Some(entry) = state.page_cache.read().get(&cache_key) {
        return respond_with_cached_page(&entry, &headers);
    }

    let chrome = load_site_chrome(&state).await;
    let post = match queries::get_published_page_by_slug(&state.pool, &slug).await {
        Ok(Some(p)) => p,
        Ok(None) => return render_html_not_found(chrome, &state.asset_version),
        Err(err) => {
            tracing::error!(error = %err, slug = %slug, "Failed to load standalone page");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    let etag_value = compute_detail_etag(&post.post, &chrome, &state.asset_version, None, None);
    let published_raw = post
        .post
        .published_at
        .as_deref()
        .unwrap_or(&post.post.created_at);
    let last_modified =
        parse_rfc3339_utc(&post.post.updated_at).or_else(|| parse_rfc3339_utc(published_raw));

    if super::check_not_modified(&headers, &etag_value, last_modified) {
        return super::not_modified_response(&etag_value, last_modified, HTML_CACHE_CONTROL);
    }

    let toc: Vec<TocItem> = serde_json::from_str(&post.post.toc_json).unwrap_or_default();
    let word_count = count_post_words(&post.post);
    let reading_minutes = estimate_reading_minutes(word_count);

    let base_url = normalized_base_url(&chrome.settings.site_url);
    let canonical_url = format!("{base_url}/{}", post.post.slug);
    let active_nav = format!("page:{}", post.post.slug);
    let pdf_url = format!("/p/{}/pdf", post.post.slug);
    let source_url = format!("/p/{}/source.typ", post.post.slug);
    let published_at_display = format_date_display(published_raw);
    let updated_at_display = format_date_display(&post.post.updated_at);
    let meta_description = if !post.post.summary.trim().is_empty() {
        post.post.summary.clone()
    } else {
        chrome.settings.site_subtitle.clone()
    };
    let nav_pages = to_nav_page_views(&chrome.nav_pages);

    let tpl = PostDetailTemplate {
        page_title: post.post.title.clone(),
        site_title: chrome.settings.site_title,
        site_subtitle: chrome.settings.site_subtitle,
        author_name: chrome.settings.author_name,
        custom_css: chrome.custom_css,
        asset_version: state.asset_version.as_ref().clone(),
        meta_description,
        canonical_url,
        og_type: "website".to_string(),
        active_nav,
        nav_pages,
        post_title: post.post.title,
        post_slug: post.post.slug,
        post_summary: post.post.summary,
        published_at_display,
        updated_at_display,
        rendered_html: post.post.rendered_html,
        toc,
        tags: post.tags.into_iter().map(to_tag_view).collect(),
        allow_pdf: post.post.allow_pdf != 0,
        allow_source: post.post.allow_source != 0,
        is_page: true,
        pdf_url,
        source_url,
        preview_banner: String::new(),
        giscus_repo: chrome.settings.giscus_repo,
        giscus_repo_id: chrome.settings.giscus_repo_id,
        giscus_category: chrome.settings.giscus_category,
        giscus_category_id: chrome.settings.giscus_category_id,
        word_count,
        reading_minutes,
        uncompiled_preview: false,
        prev_post: None,
        next_post: None,
    };

    match tpl.render() {
        Ok(html) => {
            let entry = CachedPage {
                body: html.into_bytes(),
                content_type: "text/html; charset=utf-8",
                etag: etag_value,
                last_modified,
                cache_control: HTML_CACHE_CONTROL,
                cached_at: Instant::now(),
                expires_at: chrome.next_scheduled_publish_at,
            };
            cache_and_respond(&state, cache_key, entry, &headers)
        }
        Err(err) => {
            tracing::error!(error = %err, "Askama template render error");
            (StatusCode::INTERNAL_SERVER_ERROR, "Template render error").into_response()
        }
    }
}

pub(super) async fn top_level_page_handler(
    state: State<AppState>,
    path: Path<String>,
    headers: HeaderMap,
) -> Response {
    page_detail_handler(state, path, headers).await
}

pub(super) async fn preview_token_handler(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Response {
    let chrome = load_site_chrome(&state).await;
    let preview = match queries::get_valid_preview_token(&state.pool, &token).await {
        Ok(Some(pt)) => pt,
        Ok(None) => return render_html_not_found(chrome, &state.asset_version),
        Err(err) => {
            tracing::error!(error = %err, "Failed to validate preview token");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    let post = match queries::get_post_by_id(&state.pool, preview.post_id).await {
        Ok(Some(p)) => p,
        Ok(None) => return render_html_not_found(chrome, &state.asset_version),
        Err(err) => {
            tracing::error!(error = %err, post_id = preview.post_id, "Failed to load preview post");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    let published_raw = post
        .post
        .published_at
        .as_deref()
        .unwrap_or(&post.post.created_at)
        .to_string();
    let published_at_display = format_date_display(&published_raw);
    let updated_at_display = format_date_display(&post.post.updated_at);
    let toc: Vec<TocItem> = serde_json::from_str(&post.post.toc_json).unwrap_or_default();
    let word_count = count_post_words(&post.post);
    let reading_minutes = estimate_reading_minutes(word_count);
    let uncompiled_preview =
        post.post.rendered_html.trim().is_empty() && !post.post.source_typ.trim().is_empty();
    let is_page = post.post.kind == "page";
    let status_label = if post.post.status == "published" {
        "已发布"
    } else {
        "草稿"
    };
    let expires_display = format_date_display(&preview.expires_at);
    let preview_banner = format!(
        "私密预览模式（当前状态：{status_label}，有效期至 {expires_display}）— 此链接仅供审阅，不会被搜索引擎收录。"
    );
    let meta_description = if !post.post.summary.trim().is_empty() {
        post.post.summary.clone()
    } else {
        chrome.settings.site_subtitle.clone()
    };
    let nav_pages = to_nav_page_views(&chrome.nav_pages);

    let tpl = PostDetailTemplate {
        page_title: format!("[预览] {}", post.post.title),
        site_title: chrome.settings.site_title,
        site_subtitle: chrome.settings.site_subtitle,
        author_name: chrome.settings.author_name,
        custom_css: chrome.custom_css,
        asset_version: state.asset_version.as_ref().clone(),
        meta_description,
        canonical_url: String::new(),
        og_type: if is_page { "website" } else { "article" }.to_string(),
        active_nav: String::new(),
        nav_pages,
        post_title: post.post.title,
        post_slug: post.post.slug,
        post_summary: post.post.summary,
        published_at_display,
        updated_at_display,
        rendered_html: post.post.rendered_html,
        toc,
        tags: post.tags.into_iter().map(to_tag_view).collect(),
        allow_pdf: false,
        allow_source: false,
        is_page,
        pdf_url: String::new(),
        source_url: String::new(),
        preview_banner,
        giscus_repo: String::new(),
        giscus_repo_id: String::new(),
        giscus_category: String::new(),
        giscus_category_id: String::new(),
        word_count,
        reading_minutes,
        uncompiled_preview,
        prev_post: None,
        next_post: None,
    };

    let mut resp = render_template(&tpl, StatusCode::OK);
    resp.headers_mut().insert(
        HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex, nofollow"),
    );
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

pub(super) async fn archives_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let cache_key = "archives".to_string();
    if let Some(entry) = state.page_cache.read().get(&cache_key) {
        return respond_with_cached_page(&entry, &headers);
    }

    let chrome = load_site_chrome(&state).await;
    let posts = queries::list_archive_posts(&state.pool)
        .await
        .unwrap_or_default();

    let groups = build_archive_groups(posts);
    let base_url = normalized_base_url(&chrome.settings.site_url);
    let canonical_url = format!("{base_url}/archives");
    let nav_pages = to_nav_page_views(&chrome.nav_pages);

    let tpl = ArchivesTemplate {
        meta_description: chrome.settings.site_subtitle.clone(),
        site_title: chrome.settings.site_title,
        site_subtitle: chrome.settings.site_subtitle,
        author_name: chrome.settings.author_name,
        custom_css: chrome.custom_css,
        asset_version: state.asset_version.as_ref().clone(),
        page_title: "归档".to_string(),
        canonical_url,
        og_type: "website".to_string(),
        active_nav: "archives".to_string(),
        nav_pages,
        groups,
    };

    match tpl.render() {
        Ok(html) => {
            let body = html.into_bytes();
            let etag = compute_body_etag("arch", &body);
            let entry = CachedPage {
                body,
                content_type: "text/html; charset=utf-8",
                etag,
                last_modified: None,
                cache_control: HTML_CACHE_CONTROL,
                cached_at: Instant::now(),
                expires_at: chrome.next_scheduled_publish_at,
            };
            cache_and_respond(&state, cache_key, entry, &headers)
        }
        Err(err) => {
            tracing::error!(error = %err, "Askama template render error");
            (StatusCode::INTERNAL_SERVER_ERROR, "Template render error").into_response()
        }
    }
}

fn build_archive_groups(posts: Vec<ArchivePostRow>) -> Vec<ArchiveYearGroup> {
    // Use BTreeMap and iterate in reverse for descending order.
    let mut by_year: BTreeMap<i32, BTreeMap<u32, Vec<ArchivePostView>>> = BTreeMap::new();

    for p in posts {
        let raw_date = p.published_at.as_deref().unwrap_or(&p.created_at);
        let (year, month, date_display) = match DateTime::parse_from_rfc3339(raw_date) {
            Ok(dt) => (dt.year(), dt.month(), dt.format("%m-%d").to_string()),
            Err(_) => {
                let y = raw_date.get(0..4).and_then(|s| s.parse().ok()).unwrap_or(0);
                let m = raw_date.get(5..7).and_then(|s| s.parse().ok()).unwrap_or(1);
                let d = raw_date.get(5..10).unwrap_or("01-01").to_string();
                (y, m, d)
            }
        };

        by_year
            .entry(year)
            .or_default()
            .entry(month)
            .or_default()
            .push(ArchivePostView {
                slug: p.slug,
                title: p.title,
                date_display,
            });
    }

    by_year
        .into_iter()
        .rev()
        .map(|(year, months_map)| {
            let months = months_map
                .into_iter()
                .rev()
                .map(|(month, posts)| ArchiveMonthGroup {
                    month: format!("{month:02}"),
                    posts,
                })
                .collect();
            ArchiveYearGroup {
                year: year.to_string(),
                months,
            }
        })
        .collect()
}

pub(super) async fn tags_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let cache_key = "tags".to_string();
    if let Some(entry) = state.page_cache.read().get(&cache_key) {
        return respond_with_cached_page(&entry, &headers);
    }

    let chrome = load_site_chrome(&state).await;
    let tags = queries::list_tags_with_counts(&state.pool, true)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(to_tag_count_view)
        .collect();

    let base_url = normalized_base_url(&chrome.settings.site_url);
    let canonical_url = format!("{base_url}/tags");
    let nav_pages = to_nav_page_views(&chrome.nav_pages);

    let tpl = TagsTemplate {
        meta_description: chrome.settings.site_subtitle.clone(),
        site_title: chrome.settings.site_title,
        site_subtitle: chrome.settings.site_subtitle,
        author_name: chrome.settings.author_name,
        custom_css: chrome.custom_css,
        asset_version: state.asset_version.as_ref().clone(),
        page_title: "标签".to_string(),
        canonical_url,
        og_type: "website".to_string(),
        active_nav: "tags".to_string(),
        nav_pages,
        tags,
    };

    match tpl.render() {
        Ok(html) => {
            let body = html.into_bytes();
            let etag = compute_body_etag("tags", &body);
            let entry = CachedPage {
                body,
                content_type: "text/html; charset=utf-8",
                etag,
                last_modified: None,
                cache_control: HTML_CACHE_CONTROL,
                cached_at: Instant::now(),
                expires_at: chrome.next_scheduled_publish_at,
            };
            cache_and_respond(&state, cache_key, entry, &headers)
        }
        Err(err) => {
            tracing::error!(error = %err, "Askama template render error");
            (StatusCode::INTERNAL_SERVER_ERROR, "Template render error").into_response()
        }
    }
}

pub(super) async fn tag_detail_handler(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<PageQuery>,
    headers: HeaderMap,
) -> Response {
    let requested_page = query.page.unwrap_or(1).max(1);
    let cache_key = format!("tag:{slug}:{requested_page}");
    if let Some(entry) = state.page_cache.read().get(&cache_key) {
        return respond_with_cached_page(&entry, &headers);
    }

    let chrome = load_site_chrome(&state).await;
    let tag = match queries::get_tag_by_slug(&state.pool, &slug).await {
        Ok(Some(t)) => t,
        Ok(None) => return render_html_not_found(chrome, &state.asset_version),
        Err(err) => {
            tracing::error!(error = %err, slug = %slug, "Failed to load tag");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    let (items, total) = match queries::list_published_post_summaries(
        &state.pool,
        requested_page,
        POSTS_PER_PAGE,
        Some(&tag.slug),
    )
    .await
    {
        Ok(res) => res,
        Err(err) => {
            tracing::error!(error = %err, slug = %slug, "Failed to list tag posts");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    let (page, total_pages, has_prev, has_next, prev_page, next_page) =
        pagination_meta(requested_page, total, POSTS_PER_PAGE);

    let base_url = normalized_base_url(&chrome.settings.site_url);
    let canonical_url = if page > 1 {
        format!("{base_url}/tags/{}?page={page}", tag.slug)
    } else {
        format!("{base_url}/tags/{}", tag.slug)
    };
    let nav_pages = to_nav_page_views(&chrome.nav_pages);

    let tpl = TagDetailTemplate {
        page_title: format!("# {}", tag.name),
        meta_description: chrome.settings.site_subtitle.clone(),
        site_title: chrome.settings.site_title,
        site_subtitle: chrome.settings.site_subtitle,
        author_name: chrome.settings.author_name,
        custom_css: chrome.custom_css,
        asset_version: state.asset_version.as_ref().clone(),
        canonical_url,
        og_type: "website".to_string(),
        active_nav: "tags".to_string(),
        nav_pages,
        tag_name: tag.name,
        tag_slug: tag.slug,
        posts: items.into_iter().map(to_post_card).collect(),
        page,
        total_pages,
        has_prev,
        has_next,
        prev_page,
        next_page,
    };

    match tpl.render() {
        Ok(html) => {
            let body = html.into_bytes();
            let etag = compute_body_etag("tag", &body);
            let entry = CachedPage {
                body,
                content_type: "text/html; charset=utf-8",
                etag,
                last_modified: None,
                cache_control: HTML_CACHE_CONTROL,
                cached_at: Instant::now(),
                expires_at: chrome.next_scheduled_publish_at,
            };
            cache_and_respond(&state, cache_key, entry, &headers)
        }
        Err(err) => {
            tracing::error!(error = %err, "Askama template render error");
            (StatusCode::INTERNAL_SERVER_ERROR, "Template render error").into_response()
        }
    }
}

pub(super) fn render_html_not_found(chrome: SiteChromeCache, asset_version: &str) -> Response {
    let nav_pages = to_nav_page_views(&chrome.nav_pages);
    let tpl = NotFoundTemplate {
        meta_description: chrome.settings.site_subtitle.clone(),
        site_title: chrome.settings.site_title,
        site_subtitle: chrome.settings.site_subtitle,
        author_name: chrome.settings.author_name,
        custom_css: chrome.custom_css,
        asset_version: asset_version.to_string(),
        page_title: "404 Not Found".to_string(),
        canonical_url: String::new(),
        og_type: "website".to_string(),
        active_nav: String::new(),
        nav_pages,
    };
    render_template(&tpl, StatusCode::NOT_FOUND)
}

pub async fn not_found_handler(
    State(state): State<AppState>,
    OriginalUri(uri): OriginalUri,
) -> Response {
    if uri.path().starts_with("/api/") {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "Not found" }))).into_response();
    }
    let chrome = load_site_chrome(&state).await;
    render_html_not_found(chrome, &state.asset_version)
}
