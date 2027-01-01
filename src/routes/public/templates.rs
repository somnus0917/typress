use askama::Template;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use serde::Serialize;

use crate::db::models::{NavPage, Post, PostListItemWithTags, SearchResultRow, Tag, TagWithCount};
use crate::typst_engine::TocItem;

use super::format_date_display;

#[derive(Debug, Clone)]
pub(super) struct NavPageView {
    pub slug: String,
    pub title: String,
}

#[derive(Debug, Clone)]
pub(super) struct TagView {
    pub name: String,
    pub slug: String,
}

#[derive(Debug, Clone)]
pub(super) struct TagCountView {
    pub name: String,
    pub slug: String,
    pub post_count: i64,
}

#[derive(Debug, Clone)]
pub(super) struct PostCardView {
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub published_at_display: String,
    pub pinned: bool,
    pub tags: Vec<TagView>,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct SearchResultView {
    pub slug: String,
    pub url: String,
    pub title: String,
    pub summary: String,
    pub kind: String,
    pub kind_label: String,
    pub date_display: String,
    pub snippet_html: String,
}

#[derive(Debug, Clone)]
pub(super) struct AdjacentPostView {
    pub slug: String,
    pub title: String,
}

#[derive(Debug, Clone)]
pub(super) struct ArchivePostView {
    pub slug: String,
    pub title: String,
    pub date_display: String,
}

#[derive(Debug, Clone)]
pub(super) struct ArchiveMonthGroup {
    pub month: String,
    pub posts: Vec<ArchivePostView>,
}

#[derive(Debug, Clone)]
pub(super) struct ArchiveYearGroup {
    pub year: String,
    pub months: Vec<ArchiveMonthGroup>,
}

#[derive(Template)]
#[template(path = "index.html")]
pub(super) struct IndexTemplate {
    pub site_title: String,
    pub site_subtitle: String,
    pub author_name: String,
    pub custom_css: String,
    pub asset_version: String,
    pub page_title: String,
    pub meta_description: String,
    pub canonical_url: String,
    pub og_type: String,
    pub active_nav: String,
    pub nav_pages: Vec<NavPageView>,
    pub posts: Vec<PostCardView>,
    pub tags: Vec<TagCountView>,
    pub page: i64,
    pub total_pages: i64,
    pub has_prev: bool,
    pub has_next: bool,
    pub prev_page: i64,
    pub next_page: i64,
}

#[derive(Template)]
#[template(path = "post.html")]
pub(super) struct PostDetailTemplate {
    pub site_title: String,
    #[allow(dead_code)]
    pub site_subtitle: String,
    pub author_name: String,
    pub custom_css: String,
    pub asset_version: String,
    pub page_title: String,
    pub meta_description: String,
    pub canonical_url: String,
    pub og_type: String,
    pub active_nav: String,
    pub nav_pages: Vec<NavPageView>,
    pub post_title: String,
    pub post_slug: String,
    pub post_summary: String,
    pub published_at_display: String,
    pub updated_at_display: String,
    pub rendered_html: String,
    pub toc: Vec<TocItem>,
    pub tags: Vec<TagView>,
    pub allow_pdf: bool,
    pub allow_source: bool,
    pub is_page: bool,
    pub pdf_url: String,
    pub source_url: String,
    pub preview_banner: String,
    pub giscus_repo: String,
    pub giscus_repo_id: String,
    pub giscus_category: String,
    pub giscus_category_id: String,
    pub word_count: usize,
    pub reading_minutes: usize,
    pub uncompiled_preview: bool,
    pub prev_post: Option<AdjacentPostView>,
    pub next_post: Option<AdjacentPostView>,
}

#[derive(Template)]
#[template(path = "archives.html")]
pub(super) struct ArchivesTemplate {
    pub site_title: String,
    #[allow(dead_code)]
    pub site_subtitle: String,
    pub author_name: String,
    pub custom_css: String,
    pub asset_version: String,
    pub page_title: String,
    pub meta_description: String,
    pub canonical_url: String,
    pub og_type: String,
    pub active_nav: String,
    pub nav_pages: Vec<NavPageView>,
    pub groups: Vec<ArchiveYearGroup>,
}

#[derive(Template)]
#[template(path = "tags.html")]
pub(super) struct TagsTemplate {
    pub site_title: String,
    #[allow(dead_code)]
    pub site_subtitle: String,
    pub author_name: String,
    pub custom_css: String,
    pub asset_version: String,
    pub page_title: String,
    pub meta_description: String,
    pub canonical_url: String,
    pub og_type: String,
    pub active_nav: String,
    pub nav_pages: Vec<NavPageView>,
    pub tags: Vec<TagCountView>,
}

#[derive(Template)]
#[template(path = "tag_detail.html")]
pub(super) struct TagDetailTemplate {
    pub site_title: String,
    #[allow(dead_code)]
    pub site_subtitle: String,
    pub author_name: String,
    pub custom_css: String,
    pub asset_version: String,
    pub page_title: String,
    pub meta_description: String,
    pub canonical_url: String,
    pub og_type: String,
    pub active_nav: String,
    pub nav_pages: Vec<NavPageView>,
    pub tag_name: String,
    pub tag_slug: String,
    pub posts: Vec<PostCardView>,
    pub page: i64,
    pub total_pages: i64,
    pub has_prev: bool,
    pub has_next: bool,
    pub prev_page: i64,
    pub next_page: i64,
}

#[derive(Template)]
#[template(path = "search.html")]
pub(super) struct SearchTemplate {
    pub site_title: String,
    #[allow(dead_code)]
    pub site_subtitle: String,
    pub author_name: String,
    pub custom_css: String,
    pub asset_version: String,
    pub page_title: String,
    pub meta_description: String,
    pub canonical_url: String,
    pub og_type: String,
    pub active_nav: String,
    pub nav_pages: Vec<NavPageView>,
    pub query: String,
    pub results: Vec<SearchResultView>,
}

#[derive(Template)]
#[template(path = "not_found.html")]
pub(super) struct NotFoundTemplate {
    pub site_title: String,
    #[allow(dead_code)]
    pub site_subtitle: String,
    pub author_name: String,
    pub custom_css: String,
    pub asset_version: String,
    pub page_title: String,
    pub meta_description: String,
    pub canonical_url: String,
    pub og_type: String,
    pub active_nav: String,
    pub nav_pages: Vec<NavPageView>,
}

pub(super) fn render_template<T: Template>(tpl: &T, status: StatusCode) -> Response {
    match tpl.render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(err) => {
            tracing::error!(error = %err, "Askama template render error");
            (StatusCode::INTERNAL_SERVER_ERROR, "Template render error").into_response()
        }
    }
}

pub(super) fn to_nav_page_views(pages: &[NavPage]) -> Vec<NavPageView> {
    pages
        .iter()
        .map(|p| NavPageView {
            slug: p.slug.clone(),
            title: p.title.clone(),
        })
        .collect()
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

pub(super) fn count_words_from_html(html: &str) -> usize {
    let plain = crate::typst_engine::html_post::extract_plain_text_from_html(html);
    count_words_from_plain_text(&plain)
}

pub(super) fn count_post_words(post: &Post) -> usize {
    if !post.plain_text.is_empty() {
        count_words_from_plain_text(&post.plain_text)
    } else {
        count_words_from_html(&post.rendered_html)
    }
}

pub(super) fn estimate_reading_minutes(word_count: usize) -> usize {
    word_count.div_ceil(300).max(1)
}

pub(super) fn to_tag_view(tag: Tag) -> TagView {
    TagView {
        name: tag.name,
        slug: tag.slug,
    }
}

pub(super) fn to_tag_count_view(tag: TagWithCount) -> TagCountView {
    TagCountView {
        name: tag.name,
        slug: tag.slug,
        post_count: tag.post_count,
    }
}

pub(super) fn to_post_card(item: PostListItemWithTags) -> PostCardView {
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

pub(super) fn to_search_result_view(row: SearchResultRow) -> SearchResultView {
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

pub(super) fn pagination_meta(
    page: i64,
    total: i64,
    per_page: i64,
) -> (i64, i64, bool, bool, i64, i64) {
    let total_pages = ((total + per_page - 1) / per_page).max(1);
    let page = page.clamp(1, total_pages);
    let has_prev = page > 1;
    let has_next = page < total_pages;
    let prev_page = (page - 1).max(1);
    let next_page = (page + 1).min(total_pages);
    (page, total_pages, has_prev, has_next, prev_page, next_page)
}
