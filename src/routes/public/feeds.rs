use std::time::Instant;

use axum::Json;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::DateTime;
use serde_json::json;

use crate::AppState;
use crate::cache::CachedPage;
use crate::db::queries;

use super::{
    compute_body_etag, format_date_display, load_site_chrome, normalized_base_url,
    respond_with_cached_page,
};

const RSS_CACHE_CONTROL: &str = "public, max-age=300, must-revalidate";
const SITEMAP_CACHE_CONTROL: &str = "public, max-age=300";

fn format_sitemap_lastmod(raw: &str) -> String {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return dt.to_rfc3339();
    }
    format_date_display(raw)
}

pub(super) async fn rss_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let cache_key = "rss".to_string();
    if let Some(entry) = state.page_cache.read().get(&cache_key) {
        return respond_with_cached_page(&entry, &headers);
    }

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
        xml.push_str(&format!(
            "      <title>{}</title>\n",
            xml_escape(&item.post.title)
        ));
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

    let body = xml.into_bytes();
    let etag = compute_body_etag("rss", &body);
    let entry = CachedPage {
        body,
        content_type: "application/rss+xml; charset=utf-8",
        etag,
        last_modified: None,
        cache_control: RSS_CACHE_CONTROL,
        cached_at: Instant::now(),
        expires_at: chrome.next_scheduled_publish_at,
    };
    let resp = respond_with_cached_page(&entry, &headers);
    state.page_cache.write().insert(cache_key, entry);
    resp
}

pub(super) async fn sitemap_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let cache_key = "sitemap".to_string();
    if let Some(entry) = state.page_cache.read().get(&cache_key) {
        return respond_with_cached_page(&entry, &headers);
    }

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

    let body = xml.into_bytes();
    let etag = compute_body_etag("map", &body);
    let entry = CachedPage {
        body,
        content_type: "application/xml; charset=utf-8",
        etag,
        last_modified: None,
        cache_control: SITEMAP_CACHE_CONTROL,
        cached_at: Instant::now(),
        expires_at: chrome.next_scheduled_publish_at,
    };
    let resp = respond_with_cached_page(&entry, &headers);
    state.page_cache.write().insert(cache_key, entry);
    resp
}

pub(super) async fn robots_handler(State(state): State<AppState>) -> Response {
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
    resp.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=3600"),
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

pub(super) async fn healthz_handler() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}
