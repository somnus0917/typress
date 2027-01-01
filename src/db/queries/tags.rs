use std::collections::HashMap;

use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use super::super::models::{
    Post, PostListItem, PostListItemWithTags, PostWithTags, Tag, TagWithCount,
};
use super::{begin_immediate, now_rfc3339};

pub fn slugify_tag(name: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in name.trim().to_lowercase().chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_' || ch == '/')
            && !prev_dash
            && !out.is_empty()
        {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "tag".to_string()
    } else {
        trimmed
    }
}

async fn fetch_tags_map(
    pool: &SqlitePool,
    post_ids: &[i64],
) -> anyhow::Result<HashMap<i64, Vec<Tag>>> {
    if post_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
        "SELECT pt.post_id, t.id, t.name, t.slug \
         FROM post_tags pt \
         JOIN tags t ON t.id = pt.tag_id \
         WHERE pt.post_id IN (",
    );
    let mut separated = qb.separated(", ");
    for post_id in post_ids {
        separated.push_bind(*post_id);
    }
    separated.push_unseparated(") ORDER BY t.name COLLATE NOCASE ASC");

    let rows = qb.build().fetch_all(pool).await?;
    let mut map: HashMap<i64, Vec<Tag>> = HashMap::new();
    for row in rows {
        let post_id: i64 = row.try_get("post_id")?;
        let tag = Tag {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            slug: row.try_get("slug")?,
        };
        map.entry(post_id).or_default().push(tag);
    }
    Ok(map)
}

pub(super) async fn attach_tags_batch(
    pool: &SqlitePool,
    posts: Vec<Post>,
) -> anyhow::Result<Vec<PostWithTags>> {
    if posts.is_empty() {
        return Ok(Vec::new());
    }

    let post_ids: Vec<i64> = posts.iter().map(|p| p.id).collect();
    let mut map = fetch_tags_map(pool, &post_ids).await?;

    Ok(posts
        .into_iter()
        .map(|post| {
            let tags = map.remove(&post.id).unwrap_or_default();
            PostWithTags { post, tags }
        })
        .collect())
}

pub(super) async fn attach_tags_batch_for_list(
    pool: &SqlitePool,
    posts: Vec<PostListItem>,
) -> anyhow::Result<Vec<PostListItemWithTags>> {
    if posts.is_empty() {
        return Ok(Vec::new());
    }

    let post_ids: Vec<i64> = posts.iter().map(|p| p.id).collect();
    let mut map = fetch_tags_map(pool, &post_ids).await?;

    Ok(posts
        .into_iter()
        .map(|post| {
            let tags = map.remove(&post.id).unwrap_or_default();
            PostListItemWithTags { post, tags }
        })
        .collect())
}

pub async fn get_tags_for_post(pool: &SqlitePool, post_id: i64) -> anyhow::Result<Vec<Tag>> {
    let tags = sqlx::query_as::<_, Tag>(
        "SELECT t.id, t.name, t.slug \
         FROM tags t \
         JOIN post_tags pt ON pt.tag_id = t.id \
         WHERE pt.post_id = ? \
         ORDER BY t.name COLLATE NOCASE ASC",
    )
    .bind(post_id)
    .fetch_all(pool)
    .await?;
    Ok(tags)
}

pub(super) async fn set_post_tags_tx(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    post_id: i64,
    tag_names: &[String],
) -> anyhow::Result<Vec<Tag>> {
    sqlx::query("DELETE FROM post_tags WHERE post_id = ?")
        .bind(post_id)
        .execute(&mut **tx)
        .await?;

    let mut seen = std::collections::HashSet::new();
    let mut result_tags = Vec::new();

    for raw in tag_names {
        let name = raw.trim();
        if name.is_empty() {
            continue;
        }
        let slug = slugify_tag(name);
        if !seen.insert(slug.clone()) {
            continue;
        }

        sqlx::query("INSERT OR IGNORE INTO tags (name, slug) VALUES (?, ?)")
            .bind(name)
            .bind(&slug)
            .execute(&mut **tx)
            .await?;

        let tag = sqlx::query_as::<_, Tag>("SELECT id, name, slug FROM tags WHERE slug = ?")
            .bind(&slug)
            .fetch_one(&mut **tx)
            .await?;

        sqlx::query("INSERT OR IGNORE INTO post_tags (post_id, tag_id) VALUES (?, ?)")
            .bind(post_id)
            .bind(tag.id)
            .execute(&mut **tx)
            .await?;

        result_tags.push(tag);
    }

    // Remove orphaned tags so tag listings stay clean.
    sqlx::query("DELETE FROM tags WHERE id NOT IN (SELECT DISTINCT tag_id FROM post_tags)")
        .execute(&mut **tx)
        .await?;

    Ok(result_tags)
}

pub async fn set_post_tags(
    pool: &SqlitePool,
    post_id: i64,
    tag_names: &[String],
) -> anyhow::Result<Vec<Tag>> {
    let mut tx = begin_immediate(pool).await?;
    let result_tags = set_post_tags_tx(&mut tx, post_id, tag_names).await?;
    tx.commit().await?;
    Ok(result_tags)
}

pub async fn list_tags_with_counts(
    pool: &SqlitePool,
    published_only: bool,
) -> anyhow::Result<Vec<TagWithCount>> {
    let tags = if published_only {
        let now = now_rfc3339();
        sqlx::query_as::<_, TagWithCount>(
            "SELECT t.id, t.name, t.slug, COUNT(p.id) as post_count \
             FROM tags t \
             JOIN post_tags pt ON pt.tag_id = t.id \
             JOIN posts p ON p.id = pt.post_id \
               AND p.kind = 'post' \
               AND p.status = 'published' \
               AND (p.published_at IS NULL OR p.published_at <= ?) \
             GROUP BY t.id, t.name, t.slug \
             HAVING COUNT(p.id) > 0 \
             ORDER BY post_count DESC, t.name COLLATE NOCASE ASC",
        )
        .bind(&now)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as::<_, TagWithCount>(
            "SELECT t.id, t.name, t.slug, COUNT(pt.post_id) as post_count \
             FROM tags t \
             LEFT JOIN post_tags pt ON pt.tag_id = t.id \
             GROUP BY t.id, t.name, t.slug \
             ORDER BY post_count DESC, t.name COLLATE NOCASE ASC",
        )
        .fetch_all(pool)
        .await?
    };

    Ok(tags)
}

pub async fn get_tag_by_slug(pool: &SqlitePool, slug: &str) -> anyhow::Result<Option<Tag>> {
    let tag = sqlx::query_as::<_, Tag>("SELECT id, name, slug FROM tags WHERE slug = ?")
        .bind(slug)
        .fetch_optional(pool)
        .await?;
    Ok(tag)
}
