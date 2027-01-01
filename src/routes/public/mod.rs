mod feeds;
mod media;
mod pages;
mod search;
mod templates;

use axum::Router;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, NaiveDateTime, Utc};
use sha2::{Digest, Sha256};

use crate::cache::CachedPage;
use crate::db::models::{Post, SiteSettings, Tag};
use crate::db::queries;
use crate::typst_engine::DocMeta;
use crate::{AppState, SiteChromeCache};

pub use pages::not_found_handler;

pub(super) const POSTS_PER_PAGE: i64 = 10;
const SITE_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(60);

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(pages::index_handler))
        .route("/posts/{slug}", get(pages::post_detail_handler))
        .route("/posts/{slug}/pdf", get(media::post_pdf_handler))
        .route("/posts/{slug}/source.typ", get(media::post_source_handler))
        .route("/p/{slug}", get(pages::page_detail_handler))
        .route("/p/{slug}/pdf", get(media::page_pdf_handler))
        .route("/p/{slug}/source.typ", get(media::page_source_handler))
        .route("/search", get(search::search_page_handler))
        .route("/api/search", get(search::search_api_handler))
        .route("/preview/{token}", get(pages::preview_token_handler))
        .route("/archives", get(pages::archives_handler))
        .route("/tags", get(pages::tags_handler))
        .route("/tags/{slug}", get(pages::tag_detail_handler))
        .route("/rss.xml", get(feeds::rss_handler))
        .route("/feed.xml", get(feeds::rss_handler))
        .route("/sitemap.xml", get(feeds::sitemap_handler))
        .route("/robots.txt", get(feeds::robots_handler))
        .route("/healthz", get(feeds::healthz_handler))
        .route("/{slug}", get(pages::top_level_page_handler))
        .route("/{slug}/pdf", get(media::top_level_page_pdf_handler))
        .route(
            "/{slug}/source.typ",
            get(media::top_level_page_source_handler),
        )
}

/// Escape closing `</style` sequences (ASCII case-insensitive) without panicking regex init.
pub(crate) fn sanitize_custom_css(css: &str) -> String {
    const NEEDLE: &[u8] = b"</style";
    let bytes = css.as_bytes();
    if bytes.len() < NEEDLE.len() {
        return css.to_string();
    }

    let mut out = String::with_capacity(css.len());
    let mut i = 0;
    let mut copy_from = 0;
    while i + NEEDLE.len() <= bytes.len() {
        if bytes[i..i + NEEDLE.len()].eq_ignore_ascii_case(NEEDLE) {
            out.push_str(&css[copy_from..i]);
            out.push_str(r"<\/style");
            i += NEEDLE.len();
            copy_from = i;
        } else {
            i += 1;
        }
    }
    if copy_from < css.len() {
        out.push_str(&css[copy_from..]);
    }
    out
}

pub(crate) async fn load_site_chrome(state: &AppState) -> SiteChromeCache {
    if let Some(cached) = state.site_cache.read().clone() {
        let within_ttl = cached.cached_at.elapsed() < SITE_CACHE_TTL;
        let now = Utc::now();
        let scheduled_page_due = cached
            .next_page_publish_at
            .is_some_and(|publish_at| now >= publish_at);
        let scheduled_any_due = cached
            .next_scheduled_publish_at
            .is_some_and(|publish_at| now >= publish_at);
        if within_ttl && !scheduled_page_due && !scheduled_any_due {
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
        .and_then(|raw| parse_rfc3339_utc(&raw));
    let next_scheduled_publish_at = queries::get_next_scheduled_publish_at(&state.pool)
        .await
        .ok()
        .flatten()
        .and_then(|raw| parse_rfc3339_utc(&raw));

    let chrome = SiteChromeCache {
        settings,
        custom_css: sanitize_custom_css(&raw_css),
        template_version,
        nav_pages,
        cached_at: std::time::Instant::now(),
        next_page_publish_at,
        next_scheduled_publish_at,
    };
    *state.site_cache.write() = Some(chrome.clone());
    chrome
}

pub(super) fn normalized_base_url(site_url: &str) -> &str {
    site_url.trim().trim_end_matches('/')
}

pub(crate) fn format_date_display(raw: &str) -> String {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return dt.format("%Y-%m-%d").to_string();
    }
    raw.chars().take(10).collect()
}

pub(super) fn parse_rfc3339_utc(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

pub(super) fn format_http_date(dt: DateTime<Utc>) -> String {
    dt.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

pub(super) fn parse_http_date(raw: &str) -> Option<DateTime<Utc>> {
    let trimmed = raw.trim();
    if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, "%a, %d %b %Y %H:%M:%S GMT") {
        return Some(naive.and_utc());
    }
    DateTime::parse_from_rfc2822(trimmed)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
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

pub(super) fn compute_body_etag(prefix: &str, bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hex::encode(hasher.finalize());
    format!("\"{prefix}-{}\"", &digest[..16])
}

pub(super) fn etag_matches(headers: &HeaderMap, etag: &str) -> bool {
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

/// Evaluate RFC 9110 §13.1.3 conditional GET headers (`If-None-Match` takes precedence over `If-Modified-Since`).
pub(super) fn check_not_modified(
    headers: &HeaderMap,
    etag: &str,
    last_modified: Option<DateTime<Utc>>,
) -> bool {
    if headers.contains_key(IF_NONE_MATCH) {
        return etag_matches(headers, etag);
    }
    if let (Some(ims_raw), Some(lm)) = (
        headers.get(IF_MODIFIED_SINCE).and_then(|v| v.to_str().ok()),
        last_modified,
    ) && let Some(ims) = parse_http_date(ims_raw)
    {
        return lm.timestamp() <= ims.timestamp();
    }
    false
}

pub(super) fn not_modified_response(
    etag: &str,
    last_modified: Option<DateTime<Utc>>,
    cache_control: &'static str,
) -> Response {
    let mut resp = StatusCode::NOT_MODIFIED.into_response();
    if let Ok(val) = HeaderValue::from_str(etag) {
        resp.headers_mut().insert(ETAG, val);
    }
    if let Some(lm) = last_modified
        && let Ok(val) = HeaderValue::from_str(&format_http_date(lm))
    {
        resp.headers_mut().insert(LAST_MODIFIED, val);
    }
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
    resp
}

pub(super) fn respond_with_cached_page(entry: &CachedPage, headers: &HeaderMap) -> Response {
    if check_not_modified(headers, &entry.etag, entry.last_modified) {
        return not_modified_response(&entry.etag, entry.last_modified, entry.cache_control);
    }

    let mut resp = (StatusCode::OK, entry.body.clone()).into_response();
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(entry.content_type));
    if let Ok(val) = HeaderValue::from_str(&entry.etag) {
        resp.headers_mut().insert(ETAG, val);
    }
    if let Some(lm) = entry.last_modified
        && let Ok(val) = HeaderValue::from_str(&format_http_date(lm))
    {
        resp.headers_mut().insert(LAST_MODIFIED, val);
    }
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static(entry.cache_control));
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use templates::{count_words_from_html, estimate_reading_minutes};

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
        assert_eq!(count_words_from_html(html), 4);
    }

    #[test]
    fn conditional_get_etag_precedes_if_modified_since() {
        let lm = DateTime::parse_from_rfc3339("2026-05-01T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let http_date = format_http_date(lm);
        let mut headers = HeaderMap::new();
        headers.insert(
            IF_MODIFIED_SINCE,
            HeaderValue::from_str(&http_date).unwrap(),
        );
        assert!(check_not_modified(&headers, "\"new-etag\"", Some(lm)));

        // Non-matching If-None-Match overrides matching If-Modified-Since -> must return 200.
        headers.insert(IF_NONE_MATCH, HeaderValue::from_static("\"old-etag\""));
        assert!(!check_not_modified(&headers, "\"new-etag\"", Some(lm)));
    }
}
