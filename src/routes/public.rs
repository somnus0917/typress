use std::collections::BTreeMap;

use askama::Template;
use axum::extract::{OriginalUri, Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Datelike};
use serde::Deserialize;
use serde_json::json;

use crate::db::models::{Post, PostWithTags, SiteSettings, Tag, TagWithCount};
use crate::db::queries;
use crate::typst_engine::{remote_images, TocItem};
use crate::AppState;

const POSTS_PER_PAGE: i64 = 10;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(index_handler))
        .route("/posts/{slug}", get(post_detail_handler))
        .route("/posts/{slug}/pdf", get(post_pdf_handler))
        .route("/archives", get(archives_handler))
        .route("/tags", get(tags_handler))
        .route("/tags/{slug}", get(tag_detail_handler))
        .route("/rss.xml", get(rss_handler))
        .route("/feed.xml", get(rss_handler))
        .route("/healthz", get(healthz_handler))
}

#[derive(Debug, Deserialize)]
struct PageQuery {
    page: Option<i64>,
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
    tags: Vec<TagView>,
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
    page_title: String,
    active_nav: String,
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
    site_subtitle: String,
    author_name: String,
    custom_css: String,
    page_title: String,
    active_nav: String,
    post_title: String,
    post_slug: String,
    post_summary: String,
    published_at_display: String,
    updated_at_display: String,
    rendered_html: String,
    toc: Vec<TocItem>,
    tags: Vec<TagView>,
    allow_pdf: bool,
}

#[derive(Template)]
#[template(path = "archives.html")]
struct ArchivesTemplate {
    site_title: String,
    site_subtitle: String,
    author_name: String,
    custom_css: String,
    page_title: String,
    active_nav: String,
    groups: Vec<ArchiveYearGroup>,
}

#[derive(Template)]
#[template(path = "tags.html")]
struct TagsTemplate {
    site_title: String,
    site_subtitle: String,
    author_name: String,
    custom_css: String,
    page_title: String,
    active_nav: String,
    tags: Vec<TagCountView>,
}

#[derive(Template)]
#[template(path = "tag_detail.html")]
struct TagDetailTemplate {
    site_title: String,
    site_subtitle: String,
    author_name: String,
    custom_css: String,
    page_title: String,
    active_nav: String,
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
#[template(path = "not_found.html")]
struct NotFoundTemplate {
    site_title: String,
    site_subtitle: String,
    author_name: String,
    custom_css: String,
    page_title: String,
    active_nav: String,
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

async fn load_site_chrome(state: &AppState) -> (SiteSettings, String) {
    let settings = queries::get_site_settings(&state.pool)
        .await
        .unwrap_or_default();
    let custom_css = queries::get_active_template(&state.pool)
        .await
        .ok()
        .flatten()
        .map(|t| t.custom_css)
        .unwrap_or_default();
    (settings, custom_css)
}

fn format_date_display(raw: &str) -> String {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return dt.format("%Y-%m-%d").to_string();
    }
    raw.chars().take(10).collect()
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

fn to_post_card(item: PostWithTags) -> PostCardView {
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
        tags: item.tags.into_iter().map(to_tag_view).collect(),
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
    let (settings, custom_css) = load_site_chrome(&state).await;

    let (items, total) = match queries::list_published_posts(&state.pool, requested_page, POSTS_PER_PAGE, None).await {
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

    let tpl = IndexTemplate {
        page_title: settings.site_title.clone(),
        site_title: settings.site_title,
        site_subtitle: settings.site_subtitle,
        author_name: settings.author_name,
        custom_css,
        active_nav: "home".to_string(),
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

async fn post_detail_handler(State(state): State<AppState>, Path(slug): Path<String>) -> Response {
    let (settings, custom_css) = load_site_chrome(&state).await;
    let post = match queries::get_published_post_by_slug(&state.pool, &slug).await {
        Ok(Some(p)) => p,
        Ok(None) => return render_html_not_found(settings, custom_css),
        Err(err) => {
            tracing::error!(error = %err, slug = %slug, "Failed to load post");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    let toc: Vec<TocItem> = serde_json::from_str(&post.post.toc_json).unwrap_or_default();
    let published_raw = post
        .post
        .published_at
        .as_deref()
        .unwrap_or(&post.post.created_at);

    let tpl = PostDetailTemplate {
        page_title: format!("{} · {}", post.post.title, settings.site_title),
        site_title: settings.site_title,
        site_subtitle: settings.site_subtitle,
        author_name: settings.author_name,
        custom_css,
        active_nav: "home".to_string(),
        post_title: post.post.title,
        post_slug: post.post.slug,
        post_summary: post.post.summary,
        published_at_display: format_date_display(published_raw),
        updated_at_display: format_date_display(&post.post.updated_at),
        rendered_html: post.post.rendered_html,
        toc,
        tags: post.tags.into_iter().map(to_tag_view).collect(),
        allow_pdf: post.post.allow_pdf != 0,
    };
    render_template(&tpl, StatusCode::OK)
}

async fn post_pdf_handler(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    let post_with_tags = match queries::get_published_post_by_slug(&state.pool, &slug).await {
        Ok(Some(p)) => p,
        Ok(None) => {
            let (settings, custom_css) = load_site_chrome(&state).await;
            return render_html_not_found(settings, custom_css);
        }
        Err(err) => {
            tracing::error!(error = %err, slug = %slug, "Failed to load post for PDF");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    let post = post_with_tags.post;
    if post.allow_pdf == 0 {
        return (StatusCode::NOT_FOUND, "PDF export disabled for this post").into_response();
    }

    let etag_value = format!("\"{}\"", post.content_hash);
    if let Some(inm) = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
        let matched = inm
            .split(',')
            .map(str::trim)
            .any(|candidate| candidate == "*" || candidate == etag_value || candidate == post.content_hash);
        if matched {
            let mut resp = StatusCode::NOT_MODIFIED.into_response();
            if let Ok(val) = HeaderValue::from_str(&etag_value) {
                resp.headers_mut().insert(ETAG, val);
            }
            return resp;
        }
    }

    let tpl = match queries::get_template_by_version(&state.pool, post.template_version).await {
        Ok(Some(t)) => t,
        _ => match queries::get_active_template(&state.pool).await {
            Ok(Some(t)) => t,
            _ => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Active template not found",
                )
                    .into_response();
            }
        },
    };

    let settings = queries::get_site_settings(&state.pool)
        .await
        .unwrap_or_default();
    let allowed_hosts = remote_images::parse_allowed_hosts(&settings.pdf_allowed_image_hosts);

    match state
        .engine
        .get_or_compile_cached_pdf(
            &post.slug,
            &post.content_hash,
            &post.source_typ,
            &tpl.typst_code,
            &allowed_hosts,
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

async fn archives_handler(State(state): State<AppState>) -> Response {
    let (settings, custom_css) = load_site_chrome(&state).await;
    let posts = queries::list_all_published_for_archive(&state.pool)
        .await
        .unwrap_or_default();

    let groups = build_archive_groups(posts);
    let tpl = ArchivesTemplate {
        page_title: format!("Archives · {}", settings.site_title),
        site_title: settings.site_title,
        site_subtitle: settings.site_subtitle,
        author_name: settings.author_name,
        custom_css,
        active_nav: "archives".to_string(),
        groups,
    };
    render_template(&tpl, StatusCode::OK)
}

fn build_archive_groups(posts: Vec<Post>) -> Vec<ArchiveYearGroup> {
    // Use BTreeMap with negative keys or iterate in reverse for descending order.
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
    let (settings, custom_css) = load_site_chrome(&state).await;
    let tags = queries::list_tags_with_counts(&state.pool, true)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(to_tag_count_view)
        .collect();

    let tpl = TagsTemplate {
        page_title: format!("Tags · {}", settings.site_title),
        site_title: settings.site_title,
        site_subtitle: settings.site_subtitle,
        author_name: settings.author_name,
        custom_css,
        active_nav: "tags".to_string(),
        tags,
    };
    render_template(&tpl, StatusCode::OK)
}

async fn tag_detail_handler(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<PageQuery>,
) -> Response {
    let (settings, custom_css) = load_site_chrome(&state).await;
    let tag = match queries::get_tag_by_slug(&state.pool, &slug).await {
        Ok(Some(t)) => t,
        Ok(None) => return render_html_not_found(settings, custom_css),
        Err(err) => {
            tracing::error!(error = %err, slug = %slug, "Failed to load tag");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    let requested_page = query.page.unwrap_or(1).max(1);
    let (items, total) =
        match queries::list_published_posts(&state.pool, requested_page, POSTS_PER_PAGE, Some(&tag.slug)).await {
            Ok(res) => res,
            Err(err) => {
                tracing::error!(error = %err, slug = %slug, "Failed to list tag posts");
                return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
            }
        };

    let (page, total_pages, has_prev, has_next, prev_page, next_page) =
        pagination_meta(requested_page, total, POSTS_PER_PAGE);

    let tpl = TagDetailTemplate {
        page_title: format!("Tag: {} · {}", tag.name, settings.site_title),
        site_title: settings.site_title,
        site_subtitle: settings.site_subtitle,
        author_name: settings.author_name,
        custom_css,
        active_nav: "tags".to_string(),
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
    let settings = queries::get_site_settings(&state.pool)
        .await
        .unwrap_or_default();
    let posts = queries::list_recent_published(&state.pool, 20)
        .await
        .unwrap_or_default();
    let base_url = settings.site_url.trim_end_matches('/');

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <rss version=\"2.0\">\n  <channel>\n",
    );
    xml.push_str(&format!(
        "    <title>{}</title>\n    <link>{}</link>\n    <description>{}</description>\n",
        xml_escape(&settings.site_title),
        xml_escape(base_url),
        xml_escape(&settings.site_subtitle),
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
        xml.push_str(&format!(
            "      <description>{}</description>\n",
            xml_escape(&item.post.summary)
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

fn render_html_not_found(settings: SiteSettings, custom_css: String) -> Response {
    let tpl = NotFoundTemplate {
        page_title: format!("404 Not Found · {}", settings.site_title),
        site_title: settings.site_title,
        site_subtitle: settings.site_subtitle,
        author_name: settings.author_name,
        custom_css,
        active_nav: String::new(),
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
    let (settings, custom_css) = load_site_chrome(&state).await;
    render_html_not_found(settings, custom_css)
}
