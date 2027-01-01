use std::collections::BTreeMap;
use std::sync::OnceLock;

use askama::Template;
use axum::extract::{OriginalUri, Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Datelike, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::db::models::{
    ArchivePostRow, NavPage, Post, PostListItemWithTags, PostWithTags, SearchResultRow,
    SiteSettings, Tag, TagWithCount,
};
use crate::db::queries;
use crate::typst_engine::{remote_images, DocMeta, TocItem, TypstEngine};
use crate::{AppState, SiteChromeCache};

const POSTS_PER_PAGE: i64 = 10;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(index_handler))
        .route("/posts/{slug}", get(post_detail_handler))
        .route("/posts/{slug}/pdf", get(post_pdf_handler))
        .route("/posts/{slug}/source.typ", get(post_source_handler))
        .route("/p/{slug}", get(page_detail_handler))
        .route("/p/{slug}/pdf", get(page_pdf_handler))
        .route("/p/{slug}/source.typ", get(page_source_handler))
        .route("/search", get(search_page_handler))
        .route("/api/search", get(search_api_handler))
        .route("/preview/{token}", get(preview_token_handler))
        .route("/archives", get(archives_handler))
        .route("/tags", get(tags_handler))
        .route("/tags/{slug}", get(tag_detail_handler))
        .route("/rss.xml", get(rss_handler))
        .route("/feed.xml", get(rss_handler))
        .route("/sitemap.xml", get(sitemap_handler))
        .route("/robots.txt", get(robots_handler))
        .route("/healthz", get(healthz_handler))
        .route("/{slug}", get(top_level_page_handler))
        .route("/{slug}/pdf", get(top_level_page_pdf_handler))
        .route("/{slug}/source.typ", get(top_level_page_source_handler))
}

#[derive(Debug, Deserialize)]
struct PageQuery {
    page: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct SearchQuery {
    q: Option<String>,
    limit: Option<i64>,
}

#[derive(Debug, Clone)]
struct NavPageView {
    slug: String,
    title: String,
}

#[derive(Debug, Clone)]
struct TagView {
    name: String,
    slug: String,
}

#[derive(Debug, Clone)]
struct TagCountView {
    name: String,
    slug: String,
    post_count: i64,
}

#[derive(Debug, Clone)]
struct PostCardView {
    slug: String,
    title: String,
    summary: String,
    published_at_display: String,
    pinned: bool,
    tags: Vec<TagView>,
}

#[derive(Debug, Clone, Serialize)]
struct SearchResultView {
    slug: String,
    url: String,
    title: String,
    summary: String,
    kind: String,
    kind_label: String,
    date_display: String,
    snippet_html: String,
}

#[derive(Debug, Clone)]
struct AdjacentPostView {
    slug: String,
    title: String,
}

#[derive(Debug, Clone)]
struct ArchivePostView {
    slug: String,
    title: String,
    date_display: String,
}

#[derive(Debug, Clone)]
struct ArchiveMonthGroup {
    month: String,
    posts: Vec<ArchivePostView>,
}

#[derive(Debug, Clone)]
struct ArchiveYearGroup {
    year: String,
    months: Vec<ArchiveMonthGroup>,
}

#[derive(Template)]
#[template(path = "index.html")]
struct IndexTemplate {
    site_title: String,
    site_subtitle: String,
    author_name: String,
    custom_css: String,
    asset_version: String,
    page_title: String,
    meta_description: String,
    canonical_url: String,
    og_type: String,
    active_nav: String,
    nav_pages: Vec<NavPageView>,
    posts: Vec<PostCardView>,
    tags: Vec<TagCountView>,
    page: i64,
    total_pages: i64,
    has_prev: bool,
    has_next: bool,
    prev_page: i64,
    next_page: i64,
}

#[derive(Template)]
#[template(path = "post.html")]
struct PostDetailTemplate {
    site_title: String,
    #[allow(dead_code)]
    site_subtitle: String,
    author_name: String,
    custom_css: String,
    asset_version: String,
    page_title: String,
    meta_description: String,
    canonical_url: String,
    og_type: String,
    active_nav: String,
    nav_pages: Vec<NavPageView>,
    post_title: String,
    post_slug: String,
    post_summary: String,
    published_at_display: String,
    updated_at_display: String,
    rendered_html: String,
    toc: Vec<TocItem>,
    tags: Vec<TagView>,
    allow_pdf: bool,
    allow_source: bool,
    is_page: bool,
    pdf_url: String,
    source_url: String,
    preview_banner: String,
    giscus_repo: String,
    giscus_repo_id: String,
    giscus_category: String,
    giscus_category_id: String,
    word_count: usize,
    reading_minutes: usize,
    uncompiled_preview: bool,
    prev_post: Option<AdjacentPostView>,
    next_post: Option<AdjacentPostView>,
}

#[derive(Template)]
#[template(path = "archives.html")]
struct ArchivesTemplate {
    site_title: String,
    #[allow(dead_code)]
    site_subtitle: String,
    author_name: String,
    custom_css: String,
    asset_version: String,
    page_title: String,
    meta_description: String,
    canonical_url: String,
    og_type: String,
    active_nav: String,
    nav_pages: Vec<NavPageView>,
    groups: Vec<ArchiveYearGroup>,
}

#[derive(Template)]
#[template(path = "tags.html")]
struct TagsTemplate {
    site_title: String,
    #[allow(dead_code)]
    site_subtitle: String,
    author_name: String,
    custom_css: String,
    asset_version: String,
    page_title: String,
    meta_description: String,
    canonical_url: String,
    og_type: String,
    active_nav: String,
    nav_pages: Vec<NavPageView>,
    tags: Vec<TagCountView>,
}

#[derive(Template)]
#[template(path = "tag_detail.html")]
struct TagDetailTemplate {
    site_title: String,
    #[allow(dead_code)]
    site_subtitle: String,
    author_name: String,
    custom_css: String,
    asset_version: String,
    page_title: String,
    meta_description: String,
    canonical_url: String,
    og_type: String,
    active_nav: String,
    nav_pages: Vec<NavPageView>,
    tag_name: String,
    tag_slug: String,
    posts: Vec<PostCardView>,
    page: i64,
    total_pages: i64,
    has_prev: bool,
    has_next: bool,
    prev_page: i64,
    next_page: i64,
}

#[derive(Template)]
#[template(path = "search.html")]
struct SearchTemplate {
    site_title: String,
    #[allow(dead_code)]
    site_subtitle: String,
    author_name: String,
    custom_css: String,
    asset_version: String,
    page_title: String,
    meta_description: String,
    canonical_url: String,
    og_type: String,
    active_nav: String,
    nav_pages: Vec<NavPageView>,
    query: String,
    results: Vec<SearchResultView>,
}

#[derive(Template)]
#[template(path = "not_found.html")]
struct NotFoundTemplate {
    site_title: String,
    #[allow(dead_code)]
    site_subtitle: String,
    author_name: String,
    custom_css: String,
    asset_version: String,
    page_title: String,
    meta_description: String,
    canonical_url: String,
    og_type: String,
    active_nav: String,
    nav_pages: Vec<NavPageView>,
}

fn render_template<T: Template>(tpl: &T, status: StatusCode) -> Response {
    match tpl.render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(err) => {
            tracing::error!(error = %err, "Askama template render error");
            (StatusCode::INTERNAL_SERVER_ERROR, "Template render error").into_response()
        }
    }
}

pub(crate) fn sanitize_custom_css(css: &str) -> String {
    static CLOSE_STYLE_RE: OnceLock<Regex> = OnceLock::new();
    let re = CLOSE_STYLE_RE
        .get_or_init(|| Regex::new(r"(?i)</style").expect("valid closing style regex"));
    re.replace_all(css, r"<\/style").into_owned()
}

const SITE_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(60);

pub(crate) async fn load_site_chrome(state: &AppState) -> SiteChromeCache {
    if let Some(cached) = state.site_cache.read().clone() {
        let within_ttl = cached.cached_at.elapsed() < SITE_CACHE_TTL;
        let scheduled_due = cached
            .next_page_publish_at
            .is_some_and(|publish_at| Utc::now() >= publish_at);
        if within_ttl && !scheduled_due {
            return cached;
        }
    }

    let settings = queries::get_site_settings(&state.pool)
        .await
        .unwrap_or_default();
    let active_tpl = queries::get_active_template(&state.pool)
        .await
        .ok()
        .flatten();
    let (raw_css, template_version) = active_tpl
        .map(|t| (t.custom_css, t.version))
        .unwrap_or_else(|| (String::new(), 0));
    let nav_pages = queries::list_published_pages(&state.pool)
        .await
        .unwrap_or_default();
    let next_page_publish_at = queries::get_next_scheduled_page_publish_at(&state.pool)
        .await
        .ok()
        .flatten()
        .and_then(|raw| DateTime::parse_from_rfc3339(&raw).ok())
        .map(|dt| dt.with_timezone(&Utc));

    let chrome = SiteChromeCache {
        settings,
        custom_css: sanitize_custom_css(&raw_css),
        template_version,
        nav_pages,
        cached_at: std::time::Instant::now(),
        next_page_publish_at,
    };
    *state.site_cache.write() = Some(chrome.clone());
    chrome
}

fn to_nav_page_views(pages: &[NavPage]) -> Vec<NavPageView> {
    pages
        .iter()
        .map(|p| NavPageView {
            slug: p.slug.clone(),
            title: p.title.clone(),
        })
        .collect()
}

fn normalized_base_url(site_url: &str) -> &str {
    site_url.trim().trim_end_matches('/')
}

pub(crate) fn format_date_display(raw: &str) -> String {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return dt.format("%Y-%m-%d").to_string();
    }
    raw.chars().take(10).collect()
}

pub(crate) fn build_doc_meta(post: &Post, tags: &[Tag], settings: &SiteSettings) -> DocMeta {
    let published_raw = post.published_at.as_deref().unwrap_or(&post.created_at);
    DocMeta {
        title: post.title.clone(),
        summary: post.summary.clone(),
        author: settings.author_name.clone(),
        published_at: format_date_display(published_raw),
        updated_at: format_date_display(&post.updated_at),
        slug: post.slug.clone(),
        tags: tags.iter().map(|t| t.name.clone()).collect(),
    }
}

fn format_sitemap_lastmod(raw: &str) -> String {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return dt.to_rfc3339();
    }
    format_date_display(raw)
}

fn etag_matches(headers: &HeaderMap, etag: &str) -> bool {
    let Some(inm) = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let unquoted = etag.trim_matches('"');
    inm.split(',').map(str::trim).any(|candidate| {
        if candidate == "*" {
            return true;
        }
        let clean = candidate.strip_prefix("W/").unwrap_or(candidate).trim();
        clean == etag || clean.trim_matches('"') == unquoted
    })
}

fn is_cjk_ideograph(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2B73F
            | 0x2B740..=0x2B81F
            | 0x2B820..=0x2CEAF
            | 0x2CEB0..=0x2EBEF
            | 0x30000..=0x3134F
    )
}

fn count_words_from_plain_text(text: &str) -> usize {
    let mut count: usize = 0;
    let mut in_word = false;

    for ch in text.chars() {
        if is_cjk_ideograph(ch) {
            in_word = false;
            count += 1;
        } else if ch.is_alphanumeric() {
            if !in_word {
                count += 1;
                in_word = true;
            }
        } else if in_word && (ch == '\'' || ch == '\u{2019}') {
            // Keep apostrophes inside contractions.
        } else {
            in_word = false;
        }
    }

    count
}

fn count_words_from_html(html: &str) -> usize {
    let plain = crate::typst_engine::html_post::extract_plain_text_from_html(html);
    count_words_from_plain_text(&plain)
}

fn count_post_words(post: &Post) -> usize {
    if !post.plain_text.is_empty() {
        count_words_from_plain_text(&post.plain_text)
    } else {
        count_words_from_html(&post.rendered_html)
    }
}

fn estimate_reading_minutes(word_count: usize) -> usize {
    word_count.div_ceil(300).max(1)
}

fn to_tag_view(tag: Tag) -> TagView {
    TagView {
        name: tag.name,
        slug: tag.slug,
    }
}

fn to_tag_count_view(tag: TagWithCount) -> TagCountView {
    TagCountView {
        name: tag.name,
        slug: tag.slug,
        post_count: tag.post_count,
    }
}

fn to_post_card(item: PostListItemWithTags) -> PostCardView {
    let date_src = item
        .post
        .published_at
        .as_deref()
        .unwrap_or(&item.post.created_at);
    PostCardView {
        slug: item.post.slug,
        title: item.post.title,
        summary: item.post.summary,
        published_at_display: format_date_display(date_src),
        pinned: item.post.pinned != 0,
        tags: item.tags.into_iter().map(to_tag_view).collect(),
    }
}

fn to_search_result_view(row: SearchResultRow) -> SearchResultView {
    let is_page = row.kind == "page";
    let url = if is_page {
        format!("/{}", row.slug)
    } else {
        format!("/posts/{}", row.slug)
    };
    let kind_label = if is_page {
        "页面".to_string()
    } else {
        "文章".to_string()
    };
    let raw_date = row.published_at.as_deref().unwrap_or(&row.created_at);
    SearchResultView {
        slug: row.slug,
        url,
        title: row.title,
        summary: row.summary,
        kind: row.kind,
        kind_label,
        date_display: format_date_display(raw_date),
        snippet_html: row.snippet_html,
    }
}

fn pagination_meta(page: i64, total: i64, per_page: i64) -> (i64, i64, bool, bool, i64, i64) {
    let total_pages = ((total + per_page - 1) / per_page).max(1);
    let page = page.clamp(1, total_pages);
    let has_prev = page > 1;
    let has_next = page < total_pages;
    let prev_page = (page - 1).max(1);
    let next_page = (page + 1).min(total_pages);
    (page, total_pages, has_prev, has_next, prev_page, next_page)
}

async fn index_handler(State(state): State<AppState>, Query(query): Query<PageQuery>) -> Response {
    let requested_page = query.page.unwrap_or(1).max(1);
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
    render_template(&tpl, StatusCode::OK)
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

async fn post_detail_handler(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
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

    if etag_matches(&headers, &etag_value) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        if let Ok(val) = HeaderValue::from_str(&etag_value) {
            resp.headers_mut().insert(ETAG, val);
        }
        resp.headers_mut().insert(
            CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=60, must-revalidate"),
        );
        return resp;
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
    let mut resp = render_template(&tpl, StatusCode::OK);
    if resp.status() == StatusCode::OK {
        if let Ok(val) = HeaderValue::from_str(&etag_value) {
            resp.headers_mut().insert(ETAG, val);
        }
        resp.headers_mut().insert(
            CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=60, must-revalidate"),
        );
    }
    resp
}

async fn page_detail_handler(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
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

    if etag_matches(&headers, &etag_value) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        if let Ok(val) = HeaderValue::from_str(&etag_value) {
            resp.headers_mut().insert(ETAG, val);
        }
        resp.headers_mut().insert(
            CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=60, must-revalidate"),
        );
        return resp;
    }

    let published_raw = post
        .post
        .published_at
        .as_deref()
        .unwrap_or(&post.post.created_at);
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
    let mut resp = render_template(&tpl, StatusCode::OK);
    if resp.status() == StatusCode::OK {
        if let Ok(val) = HeaderValue::from_str(&etag_value) {
            resp.headers_mut().insert(ETAG, val);
        }
        resp.headers_mut().insert(
            CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=60, must-revalidate"),
        );
    }
    resp
}

async fn top_level_page_handler(
    state: State<AppState>,
    path: Path<String>,
    headers: HeaderMap,
) -> Response {
    page_detail_handler(state, path, headers).await
}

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

    if etag_matches(headers, &etag_value) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        if let Ok(val) = HeaderValue::from_str(&etag_value) {
            resp.headers_mut().insert(ETAG, val);
        }
        return resp;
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

    let allowed_hosts = remote_images::parse_allowed_hosts(&chrome.settings.pdf_allowed_image_hosts);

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
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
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

async fn post_pdf_handler(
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

async fn page_pdf_handler(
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

async fn top_level_page_pdf_handler(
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

    if etag_matches(headers, &etag_value) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        if let Ok(val) = HeaderValue::from_str(&etag_value) {
            resp.headers_mut().insert(ETAG, val);
        }
        resp.headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
        return resp;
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
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    resp
}

async fn post_source_handler(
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

async fn page_source_handler(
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

async fn top_level_page_source_handler(
    state: State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    if slug == "api" {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "Not found" }))).into_response();
    }
    page_source_handler(state, Path(slug), headers).await
}

async fn search_page_handler(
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

async fn search_api_handler(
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

async fn preview_token_handler(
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

async fn archives_handler(State(state): State<AppState>) -> Response {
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
    render_template(&tpl, StatusCode::OK)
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

async fn tags_handler(State(state): State<AppState>) -> Response {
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
    render_template(&tpl, StatusCode::OK)
}

async fn tag_detail_handler(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<PageQuery>,
) -> Response {
    let chrome = load_site_chrome(&state).await;
    let tag = match queries::get_tag_by_slug(&state.pool, &slug).await {
        Ok(Some(t)) => t,
        Ok(None) => return render_html_not_found(chrome, &state.asset_version),
        Err(err) => {
            tracing::error!(error = %err, slug = %slug, "Failed to load tag");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    let requested_page = query.page.unwrap_or(1).max(1);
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
    render_template(&tpl, StatusCode::OK)
}

async fn rss_handler(State(state): State<AppState>) -> Response {
    let chrome = load_site_chrome(&state).await;
    let settings = chrome.settings;
    let posts = queries::list_recent_published(&state.pool, 20)
        .await
        .unwrap_or_default();
    let base_url = normalized_base_url(&settings.site_url);
    let self_link = format!("{base_url}/rss.xml");

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <rss version=\"2.0\" xmlns:content=\"http://purl.org/rss/1.0/modules/content/\" xmlns:atom=\"http://www.w3.org/2005/Atom\">\n  <channel>\n",
    );
    xml.push_str(&format!(
        "    <title>{}</title>\n    <link>{}</link>\n    <description>{}</description>\n    <atom:link href=\"{}\" rel=\"self\" type=\"application/rss+xml\" />\n",
        xml_escape(&settings.site_title),
        xml_escape(base_url),
        xml_escape(&settings.site_subtitle),
        xml_escape(&self_link),
    ));

    for item in posts {
        let link = format!("{base_url}/posts/{}", item.post.slug);
        let pub_date = item
            .post
            .published_at
            .as_deref()
            .unwrap_or(&item.post.created_at);
        let rfc2822_date = DateTime::parse_from_rfc3339(pub_date)
            .map(|dt| dt.to_rfc2822())
            .unwrap_or_else(|_| pub_date.to_string());

        xml.push_str("    <item>\n");
        xml.push_str(&format!("      <title>{}</title>\n", xml_escape(&item.post.title)));
        xml.push_str(&format!("      <link>{}</link>\n", xml_escape(&link)));
        xml.push_str(&format!("      <guid>{}</guid>\n", xml_escape(&link)));
        xml.push_str(&format!(
            "      <pubDate>{}</pubDate>\n",
            xml_escape(&rfc2822_date)
        ));
        for tag in &item.tags {
            xml.push_str(&format!(
                "      <category>{}</category>\n",
                xml_escape(&tag.name)
            ));
        }
        xml.push_str(&format!(
            "      <description>{}</description>\n",
            xml_escape(&item.post.summary)
        ));
        let safe_cdata = item.post.rendered_html.replace("]]>", "]]]]><![CDATA[>");
        xml.push_str(&format!(
            "      <content:encoded><![CDATA[{safe_cdata}]]></content:encoded>\n"
        ));
        xml.push_str("    </item>\n");
    }

    xml.push_str("  </channel>\n</rss>\n");

    let mut resp = (StatusCode::OK, xml).into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/rss+xml; charset=utf-8"),
    );
    resp
}

async fn sitemap_handler(State(state): State<AppState>) -> Response {
    let chrome = load_site_chrome(&state).await;
    let base_url = normalized_base_url(&chrome.settings.site_url);
    let posts = queries::list_archive_posts(&state.pool)
        .await
        .unwrap_or_default();
    let pages = queries::list_all_published_pages_for_sitemap(&state.pool)
        .await
        .unwrap_or_default();
    let tags = queries::list_tags_with_counts(&state.pool, true)
        .await
        .unwrap_or_default();

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );

    for static_path in ["/", "/archives", "/tags"] {
        let loc = format!("{base_url}{static_path}");
        xml.push_str(&format!(
            "  <url>\n    <loc>{}</loc>\n  </url>\n",
            xml_escape(&loc)
        ));
    }

    for post in posts {
        let loc = format!("{base_url}/posts/{}", post.slug);
        let raw_lastmod = if !post.updated_at.trim().is_empty() {
            post.updated_at.as_str()
        } else {
            post.published_at.as_deref().unwrap_or(&post.created_at)
        };
        let lastmod = format_sitemap_lastmod(raw_lastmod);
        xml.push_str(&format!(
            "  <url>\n    <loc>{}</loc>\n    <lastmod>{}</lastmod>\n  </url>\n",
            xml_escape(&loc),
            xml_escape(&lastmod),
        ));
    }

    for page in pages {
        let loc = format!("{base_url}/{}", page.slug);
        let raw_lastmod = if !page.updated_at.trim().is_empty() {
            page.updated_at.as_str()
        } else {
            page.published_at.as_deref().unwrap_or(&page.created_at)
        };
        let lastmod = format_sitemap_lastmod(raw_lastmod);
        xml.push_str(&format!(
            "  <url>\n    <loc>{}</loc>\n    <lastmod>{}</lastmod>\n  </url>\n",
            xml_escape(&loc),
            xml_escape(&lastmod),
        ));
    }

    for tag in tags {
        let loc = format!("{base_url}/tags/{}", tag.slug);
        xml.push_str(&format!(
            "  <url>\n    <loc>{}</loc>\n  </url>\n",
            xml_escape(&loc)
        ));
    }

    xml.push_str("</urlset>\n");

    let mut resp = (StatusCode::OK, xml).into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/xml; charset=utf-8"),
    );
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("public, max-age=300"));
    resp
}

async fn robots_handler(State(state): State<AppState>) -> Response {
    let chrome = load_site_chrome(&state).await;
    let base_url = normalized_base_url(&chrome.settings.site_url);
    let body = format!(
        "User-agent: *\nAllow: /\nDisallow: /admin\nDisallow: /api/\nDisallow: /preview/\nSitemap: {base_url}/sitemap.xml\n"
    );

    let mut resp = (StatusCode::OK, body).into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    resp
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

async fn healthz_handler() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}

fn render_html_not_found(chrome: SiteChromeCache, asset_version: &str) -> Response {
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

pub async fn not_found_handler(State(state): State<AppState>, OriginalUri(uri): OriginalUri) -> Response {
    if uri.path().starts_with("/api/") {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Not found" })),
        )
            .into_response();
    }
    let chrome = load_site_chrome(&state).await;
    render_html_not_found(chrome, &state.asset_version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_custom_css_escapes_closing_style_tags() {
        let css = "body { color: red; } </style><script>alert(1)</script></STYLE>";
        let sanitized = sanitize_custom_css(css);
        assert!(!sanitized.to_ascii_lowercase().contains("</style"));
        assert!(sanitized.contains(r"<\/style>"));
    }

    #[test]
    fn word_count_and_reading_minutes_mixed_cjk_and_latin() {
        let html = "<p>Hello, world! 使用 <strong>Rust</strong> &amp; Typst 排版。</p>";
        // Hello (1), world (2), 使 (3), 用 (4), Rust (5), Typst (6), 排 (7), 版 (8)
        assert_eq!(count_words_from_html(html), 8);
        assert_eq!(estimate_reading_minutes(0), 1);
        assert_eq!(estimate_reading_minutes(300), 1);
        assert_eq!(estimate_reading_minutes(301), 2);
        assert_eq!(estimate_reading_minutes(600), 2);
        assert_eq!(estimate_reading_minutes(601), 3);
    }

    #[test]
    fn word_count_strips_style_and_script_blocks() {
        let html = "<style>.foo { color: red; font-size: 14px; }</style>\
                    <script>var secretToken = 'ignored'; console.log(123);</script>\
                    <p>Hello world 你好</p>";
        // Hello (1), world (2), 你 (3), 好 (4)
        assert_eq!(count_words_from_html(html), 4);
    }
}
