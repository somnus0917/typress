mod posts;
mod revisions;
mod search;
mod sessions;
mod settings;
mod tags;
mod templates;

#[cfg(test)]
mod tests;

use chrono::Utc;
use sqlx::{Sqlite, SqlitePool};

pub use posts::{
    count_posts, create_post, delete_post, get_adjacent_published_posts,
    get_next_scheduled_page_publish_at, get_next_scheduled_publish_at, get_post_by_id,
    get_post_by_slug, get_published_page_by_slug, get_published_post_by_slug,
    list_all_posts_with_tags, list_all_published_for_archive, list_all_published_full,
    list_all_published_pages_for_sitemap, list_archive_posts, list_post_summaries, list_posts,
    list_published_pages, list_published_post_summaries, list_published_posts,
    list_recent_published, update_post, update_post_compiled,
};
pub use revisions::{
    create_preview_token, delete_preview_tokens_for_post, get_post_revision,
    get_valid_preview_token, list_post_revisions, list_valid_preview_tokens_for_post,
    purge_expired_preview_tokens,
};
pub use search::{backfill_search_index, search_published_posts};
pub use sessions::{
    create_session, delete_other_sessions, delete_session, get_valid_session, list_valid_sessions,
    purge_expired_sessions,
};
pub use settings::{
    ensure_default_settings, get_setting, get_site_settings, save_site_settings, set_setting,
};
pub use tags::{
    get_tag_by_slug, get_tags_for_post, list_tags_with_counts, set_post_tags, slugify_tag,
};
pub use templates::{
    create_template_version, ensure_default_template, get_active_template, get_template_by_version,
    list_all_templates, list_template_summaries,
};

pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339()
}

pub(super) async fn begin_immediate(
    pool: &SqlitePool,
) -> Result<sqlx::Transaction<'static, Sqlite>, sqlx::Error> {
    pool.begin_with("BEGIN IMMEDIATE").await
}

pub(super) fn escape_like_pattern(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len() + 2);
    escaped.push('%');
    for ch in input.chars() {
        match ch {
            '\\' | '%' | '_' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            _ => escaped.push(ch),
        }
    }
    escaped.push('%');
    escaped
}
