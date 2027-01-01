use std::collections::HashMap;

use chrono::Utc;
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use super::models::{
    AdjacentPost, ArchivePostRow, NavPage, NewPost, Post, PostFilter, PostListItem,
    PostListItemWithTags, PostRevision, PostRevisionSummary, PostWithTags, PreviewToken,
    SearchResultRow, Session, SiteSettings, Tag, TagWithCount, Template, TemplateSummary,
    UpdatePost,
};

pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339()
}

async fn begin_immediate(
    pool: &SqlitePool,
) -> Result<sqlx::Transaction<'static, Sqlite>, sqlx::Error> {
    pool.begin_with("BEGIN IMMEDIATE").await
}

pub fn slugify_tag(name: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in name.trim().to_lowercase().chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_' || ch == '/') && !prev_dash && !out.is_empty() {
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

async fn attach_tags_batch(pool: &SqlitePool, posts: Vec<Post>) -> anyhow::Result<Vec<PostWithTags>> {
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

async fn attach_tags_batch_for_list(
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

fn escape_like_pattern(input: &str) -> String {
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

fn push_post_filters(
    qb: &mut QueryBuilder<'_, Sqlite>,
    filter: &PostFilter,
    published_before: Option<&str>,
) {
    let mut has_where = false;
    let mut add_cond = |qb: &mut QueryBuilder<'_, Sqlite>| {
        if has_where {
            qb.push(" AND ");
        } else {
            qb.push(" WHERE ");
            has_where = true;
        }
    };

    if let Some(status) = filter.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        add_cond(qb);
        qb.push("p.status = ").push_bind(status.to_string());
    }

    if let Some(kind) = filter.kind.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        add_cond(qb);
        qb.push("p.kind = ").push_bind(kind.to_string());
    }

    if let Some(cutoff) = published_before {
        add_cond(qb);
        qb.push("(p.published_at IS NULL OR p.published_at <= ")
            .push_bind(cutoff.to_string())
            .push(")");
    }

    if let Some(tag) = filter.tag.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        add_cond(qb);
        qb.push(
            "EXISTS (SELECT 1 FROM post_tags pt JOIN tags t ON t.id = pt.tag_id \
             WHERE pt.post_id = p.id AND (t.slug = ",
        )
        .push_bind(tag.to_string())
        .push(" OR LOWER(t.name) = LOWER(")
        .push_bind(tag.to_string())
        .push(")))");
    }

    if let Some(q) = filter.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let pattern = escape_like_pattern(q);
        add_cond(qb);
        qb.push("(p.title LIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\' OR p.summary LIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\' OR p.slug LIKE ")
            .push_bind(pattern)
            .push(" ESCAPE '\\')");
    }
}

async fn list_posts_inner(
    pool: &SqlitePool,
    filter: &PostFilter,
    published_before: Option<&str>,
) -> anyhow::Result<(Vec<PostWithTags>, i64)> {
    let page = filter.page.max(1);
    let per_page = filter.per_page.clamp(1, 100);

    let mut count_qb: QueryBuilder<'_, Sqlite> =
        QueryBuilder::new("SELECT COUNT(*) as cnt FROM posts p");
    push_post_filters(&mut count_qb, filter, published_before);
    let total: i64 = count_qb.build().fetch_one(pool).await?.try_get("cnt")?;

    let total_pages = (total.saturating_add(per_page - 1) / per_page).max(1);
    let effective_page = page.clamp(1, total_pages);
    let offset = (effective_page - 1) * per_page;

    let mut data_qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
        "SELECT p.id, p.slug, p.title, p.summary, p.source_typ, p.rendered_html, \
                p.toc_json, p.status, p.kind, p.pinned, p.allow_pdf, p.allow_source, \
                p.plain_text, p.template_version, p.content_hash, \
                p.published_at, p.created_at, p.updated_at \
         FROM posts p",
    );
    push_post_filters(&mut data_qb, filter, published_before);
    data_qb
        .push(" ORDER BY p.pinned DESC, COALESCE(p.published_at, p.created_at) DESC, p.id DESC LIMIT ")
        .push_bind(per_page)
        .push(" OFFSET ")
        .push_bind(offset);

    let posts: Vec<Post> = data_qb.build_query_as::<Post>().fetch_all(pool).await?;
    let items = attach_tags_batch(pool, posts).await?;
    Ok((items, total))
}

async fn list_post_summaries_inner(
    pool: &SqlitePool,
    filter: &PostFilter,
    published_before: Option<&str>,
) -> anyhow::Result<(Vec<PostListItemWithTags>, i64)> {
    let page = filter.page.max(1);
    let per_page = filter.per_page.clamp(1, 100);

    let mut count_qb: QueryBuilder<'_, Sqlite> =
        QueryBuilder::new("SELECT COUNT(*) as cnt FROM posts p");
    push_post_filters(&mut count_qb, filter, published_before);
    let total: i64 = count_qb.build().fetch_one(pool).await?.try_get("cnt")?;

    let total_pages = (total.saturating_add(per_page - 1) / per_page).max(1);
    let effective_page = page.clamp(1, total_pages);
    let offset = (effective_page - 1) * per_page;

    let mut data_qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
        "SELECT p.id, p.slug, p.title, p.summary, p.status, p.kind, p.pinned, \
                p.allow_pdf, p.allow_source, p.template_version, p.content_hash, \
                p.published_at, p.created_at, p.updated_at \
         FROM posts p",
    );
    push_post_filters(&mut data_qb, filter, published_before);
    data_qb
        .push(" ORDER BY p.pinned DESC, COALESCE(p.published_at, p.created_at) DESC, p.id DESC LIMIT ")
        .push_bind(per_page)
        .push(" OFFSET ")
        .push_bind(offset);

    let posts: Vec<PostListItem> = data_qb
        .build_query_as::<PostListItem>()
        .fetch_all(pool)
        .await?;
    let items = attach_tags_batch_for_list(pool, posts).await?;
    Ok((items, total))
}

pub async fn list_posts(
    pool: &SqlitePool,
    filter: &PostFilter,
) -> anyhow::Result<(Vec<PostWithTags>, i64)> {
    list_posts_inner(pool, filter, None).await
}

pub async fn list_post_summaries(
    pool: &SqlitePool,
    filter: &PostFilter,
) -> anyhow::Result<(Vec<PostListItemWithTags>, i64)> {
    list_post_summaries_inner(pool, filter, None).await
}

pub async fn list_published_posts(
    pool: &SqlitePool,
    page: i64,
    per_page: i64,
    tag_slug: Option<&str>,
) -> anyhow::Result<(Vec<PostWithTags>, i64)> {
    let now = now_rfc3339();
    let filter = PostFilter {
        status: Some("published".to_string()),
        kind: Some("post".to_string()),
        tag: tag_slug.map(|s| s.to_string()),
        q: None,
        page,
        per_page,
    };
    list_posts_inner(pool, &filter, Some(&now)).await
}

pub async fn list_published_post_summaries(
    pool: &SqlitePool,
    page: i64,
    per_page: i64,
    tag_slug: Option<&str>,
) -> anyhow::Result<(Vec<PostListItemWithTags>, i64)> {
    let now = now_rfc3339();
    let filter = PostFilter {
        status: Some("published".to_string()),
        kind: Some("post".to_string()),
        tag: tag_slug.map(|s| s.to_string()),
        q: None,
        page,
        per_page,
    };
    list_post_summaries_inner(pool, &filter, Some(&now)).await
}

pub async fn list_archive_posts(pool: &SqlitePool) -> anyhow::Result<Vec<ArchivePostRow>> {
    let now = now_rfc3339();
    let posts = sqlx::query_as::<_, ArchivePostRow>(
        "SELECT id, slug, title, published_at, created_at, updated_at \
         FROM posts \
         WHERE kind = 'post' \
           AND status = 'published' \
           AND (published_at IS NULL OR published_at <= ?) \
         ORDER BY COALESCE(published_at, created_at) DESC, id DESC",
    )
    .bind(&now)
    .fetch_all(pool)
    .await?;
    Ok(posts)
}

pub async fn list_published_pages(pool: &SqlitePool) -> anyhow::Result<Vec<NavPage>> {
    let now = now_rfc3339();
    let pages = sqlx::query_as::<_, NavPage>(
        "SELECT slug, title \
         FROM posts \
         WHERE kind = 'page' \
           AND status = 'published' \
           AND (published_at IS NULL OR published_at <= ?) \
         ORDER BY pinned DESC, id ASC",
    )
    .bind(&now)
    .fetch_all(pool)
    .await?;
    Ok(pages)
}

pub async fn get_next_scheduled_page_publish_at(
    pool: &SqlitePool,
) -> anyhow::Result<Option<String>> {
    let now = now_rfc3339();
    let row = sqlx::query(
        "SELECT MIN(published_at) AS next_at \
         FROM posts \
         WHERE kind = 'page' \
           AND status = 'published' \
           AND published_at IS NOT NULL \
           AND published_at > ?",
    )
    .bind(&now)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|r| r.try_get::<Option<String>, _>("next_at").ok().flatten()))
}

pub async fn list_all_published_pages_for_sitemap(
    pool: &SqlitePool,
) -> anyhow::Result<Vec<ArchivePostRow>> {
    let now = now_rfc3339();
    let pages = sqlx::query_as::<_, ArchivePostRow>(
        "SELECT id, slug, title, published_at, created_at, updated_at \
         FROM posts \
         WHERE kind = 'page' \
           AND status = 'published' \
           AND (published_at IS NULL OR published_at <= ?) \
         ORDER BY id ASC",
    )
    .bind(&now)
    .fetch_all(pool)
    .await?;
    Ok(pages)
}

pub async fn get_adjacent_published_posts(
    pool: &SqlitePool,
    post_id: i64,
    sort_ts: &str,
) -> anyhow::Result<(Option<AdjacentPost>, Option<AdjacentPost>)> {
    let now = now_rfc3339();
    let prev_older = sqlx::query_as::<_, AdjacentPost>(
        "SELECT slug, title \
         FROM posts \
         WHERE kind = 'post' \
           AND status = 'published' \
           AND (published_at IS NULL OR published_at <= ?) \
           AND (COALESCE(published_at, created_at) < ? \
                OR (COALESCE(published_at, created_at) = ? AND id < ?)) \
         ORDER BY COALESCE(published_at, created_at) DESC, id DESC \
         LIMIT 1",
    )
    .bind(&now)
    .bind(sort_ts)
    .bind(sort_ts)
    .bind(post_id)
    .fetch_optional(pool)
    .await?;

    let next_newer = sqlx::query_as::<_, AdjacentPost>(
        "SELECT slug, title \
         FROM posts \
         WHERE kind = 'post' \
           AND status = 'published' \
           AND (published_at IS NULL OR published_at <= ?) \
           AND (COALESCE(published_at, created_at) > ? \
                OR (COALESCE(published_at, created_at) = ? AND id > ?)) \
         ORDER BY COALESCE(published_at, created_at) ASC, id ASC \
         LIMIT 1",
    )
    .bind(&now)
    .bind(sort_ts)
    .bind(sort_ts)
    .bind(post_id)
    .fetch_optional(pool)
    .await?;

    Ok((prev_older, next_newer))
}

pub async fn list_all_published_for_archive(pool: &SqlitePool) -> anyhow::Result<Vec<Post>> {
    let now = now_rfc3339();
    let posts = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                kind, pinned, allow_pdf, allow_source, plain_text, template_version, \
                content_hash, published_at, created_at, updated_at \
         FROM posts \
         WHERE kind = 'post' \
           AND status = 'published' \
           AND (published_at IS NULL OR published_at <= ?) \
         ORDER BY COALESCE(published_at, created_at) DESC, id DESC",
    )
    .bind(&now)
    .fetch_all(pool)
    .await?;
    Ok(posts)
}

pub async fn list_recent_published(pool: &SqlitePool, limit: i64) -> anyhow::Result<Vec<PostWithTags>> {
    let now = now_rfc3339();
    let limit = limit.clamp(1, 100);
    let posts = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                kind, pinned, allow_pdf, allow_source, plain_text, template_version, \
                content_hash, published_at, created_at, updated_at \
         FROM posts \
         WHERE kind = 'post' \
           AND status = 'published' \
           AND (published_at IS NULL OR published_at <= ?) \
         ORDER BY COALESCE(published_at, created_at) DESC, id DESC \
         LIMIT ?",
    )
    .bind(&now)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    attach_tags_batch(pool, posts).await
}

pub async fn list_all_published_full(pool: &SqlitePool) -> anyhow::Result<Vec<Post>> {
    // Recompile ALL published posts AND standalone pages (including scheduled ones).
    let posts = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                kind, pinned, allow_pdf, allow_source, plain_text, template_version, \
                content_hash, published_at, created_at, updated_at \
         FROM posts \
         WHERE status = 'published' \
         ORDER BY COALESCE(published_at, created_at) DESC, id DESC",
    )
    .fetch_all(pool)
    .await?;
    Ok(posts)
}

pub async fn list_all_posts_with_tags(pool: &SqlitePool) -> anyhow::Result<Vec<PostWithTags>> {
    let posts = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                kind, pinned, allow_pdf, allow_source, plain_text, template_version, \
                content_hash, published_at, created_at, updated_at \
         FROM posts \
         ORDER BY id ASC",
    )
    .fetch_all(pool)
    .await?;
    attach_tags_batch(pool, posts).await
}

pub async fn count_posts(pool: &SqlitePool) -> anyhow::Result<i64> {
    let row = sqlx::query("SELECT COUNT(*) as cnt FROM posts")
        .fetch_one(pool)
        .await?;
    Ok(row.try_get("cnt")?)
}

pub async fn get_post_by_id(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<PostWithTags>> {
    let post = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                kind, pinned, allow_pdf, allow_source, plain_text, template_version, \
                content_hash, published_at, created_at, updated_at \
         FROM posts WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;

    match post {
        Some(p) => {
            let tags = get_tags_for_post(pool, p.id).await?;
            Ok(Some(PostWithTags { post: p, tags }))
        }
        None => Ok(None),
    }
}

pub async fn get_post_by_slug(pool: &SqlitePool, slug: &str) -> anyhow::Result<Option<PostWithTags>> {
    let post = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                kind, pinned, allow_pdf, allow_source, plain_text, template_version, \
                content_hash, published_at, created_at, updated_at \
         FROM posts WHERE slug = ?",
    )
    .bind(slug)
    .fetch_optional(pool)
    .await?;

    match post {
        Some(p) => {
            let tags = get_tags_for_post(pool, p.id).await?;
            Ok(Some(PostWithTags { post: p, tags }))
        }
        None => Ok(None),
    }
}

pub async fn get_published_post_by_slug(
    pool: &SqlitePool,
    slug: &str,
) -> anyhow::Result<Option<PostWithTags>> {
    let now = now_rfc3339();
    let post = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                kind, pinned, allow_pdf, allow_source, plain_text, template_version, \
                content_hash, published_at, created_at, updated_at \
         FROM posts \
         WHERE slug = ? \
           AND kind = 'post' \
           AND status = 'published' \
           AND (published_at IS NULL OR published_at <= ?)",
    )
    .bind(slug)
    .bind(&now)
    .fetch_optional(pool)
    .await?;

    match post {
        Some(p) => {
            let tags = get_tags_for_post(pool, p.id).await?;
            Ok(Some(PostWithTags { post: p, tags }))
        }
        None => Ok(None),
    }
}

pub async fn get_published_page_by_slug(
    pool: &SqlitePool,
    slug: &str,
) -> anyhow::Result<Option<PostWithTags>> {
    let now = now_rfc3339();
    let post = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                kind, pinned, allow_pdf, allow_source, plain_text, template_version, \
                content_hash, published_at, created_at, updated_at \
         FROM posts \
         WHERE slug = ? \
           AND kind = 'page' \
           AND status = 'published' \
           AND (published_at IS NULL OR published_at <= ?)",
    )
    .bind(slug)
    .bind(&now)
    .fetch_optional(pool)
    .await?;

    match post {
        Some(p) => {
            let tags = get_tags_for_post(pool, p.id).await?;
            Ok(Some(PostWithTags { post: p, tags }))
        }
        None => Ok(None),
    }
}

async fn upsert_fts_tx(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    post_id: i64,
    title: &str,
    summary: &str,
    plain_text: &str,
) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM posts_fts WHERE post_id = ?")
        .bind(post_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "INSERT INTO posts_fts (post_id, title, summary, plain_text) VALUES (?, ?, ?, ?)",
    )
    .bind(post_id)
    .bind(title)
    .bind(summary)
    .bind(plain_text)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn delete_fts_tx(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    post_id: i64,
) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM posts_fts WHERE post_id = ?")
        .bind(post_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub async fn create_post(pool: &SqlitePool, input: &NewPost) -> anyhow::Result<PostWithTags> {
    let now = now_rfc3339();
    let published_at = if input.status == "published" {
        input.published_at.clone().or_else(|| Some(now.clone()))
    } else {
        input.published_at.clone()
    };

    let mut tx = begin_immediate(pool).await?;

    let result = sqlx::query(
        "INSERT INTO posts (slug, title, summary, source_typ, rendered_html, toc_json, \
                            status, kind, pinned, allow_pdf, allow_source, plain_text, \
                            template_version, content_hash, published_at, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&input.slug)
    .bind(&input.title)
    .bind(&input.summary)
    .bind(&input.source_typ)
    .bind(&input.rendered_html)
    .bind(&input.toc_json)
    .bind(&input.status)
    .bind(&input.kind)
    .bind(if input.pinned { 1_i64 } else { 0_i64 })
    .bind(if input.allow_pdf { 1_i64 } else { 0_i64 })
    .bind(if input.allow_source { 1_i64 } else { 0_i64 })
    .bind(&input.plain_text)
    .bind(input.template_version)
    .bind(&input.content_hash)
    .bind(&published_at)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let post_id = result.last_insert_rowid();
    upsert_fts_tx(&mut tx, post_id, &input.title, &input.summary, &input.plain_text).await?;
    let tags = set_post_tags_tx(&mut tx, post_id, &input.tags).await?;
    let post = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                kind, pinned, allow_pdf, allow_source, plain_text, template_version, \
                content_hash, published_at, created_at, updated_at \
         FROM posts WHERE id = ?",
    )
    .bind(post_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(PostWithTags { post, tags })
}

pub async fn update_post(
    pool: &SqlitePool,
    id: i64,
    input: &UpdatePost,
) -> anyhow::Result<Option<PostWithTags>> {
    let mut tx = begin_immediate(pool).await?;

    let existing = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                kind, pinned, allow_pdf, allow_source, plain_text, template_version, \
                content_hash, published_at, created_at, updated_at \
         FROM posts WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(existing) = existing else {
        tx.rollback().await?;
        return Ok(None);
    };

    let now = now_rfc3339();

    if existing.source_typ != input.source_typ
        || existing.title != input.title
        || existing.summary != input.summary
    {
        sqlx::query(
            "INSERT INTO post_revisions (post_id, title, slug, summary, source_typ, status, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(existing.id)
        .bind(&existing.title)
        .bind(&existing.slug)
        .bind(&existing.summary)
        .bind(&existing.source_typ)
        .bind(&existing.status)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "DELETE FROM post_revisions \
             WHERE post_id = ? \
               AND id NOT IN ( \
                   SELECT id FROM post_revisions \
                   WHERE post_id = ? \
                   ORDER BY id DESC \
                   LIMIT 30 \
               )",
        )
        .bind(existing.id)
        .bind(existing.id)
        .execute(&mut *tx)
        .await?;
    }

    let published_at = if input.status == "published" {
        input
            .published_at
            .clone()
            .or(existing.published_at)
            .or_else(|| Some(now.clone()))
    } else {
        input.published_at.clone().or(existing.published_at)
    };

    sqlx::query(
        "UPDATE posts \
         SET slug = ?, title = ?, summary = ?, source_typ = ?, rendered_html = ?, \
             toc_json = ?, status = ?, kind = ?, pinned = ?, allow_pdf = ?, \
             allow_source = ?, plain_text = ?, template_version = ?, \
             content_hash = ?, published_at = ?, updated_at = ? \
         WHERE id = ?",
    )
    .bind(&input.slug)
    .bind(&input.title)
    .bind(&input.summary)
    .bind(&input.source_typ)
    .bind(&input.rendered_html)
    .bind(&input.toc_json)
    .bind(&input.status)
    .bind(&input.kind)
    .bind(if input.pinned { 1_i64 } else { 0_i64 })
    .bind(if input.allow_pdf { 1_i64 } else { 0_i64 })
    .bind(if input.allow_source { 1_i64 } else { 0_i64 })
    .bind(&input.plain_text)
    .bind(input.template_version)
    .bind(&input.content_hash)
    .bind(&published_at)
    .bind(&now)
    .bind(id)
    .execute(&mut *tx)
    .await?;

    upsert_fts_tx(&mut tx, id, &input.title, &input.summary, &input.plain_text).await?;
    let tags = set_post_tags_tx(&mut tx, id, &input.tags).await?;
    let post = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                kind, pinned, allow_pdf, allow_source, plain_text, template_version, \
                content_hash, published_at, created_at, updated_at \
         FROM posts WHERE id = ?",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(Some(PostWithTags { post, tags }))
}

pub async fn update_post_compiled(
    pool: &SqlitePool,
    id: i64,
    rendered_html: &str,
    toc_json: &str,
    plain_text: &str,
    template_version: i64,
    content_hash: &str,
) -> anyhow::Result<()> {
    let mut tx = begin_immediate(pool).await?;
    sqlx::query(
        "UPDATE posts \
         SET rendered_html = ?, toc_json = ?, plain_text = ?, template_version = ?, content_hash = ? \
         WHERE id = ?",
    )
    .bind(rendered_html)
    .bind(toc_json)
    .bind(plain_text)
    .bind(template_version)
    .bind(content_hash)
    .bind(id)
    .execute(&mut *tx)
    .await?;

    if let Some(row) = sqlx::query("SELECT title, summary FROM posts WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
    {
        let title: String = row.try_get("title")?;
        let summary: String = row.try_get("summary")?;
        upsert_fts_tx(&mut tx, id, &title, &summary, plain_text).await?;
    }

    tx.commit().await?;
    Ok(())
}

pub async fn delete_post(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<Post>> {
    let mut tx = begin_immediate(pool).await?;

    let existing = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                kind, pinned, allow_pdf, allow_source, plain_text, template_version, \
                content_hash, published_at, created_at, updated_at \
         FROM posts WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;

    if existing.is_some() {
        delete_fts_tx(&mut tx, id).await?;

        sqlx::query("DELETE FROM posts WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;

        // Remove orphaned tags left behind after post deletion.
        sqlx::query("DELETE FROM tags WHERE id NOT IN (SELECT DISTINCT tag_id FROM post_tags)")
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }

    Ok(existing)
}

pub async fn backfill_search_index(
    pool: &SqlitePool,
    extract_plain_text: fn(&str) -> String,
) -> anyhow::Result<usize> {
    let rows = sqlx::query(
        "SELECT p.id, p.title, p.summary, p.rendered_html, p.plain_text \
         FROM posts p \
         WHERE NOT EXISTS (SELECT 1 FROM posts_fts f WHERE f.post_id = p.id) \
            OR (p.plain_text = '' AND p.rendered_html != '')",
    )
    .fetch_all(pool)
    .await?;

    if rows.is_empty() {
        return Ok(0);
    }

    let mut tx = begin_immediate(pool).await?;
    let mut updated = 0usize;
    for row in rows {
        let id: i64 = row.try_get("id")?;
        let title: String = row.try_get("title")?;
        let summary: String = row.try_get("summary")?;
        let rendered_html: String = row.try_get("rendered_html")?;
        let existing_plain: String = row.try_get("plain_text")?;

        let plain_text = if existing_plain.is_empty() && !rendered_html.is_empty() {
            let extracted = extract_plain_text(&rendered_html);
            sqlx::query("UPDATE posts SET plain_text = ? WHERE id = ?")
                .bind(&extracted)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            extracted
        } else {
            existing_plain
        };

        upsert_fts_tx(&mut tx, id, &title, &summary, &plain_text).await?;
        updated += 1;
    }

    tx.commit().await?;
    Ok(updated)
}

fn escape_html_char(out: &mut String, ch: char) {
    match ch {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        '\'' => out.push_str("&#x27;"),
        _ => out.push(ch),
    }
}

fn push_escaped_chars(out: &mut String, chars: &[char]) {
    for &ch in chars {
        escape_html_char(out, ch);
    }
}

fn normalize_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn lower_with_orig_indices(chars: &[char]) -> Vec<(char, usize)> {
    let mut lowered = Vec::with_capacity(chars.len());
    for (idx, &ch) in chars.iter().enumerate() {
        for lc in ch.to_lowercase() {
            lowered.push((lc, idx));
        }
    }
    lowered
}

fn find_first_match(chars: &[char], needle_lower: &[char]) -> Option<(usize, usize)> {
    if needle_lower.is_empty() || chars.is_empty() {
        return None;
    }
    let lowered = lower_with_orig_indices(chars);
    let n = needle_lower.len();
    if lowered.len() < n {
        return None;
    }
    for i in 0..=(lowered.len() - n) {
        if (0..n).all(|k| lowered[i + k].0 == needle_lower[k]) {
            let orig_start = lowered[i].1;
            let orig_end = lowered[i + n - 1].1 + 1;
            return Some((orig_start, orig_end));
        }
    }
    None
}

fn highlight_escaped(chars: &[char], needle_lower: &[char]) -> String {
    if needle_lower.is_empty() || chars.is_empty() {
        let mut out = String::with_capacity(chars.len());
        push_escaped_chars(&mut out, chars);
        return out;
    }

    let lowered = lower_with_orig_indices(chars);
    let n = needle_lower.len();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i + n <= lowered.len() {
        if (0..n).all(|k| lowered[i + k].0 == needle_lower[k]) {
            let orig_start = lowered[i].1;
            let orig_end = lowered[i + n - 1].1 + 1;
            spans.push((orig_start, orig_end));
            i += n;
            while i < lowered.len() && lowered[i].1 < orig_end {
                i += 1;
            }
        } else {
            i += 1;
        }
    }

    let mut out = String::with_capacity(chars.len() + spans.len() * 13);
    let mut cursor = 0usize;
    for (start, end) in spans {
        if start < cursor {
            continue;
        }
        if start > cursor {
            push_escaped_chars(&mut out, &chars[cursor..start]);
        }
        out.push_str("<mark>");
        push_escaped_chars(&mut out, &chars[start..end]);
        out.push_str("</mark>");
        cursor = end;
    }
    if cursor < chars.len() {
        push_escaped_chars(&mut out, &chars[cursor..]);
    }
    out
}

fn build_search_snippet(plain_text: &str, summary: &str, query: &str) -> String {
    let needle_lower: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
    let plain_norm = normalize_whitespace(plain_text);
    let summary_norm = normalize_whitespace(summary);

    let plain_chars: Vec<char> = plain_norm.chars().collect();
    let summary_chars: Vec<char> = summary_norm.chars().collect();

    let (source_chars, first_match) =
        if let Some(m) = find_first_match(&plain_chars, &needle_lower) {
            (&plain_chars, Some(m))
        } else if let Some(m) = find_first_match(&summary_chars, &needle_lower) {
            (&summary_chars, Some(m))
        } else if !summary_chars.is_empty() {
            (&summary_chars, None)
        } else {
            (&plain_chars, None)
        };

    if source_chars.is_empty() {
        return String::new();
    }

    const WINDOW_BEFORE: usize = 45;
    const WINDOW_MAX: usize = 160;

    let (win_start, win_end) = match first_match {
        Some((m_start, m_end)) => {
            let start = m_start.saturating_sub(WINDOW_BEFORE);
            let end = (start + WINDOW_MAX).max(m_end).min(source_chars.len());
            (start, end)
        }
        None => (0, WINDOW_MAX.min(source_chars.len())),
    };

    let mut out = String::new();
    if win_start > 0 {
        out.push('…');
    }
    out.push_str(&highlight_escaped(&source_chars[win_start..win_end], &needle_lower));
    if win_end < source_chars.len() {
        out.push('…');
    }
    out
}

#[derive(sqlx::FromRow)]
struct RawSearchRow {
    id: i64,
    slug: String,
    title: String,
    summary: String,
    kind: String,
    published_at: Option<String>,
    created_at: String,
    plain_text: String,
}

pub async fn search_published_posts(
    pool: &SqlitePool,
    raw_query: &str,
    limit: i64,
) -> anyhow::Result<Vec<SearchResultRow>> {
    let cleaned = raw_query.replace('\0', "");
    let query = cleaned.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let limit = limit.clamp(1, 50);
    let now = now_rfc3339();

    let rows: Vec<RawSearchRow> = if query.chars().count() >= 3 {
        let fts_query = format!("\"{}\"", query.replace('"', "\"\""));
        sqlx::query_as::<_, RawSearchRow>(
            "SELECT p.id, p.slug, p.title, p.summary, p.kind, p.published_at, p.created_at, p.plain_text \
             FROM posts_fts \
             JOIN posts p ON p.id = posts_fts.post_id \
             WHERE posts_fts MATCH ? \
               AND p.status = 'published' \
               AND (p.published_at IS NULL OR p.published_at <= ?) \
             ORDER BY bm25(posts_fts, 0.0, 10.0, 4.0, 1.0) ASC, \
                      COALESCE(p.published_at, p.created_at) DESC, \
                      p.id DESC \
             LIMIT ?",
        )
        .bind(&fts_query)
        .bind(&now)
        .bind(limit)
        .fetch_all(pool)
        .await?
    } else {
        let pattern = escape_like_pattern(query);
        sqlx::query_as::<_, RawSearchRow>(
            "SELECT id, slug, title, summary, kind, published_at, created_at, plain_text \
             FROM posts \
             WHERE status = 'published' \
               AND (published_at IS NULL OR published_at <= ?) \
               AND (title LIKE ? ESCAPE '\\' \
                    OR summary LIKE ? ESCAPE '\\' \
                    OR plain_text LIKE ? ESCAPE '\\') \
             ORDER BY CASE \
                          WHEN title LIKE ? ESCAPE '\\' THEN 0 \
                          WHEN summary LIKE ? ESCAPE '\\' THEN 1 \
                          ELSE 2 \
                      END ASC, \
                      COALESCE(published_at, created_at) DESC, \
                      id DESC \
             LIMIT ?",
        )
        .bind(&now)
        .bind(&pattern)
        .bind(&pattern)
        .bind(&pattern)
        .bind(&pattern)
        .bind(&pattern)
        .bind(limit)
        .fetch_all(pool)
        .await?
    };

    Ok(rows
        .into_iter()
        .map(|row| {
            let snippet_html = build_search_snippet(&row.plain_text, &row.summary, query);
            SearchResultRow {
                id: row.id,
                slug: row.slug,
                title: row.title,
                summary: row.summary,
                kind: row.kind,
                published_at: row.published_at,
                created_at: row.created_at,
                snippet_html,
            }
        })
        .collect())
}

pub async fn list_post_revisions(
    pool: &SqlitePool,
    post_id: i64,
    limit: i64,
) -> anyhow::Result<Vec<PostRevisionSummary>> {
    let limit = limit.clamp(1, 100);
    let rows = sqlx::query_as::<_, PostRevisionSummary>(
        "SELECT id, post_id, title, slug, status, created_at, LENGTH(source_typ) as source_len \
         FROM post_revisions \
         WHERE post_id = ? \
         ORDER BY id DESC \
         LIMIT ?",
    )
    .bind(post_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn get_post_revision(
    pool: &SqlitePool,
    post_id: i64,
    rev_id: i64,
) -> anyhow::Result<Option<PostRevision>> {
    let row = sqlx::query_as::<_, PostRevision>(
        "SELECT id, post_id, title, slug, summary, source_typ, status, created_at \
         FROM post_revisions \
         WHERE id = ? AND post_id = ?",
    )
    .bind(rev_id)
    .bind(post_id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn create_preview_token(
    pool: &SqlitePool,
    post_id: i64,
    token: &str,
    expires_at: &str,
) -> anyhow::Result<PreviewToken> {
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO preview_tokens (token, post_id, expires_at, created_at) \
         VALUES (?, ?, ?, ?)",
    )
    .bind(token)
    .bind(post_id)
    .bind(expires_at)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(PreviewToken {
        token: token.to_string(),
        post_id,
        expires_at: expires_at.to_string(),
        created_at: now,
    })
}

pub async fn get_valid_preview_token(
    pool: &SqlitePool,
    token: &str,
) -> anyhow::Result<Option<PreviewToken>> {
    let now = now_rfc3339();
    let row = sqlx::query_as::<_, PreviewToken>(
        "SELECT token, post_id, expires_at, created_at \
         FROM preview_tokens \
         WHERE token = ? AND expires_at > ?",
    )
    .bind(token)
    .bind(&now)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn list_valid_preview_tokens_for_post(
    pool: &SqlitePool,
    post_id: i64,
) -> anyhow::Result<Vec<PreviewToken>> {
    let now = now_rfc3339();
    let rows = sqlx::query_as::<_, PreviewToken>(
        "SELECT token, post_id, expires_at, created_at \
         FROM preview_tokens \
         WHERE post_id = ? AND expires_at > ? \
         ORDER BY created_at DESC",
    )
    .bind(post_id)
    .bind(&now)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn delete_preview_tokens_for_post(
    pool: &SqlitePool,
    post_id: i64,
) -> anyhow::Result<u64> {
    let res = sqlx::query("DELETE FROM preview_tokens WHERE post_id = ?")
        .bind(post_id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
}

pub async fn purge_expired_preview_tokens(pool: &SqlitePool) -> anyhow::Result<u64> {
    let now = now_rfc3339();
    let res = sqlx::query("DELETE FROM preview_tokens WHERE expires_at <= ?")
        .bind(&now)
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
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

async fn set_post_tags_tx(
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

pub async fn get_active_template(pool: &SqlitePool) -> anyhow::Result<Option<Template>> {
    let tpl = sqlx::query_as::<_, Template>(
        "SELECT version, typst_code, custom_css, note, is_active, created_at \
         FROM templates \
         WHERE is_active = 1 \
         ORDER BY version DESC \
         LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(tpl)
}

pub async fn get_template_by_version(
    pool: &SqlitePool,
    version: i64,
) -> anyhow::Result<Option<Template>> {
    let tpl = sqlx::query_as::<_, Template>(
        "SELECT version, typst_code, custom_css, note, is_active, created_at \
         FROM templates \
         WHERE version = ?",
    )
    .bind(version)
    .fetch_optional(pool)
    .await?;
    Ok(tpl)
}

pub async fn list_template_summaries(
    pool: &SqlitePool,
    limit: i64,
) -> anyhow::Result<Vec<TemplateSummary>> {
    let limit = limit.clamp(1, 200);
    let list = sqlx::query_as::<_, TemplateSummary>(
        "SELECT version, note, is_active, created_at \
         FROM templates \
         ORDER BY version DESC \
         LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(list)
}

pub async fn list_all_templates(pool: &SqlitePool) -> anyhow::Result<Vec<Template>> {
    let list = sqlx::query_as::<_, Template>(
        "SELECT version, typst_code, custom_css, note, is_active, created_at \
         FROM templates \
         ORDER BY version ASC",
    )
    .fetch_all(pool)
    .await?;
    Ok(list)
}

pub async fn create_template_version(
    pool: &SqlitePool,
    typst_code: &str,
    custom_css: &str,
    note: &str,
) -> anyhow::Result<Template> {
    let now = now_rfc3339();
    let mut tx = begin_immediate(pool).await?;

    sqlx::query("UPDATE templates SET is_active = 0 WHERE is_active = 1")
        .execute(&mut *tx)
        .await?;

    let result = sqlx::query(
        "INSERT INTO templates (typst_code, custom_css, note, is_active, created_at) \
         VALUES (?, ?, ?, 1, ?)",
    )
    .bind(typst_code)
    .bind(custom_css)
    .bind(note)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let version = result.last_insert_rowid();
    let tpl = sqlx::query_as::<_, Template>(
        "SELECT version, typst_code, custom_css, note, is_active, created_at \
         FROM templates WHERE version = ?",
    )
    .bind(version)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(tpl)
}

pub async fn ensure_default_template(
    pool: &SqlitePool,
    typst_code: &str,
    custom_css: &str,
) -> anyhow::Result<Template> {
    if let Some(active) = get_active_template(pool).await? {
        return Ok(active);
    }
    create_template_version(pool, typst_code, custom_css, "Initial default template").await
}

pub async fn get_setting(pool: &SqlitePool, key: &str) -> anyhow::Result<Option<String>> {
    let row = sqlx::query("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|r| r.get::<String, _>("value")))
}

pub async fn set_setting(pool: &SqlitePool, key: &str, value: &str) -> anyhow::Result<()> {
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(value)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn get_site_settings(pool: &SqlitePool) -> anyhow::Result<SiteSettings> {
    let defaults = SiteSettings::default();
    let rows = sqlx::query("SELECT key, value FROM settings")
        .fetch_all(pool)
        .await?;
    let mut map: HashMap<String, String> = HashMap::new();
    for row in rows {
        map.insert(row.try_get("key")?, row.try_get("value")?);
    }

    Ok(SiteSettings {
        site_title: map.remove("site_title").unwrap_or(defaults.site_title),
        site_subtitle: map.remove("site_subtitle").unwrap_or(defaults.site_subtitle),
        site_url: map.remove("site_url").unwrap_or(defaults.site_url),
        author_name: map.remove("author_name").unwrap_or(defaults.author_name),
        pdf_allowed_image_hosts: map
            .remove("pdf_allowed_image_hosts")
            .unwrap_or(defaults.pdf_allowed_image_hosts),
        uploader_config: map
            .remove("uploader_config")
            .unwrap_or(defaults.uploader_config),
        giscus_repo: map.remove("giscus_repo").unwrap_or(defaults.giscus_repo),
        giscus_repo_id: map
            .remove("giscus_repo_id")
            .unwrap_or(defaults.giscus_repo_id),
        giscus_category: map
            .remove("giscus_category")
            .unwrap_or(defaults.giscus_category),
        giscus_category_id: map
            .remove("giscus_category_id")
            .unwrap_or(defaults.giscus_category_id),
    })
}

async fn set_setting_tx(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    key: &str,
    value: &str,
    now: &str,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(value)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn save_site_settings(pool: &SqlitePool, settings: &SiteSettings) -> anyhow::Result<()> {
    let now = now_rfc3339();
    let mut tx = begin_immediate(pool).await?;
    set_setting_tx(&mut tx, "site_title", &settings.site_title, &now).await?;
    set_setting_tx(&mut tx, "site_subtitle", &settings.site_subtitle, &now).await?;
    set_setting_tx(&mut tx, "site_url", &settings.site_url, &now).await?;
    set_setting_tx(&mut tx, "author_name", &settings.author_name, &now).await?;
    set_setting_tx(
        &mut tx,
        "pdf_allowed_image_hosts",
        &settings.pdf_allowed_image_hosts,
        &now,
    )
    .await?;
    set_setting_tx(&mut tx, "uploader_config", &settings.uploader_config, &now).await?;
    set_setting_tx(&mut tx, "giscus_repo", &settings.giscus_repo, &now).await?;
    set_setting_tx(&mut tx, "giscus_repo_id", &settings.giscus_repo_id, &now).await?;
    set_setting_tx(&mut tx, "giscus_category", &settings.giscus_category, &now).await?;
    set_setting_tx(
        &mut tx,
        "giscus_category_id",
        &settings.giscus_category_id,
        &now,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn ensure_default_settings(
    pool: &SqlitePool,
    defaults: &SiteSettings,
) -> anyhow::Result<()> {
    let pairs = [
        ("site_title", defaults.site_title.as_str()),
        ("site_subtitle", defaults.site_subtitle.as_str()),
        ("site_url", defaults.site_url.as_str()),
        ("author_name", defaults.author_name.as_str()),
        (
            "pdf_allowed_image_hosts",
            defaults.pdf_allowed_image_hosts.as_str(),
        ),
        ("uploader_config", defaults.uploader_config.as_str()),
        ("giscus_repo", defaults.giscus_repo.as_str()),
        ("giscus_repo_id", defaults.giscus_repo_id.as_str()),
        ("giscus_category", defaults.giscus_category.as_str()),
        ("giscus_category_id", defaults.giscus_category_id.as_str()),
    ];
    let now = now_rfc3339();
    for (k, v) in pairs {
        sqlx::query("INSERT OR IGNORE INTO settings (key, value, updated_at) VALUES (?, ?, ?)")
            .bind(k)
            .bind(v)
            .bind(&now)
            .execute(pool)
            .await?;
    }
    Ok(())
}

pub async fn create_session(
    pool: &SqlitePool,
    token_hash: &str,
    expires_at: &str,
) -> anyhow::Result<Session> {
    let now = now_rfc3339();
    sqlx::query("INSERT INTO sessions (token_hash, expires_at, created_at) VALUES (?, ?, ?)")
        .bind(token_hash)
        .bind(expires_at)
        .bind(&now)
        .execute(pool)
        .await?;
    Ok(Session {
        token_hash: token_hash.to_string(),
        expires_at: expires_at.to_string(),
        created_at: now,
    })
}

pub async fn get_valid_session(
    pool: &SqlitePool,
    token_hash: &str,
) -> anyhow::Result<Option<Session>> {
    let now = now_rfc3339();
    let session = sqlx::query_as::<_, Session>(
        "SELECT token_hash, expires_at, created_at \
         FROM sessions \
         WHERE token_hash = ? AND expires_at > ?",
    )
    .bind(token_hash)
    .bind(&now)
    .fetch_optional(pool)
    .await?;
    Ok(session)
}

pub async fn list_valid_sessions(pool: &SqlitePool) -> anyhow::Result<Vec<Session>> {
    let now = now_rfc3339();
    let sessions = sqlx::query_as::<_, Session>(
        "SELECT token_hash, expires_at, created_at \
         FROM sessions \
         WHERE expires_at > ? \
         ORDER BY created_at DESC",
    )
    .bind(&now)
    .fetch_all(pool)
    .await?;
    Ok(sessions)
}

pub async fn delete_session(pool: &SqlitePool, token_hash: &str) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
        .bind(token_hash)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete_other_sessions(
    pool: &SqlitePool,
    keep_token_hash: &str,
) -> anyhow::Result<u64> {
    let res = sqlx::query("DELETE FROM sessions WHERE token_hash != ?")
        .bind(keep_token_hash)
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
}

pub async fn purge_expired_sessions(pool: &SqlitePool) -> anyhow::Result<u64> {
    let now = now_rfc3339();
    let res = sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
        .bind(&now)
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_pool;

    async fn test_pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("queries_test.db");
        let pool = init_pool(&db_path).await.expect("init_pool");
        (dir, pool)
    }

    fn sample_new_post(
        slug: &str,
        title: &str,
        summary: &str,
        status: &str,
        published_at: Option<&str>,
        tags: &[&str],
    ) -> NewPost {
        NewPost {
            slug: slug.to_string(),
            title: title.to_string(),
            summary: summary.to_string(),
            source_typ: "= Sample\n\nBody.\n".to_string(),
            rendered_html: "<h1>Sample</h1><p>Body.</p>".to_string(),
            toc_json: "[]".to_string(),
            status: status.to_string(),
            kind: "post".to_string(),
            pinned: false,
            allow_pdf: true,
            allow_source: false,
            plain_text: "Sample Body.".to_string(),
            template_version: 1,
            content_hash: "hash-v1".to_string(),
            published_at: published_at.map(str::to_string),
            tags: tags.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[tokio::test]
    async fn test_list_post_summaries_page_clamping_and_like_escaping() {
        let (_dir, pool) = test_pool().await;

        create_post(
            &pool,
            &sample_new_post(
                "post-pct",
                "100% Pure Rust",
                "fast_safe engine",
                "published",
                Some("2026-01-01T00:00:00Z"),
                &["Rust"],
            ),
        )
        .await
        .expect("create post-pct");

        create_post(
            &pool,
            &sample_new_post(
                "post-plain",
                "1000 Pure Ideas",
                "fastXsafe engine",
                "published",
                Some("2026-01-02T00:00:00Z"),
                &["Notes"],
            ),
        )
        .await
        .expect("create post-plain");

        create_post(
            &pool,
            &sample_new_post(
                "post-backslash",
                r"Path C:\bin\app",
                "Windows tools",
                "published",
                Some("2026-01-03T00:00:00Z"),
                &["Rust"],
            ),
        )
        .await
        .expect("create post-backslash");

        // Out-of-range page 99 clamps to the last page (page 2 of 2 when per_page = 2).
        let (items, total) = list_post_summaries(
            &pool,
            &PostFilter {
                status: Some("published".to_string()),
                kind: None,
                tag: None,
                q: None,
                page: 99,
                per_page: 2,
            },
        )
        .await
        .expect("list_post_summaries clamped");
        assert_eq!(total, 3);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].post.slug, "post-pct");
        assert_eq!(items[0].tags.len(), 1);
        assert_eq!(items[0].tags[0].slug, "rust");

        // Page <= 0 clamps to page 1.
        let (first_page, _) = list_published_post_summaries(&pool, 0, 2, None)
            .await
            .expect("list_published_post_summaries");
        assert_eq!(first_page.len(), 2);
        assert_eq!(first_page[0].post.slug, "post-backslash");
        assert_eq!(first_page[1].post.slug, "post-plain");

        // Escaping '%' must match literal '%' only, not "1000".
        let (pct_hits, pct_total) = list_post_summaries(
            &pool,
            &PostFilter {
                q: Some("100%".to_string()),
                ..PostFilter::default()
            },
        )
        .await
        .expect("search literal %");
        assert_eq!(pct_total, 1);
        assert_eq!(pct_hits[0].post.slug, "post-pct");

        // Escaping '_' must match literal '_' only, not "fastXsafe".
        let (underscore_hits, underscore_total) = list_post_summaries(
            &pool,
            &PostFilter {
                q: Some("fast_safe".to_string()),
                ..PostFilter::default()
            },
        )
        .await
        .expect("search literal _");
        assert_eq!(underscore_total, 1);
        assert_eq!(underscore_hits[0].post.slug, "post-pct");

        // Escaping '\' must match literal backslash.
        let (bs_hits, bs_total) = list_post_summaries(
            &pool,
            &PostFilter {
                q: Some(r"C:\bin".to_string()),
                ..PostFilter::default()
            },
        )
        .await
        .expect("search literal backslash");
        assert_eq!(bs_total, 1);
        assert_eq!(bs_hits[0].post.slug, "post-backslash");

        // Archive query returns published rows in reverse chronological order.
        let archive = list_archive_posts(&pool).await.expect("list_archive_posts");
        assert_eq!(archive.len(), 3);
        assert_eq!(archive[0].slug, "post-backslash");
        assert_eq!(archive[2].slug, "post-pct");
    }

    #[tokio::test]
    async fn test_delete_post_cleans_up_orphan_tags() {
        let (_dir, pool) = test_pool().await;

        let p1 = create_post(
            &pool,
            &sample_new_post(
                "p1",
                "Post 1",
                "",
                "published",
                Some("2026-01-01T00:00:00Z"),
                &["shared", "ephemeral"],
            ),
        )
        .await
        .expect("create p1");

        let p2 = create_post(
            &pool,
            &sample_new_post(
                "p2",
                "Post 2",
                "",
                "published",
                Some("2026-01-02T00:00:00Z"),
                &["shared"],
            ),
        )
        .await
        .expect("create p2");

        let deleted = delete_post(&pool, p1.post.id)
            .await
            .expect("delete p1");
        assert!(deleted.is_some());

        let tags = list_tags_with_counts(&pool, false)
            .await
            .expect("list tags after p1 delete");
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].slug, "shared");
        assert_eq!(tags[0].post_count, 1);

        let deleted2 = delete_post(&pool, p2.post.id)
            .await
            .expect("delete p2");
        assert!(deleted2.is_some());

        let remaining_tags = list_tags_with_counts(&pool, false)
            .await
            .expect("list tags after p2 delete");
        assert!(remaining_tags.is_empty(), "all orphan tags should be removed");
    }

    #[tokio::test]
    async fn test_update_post_compiled_preserves_updated_at() {
        let (_dir, pool) = test_pool().await;

        let created = create_post(
            &pool,
            &sample_new_post(
                "compiled-check",
                "Compiled Check",
                "",
                "published",
                Some("2026-01-01T00:00:00Z"),
                &[],
            ),
        )
        .await
        .expect("create post");

        let sentinel_ts = "2025-06-15T12:34:56Z";
        sqlx::query("UPDATE posts SET updated_at = ? WHERE id = ?")
            .bind(sentinel_ts)
            .bind(created.post.id)
            .execute(&pool)
            .await
            .expect("set sentinel updated_at");

        update_post_compiled(
            &pool,
            created.post.id,
            "<p>Recompiled</p>",
            r#"[{"id":"h1","level":1,"text":"Title"}]"#,
            "Recompiled unique keyword",
            4,
            "hash-v4",
        )
        .await
        .expect("update_post_compiled");

        let fetched = get_post_by_id(&pool, created.post.id)
            .await
            .expect("get_post_by_id")
            .expect("post exists");
        assert_eq!(fetched.post.rendered_html, "<p>Recompiled</p>");
        assert_eq!(
            fetched.post.toc_json,
            r#"[{"id":"h1","level":1,"text":"Title"}]"#
        );
        assert_eq!(fetched.post.plain_text, "Recompiled unique keyword");
        assert_eq!(fetched.post.template_version, 4);
        assert_eq!(fetched.post.content_hash, "hash-v4");
        assert_eq!(
            fetched.post.updated_at, sentinel_ts,
            "update_post_compiled must preserve updated_at"
        );

        let hits = search_published_posts(&pool, "Recompiled", 10)
            .await
            .expect("search recompiled");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].slug, "compiled-check");
    }

    #[tokio::test]
    async fn test_get_adjacent_published_posts() {
        let (_dir, pool) = test_pool().await;

        let p1 = create_post(
            &pool,
            &sample_new_post(
                "oldest",
                "Oldest Post",
                "",
                "published",
                Some("2026-01-01T00:00:00Z"),
                &[],
            ),
        )
        .await
        .expect("create p1");

        let p2 = create_post(
            &pool,
            &sample_new_post(
                "mid-a",
                "Mid A",
                "",
                "published",
                Some("2026-01-02T00:00:00Z"),
                &[],
            ),
        )
        .await
        .expect("create p2");

        let p3 = create_post(
            &pool,
            &sample_new_post(
                "mid-b",
                "Mid B",
                "",
                "published",
                Some("2026-01-02T00:00:00Z"),
                &[],
            ),
        )
        .await
        .expect("create p3");

        // Draft between p3 and p4 must be skipped.
        create_post(
            &pool,
            &sample_new_post(
                "hidden-draft",
                "Hidden Draft",
                "",
                "draft",
                Some("2026-01-02T12:00:00Z"),
                &[],
            ),
        )
        .await
        .expect("create draft");

        let p4 = create_post(
            &pool,
            &sample_new_post(
                "newest",
                "Newest Post",
                "",
                "published",
                Some("2026-01-03T00:00:00Z"),
                &[],
            ),
        )
        .await
        .expect("create p4");

        let ts1 = p1.post.published_at.as_deref().unwrap();
        let ts2 = p2.post.published_at.as_deref().unwrap();
        let ts3 = p3.post.published_at.as_deref().unwrap();
        let ts4 = p4.post.published_at.as_deref().unwrap();

        let (prev1, next1) = get_adjacent_published_posts(&pool, p1.post.id, ts1)
            .await
            .expect("adjacent p1");
        assert!(prev1.is_none());
        assert_eq!(next1.as_ref().map(|p| p.slug.as_str()), Some("mid-a"));

        let (prev2, next2) = get_adjacent_published_posts(&pool, p2.post.id, ts2)
            .await
            .expect("adjacent p2");
        assert_eq!(prev2.as_ref().map(|p| p.slug.as_str()), Some("oldest"));
        assert_eq!(next2.as_ref().map(|p| p.slug.as_str()), Some("mid-b"));

        let (prev3, next3) = get_adjacent_published_posts(&pool, p3.post.id, ts3)
            .await
            .expect("adjacent p3");
        assert_eq!(prev3.as_ref().map(|p| p.slug.as_str()), Some("mid-a"));
        assert_eq!(next3.as_ref().map(|p| p.slug.as_str()), Some("newest"));

        let (prev4, next4) = get_adjacent_published_posts(&pool, p4.post.id, ts4)
            .await
            .expect("adjacent p4");
        assert_eq!(prev4.as_ref().map(|p| p.slug.as_str()), Some("mid-b"));
        assert!(next4.is_none());
    }

    #[tokio::test]
    async fn test_search_fts5_cjk_short_query_xss_and_backfill() {
        let (_dir, pool) = test_pool().await;

        let mut p1 = sample_new_post(
            "typst-guide",
            "Typst 排版指南",
            "使用 Rust 构建动态博客",
            "published",
            Some("2026-01-01T00:00:00Z"),
            &["Typst"],
        );
        p1.plain_text = "这是一篇关于异步 Rust 与 Typst 排版和 <script>alert(1)</script> & 安全测试的文章。".to_string();
        let created1 = create_post(&pool, &p1).await.expect("create p1");

        let mut p2 = sample_new_post(
            "body-match",
            "Other Notes",
            "Unrelated summary",
            "published",
            Some("2026-01-02T00:00:00Z"),
            &[],
        );
        p2.plain_text = "Deep dive into Typst 异步 runtime internals.".to_string();
        create_post(&pool, &p2).await.expect("create p2");

        let mut page = sample_new_post(
            "about",
            "关于本站",
            "Standalone page",
            "published",
            Some("2026-01-03T00:00:00Z"),
            &[],
        );
        page.kind = "page".to_string();
        page.plain_text = "关于 Typst 和异步博客引擎的介绍。".to_string();
        create_post(&pool, &page).await.expect("create page");

        // Draft and future-scheduled posts must not appear in public search.
        let mut draft = sample_new_post(
            "draft-typst",
            "Typst Draft",
            "",
            "draft",
            Some("2026-01-04T00:00:00Z"),
            &[],
        );
        draft.plain_text = "Draft Typst 异步 content".to_string();
        create_post(&pool, &draft).await.expect("create draft");

        let mut future = sample_new_post(
            "future-typst",
            "Typst Future",
            "",
            "published",
            Some("2099-01-01T00:00:00Z"),
            &[],
        );
        future.plain_text = "Future Typst 异步 content".to_string();
        create_post(&pool, &future).await.expect("create future");

        // Empty/whitespace queries return empty.
        assert!(search_published_posts(&pool, "   ", 10).await.unwrap().is_empty());

        // >= 3 chars English FTS5 search: title match ranks ahead of body-only match.
        let hits = search_published_posts(&pool, "typst", 10)
            .await
            .expect("fts5 english search");
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].slug, "typst-guide");
        assert!(hits[0].snippet_html.contains("<mark>Typst</mark>"));
        assert!(hits.iter().any(|h| h.slug == "about" && h.kind == "page"));

        // >= 3 chars Chinese FTS5 trigram search.
        let zh_hits = search_published_posts(&pool, "排版指南", 10)
            .await
            .expect("fts5 chinese search");
        assert_eq!(zh_hits.len(), 1);
        assert_eq!(zh_hits[0].slug, "typst-guide");

        // 2-char Chinese LIKE fallback search.
        let short_hits = search_published_posts(&pool, "异步", 10)
            .await
            .expect("2-char chinese search");
        assert_eq!(short_hits.len(), 3);
        assert!(short_hits[0].snippet_html.contains("<mark>异步</mark>"));

        // XSS safety: raw HTML tags in content and query must be escaped; only <mark> allowed.
        let xss_hits = search_published_posts(&pool, "<script>", 10)
            .await
            .expect("xss search");
        assert_eq!(xss_hits.len(), 1);
        assert!(xss_hits[0].snippet_html.contains("<mark>&lt;script&gt;</mark>"));
        assert!(!xss_hits[0].snippet_html.contains("<script>"));
        assert!(xss_hits[0].snippet_html.contains("&amp;"));

        // Entity integrity: searching "amp" must not corrupt escaped '&amp;' into '&<mark>amp</mark>;'.
        let amp_snippet = build_search_snippet("Tom & Jerry", "", "amp");
        assert_eq!(amp_snippet, "Tom &amp; Jerry");

        // Backfill search index restores missing FTS rows and empty plain_text.
        sqlx::query("DELETE FROM posts_fts").execute(&pool).await.unwrap();
        sqlx::query("UPDATE posts SET plain_text = '', rendered_html = '<p>BackfilledMagic</p>' WHERE id = ?")
            .bind(created1.post.id)
            .execute(&pool)
            .await
            .unwrap();

        let backfilled = backfill_search_index(&pool, |html| {
            html.replace("<p>", "").replace("</p>", "")
        })
        .await
        .expect("backfill_search_index");
        assert_eq!(backfilled, 5);

        let bf_hits = search_published_posts(&pool, "BackfilledMagic", 10)
            .await
            .expect("search backfilled");
        assert_eq!(bf_hits.len(), 1);
        assert_eq!(bf_hits[0].slug, "typst-guide");

        // Deleting a post removes it from posts_fts.
        delete_post(&pool, created1.post.id).await.expect("delete p1");
        let after_del = search_published_posts(&pool, "BackfilledMagic", 10)
            .await
            .expect("search after delete");
        assert!(after_del.is_empty());
    }

    #[tokio::test]
    async fn test_scheduled_future_post_visibility() {
        let (_dir, pool) = test_pool().await;

        let p_past = create_post(
            &pool,
            &sample_new_post(
                "past-post",
                "Past Post",
                "Already live",
                "published",
                Some("2026-01-01T00:00:00Z"),
                &["live"],
            ),
        )
        .await
        .expect("create past");

        let mut future_input = sample_new_post(
            "future-post",
            "Scheduled Future Post",
            "Not yet live",
            "published",
            Some("2099-06-01T00:00:00Z"),
            &["future-only"],
        );
        future_input.plain_text = "ScheduledFutureToken".to_string();
        create_post(&pool, &future_input).await.expect("create future");

        // Public queries must hide the future-scheduled post.
        let (pub_summaries, pub_total) = list_published_post_summaries(&pool, 1, 20, None)
            .await
            .expect("list_published_post_summaries");
        assert_eq!(pub_total, 1);
        assert_eq!(pub_summaries.len(), 1);
        assert_eq!(pub_summaries[0].post.slug, "past-post");

        let (pub_posts, pub_posts_total) = list_published_posts(&pool, 1, 20, None)
            .await
            .expect("list_published_posts");
        assert_eq!(pub_posts_total, 1);
        assert_eq!(pub_posts[0].post.slug, "past-post");

        assert!(get_published_post_by_slug(&pool, "future-post")
            .await
            .unwrap()
            .is_none());
        assert_eq!(list_archive_posts(&pool).await.unwrap().len(), 1);
        assert_eq!(list_recent_published(&pool, 10).await.unwrap().len(), 1);

        let pub_tags = list_tags_with_counts(&pool, true).await.unwrap();
        assert_eq!(pub_tags.len(), 1);
        assert_eq!(pub_tags[0].slug, "live");

        let (_, next_newer) = get_adjacent_published_posts(
            &pool,
            p_past.post.id,
            p_past.post.published_at.as_deref().unwrap(),
        )
        .await
        .unwrap();
        assert!(next_newer.is_none());

        assert!(search_published_posts(&pool, "ScheduledFutureToken", 10)
            .await
            .unwrap()
            .is_empty());

        // Admin list and full recompile list must still include the scheduled post.
        let (_, admin_total) = list_post_summaries(&pool, &PostFilter::default())
            .await
            .unwrap();
        assert_eq!(admin_total, 2);

        let all_published_for_recompile = list_all_published_full(&pool).await.unwrap();
        assert_eq!(all_published_for_recompile.len(), 2);
    }

    #[tokio::test]
    async fn test_standalone_pages_and_pinned_ordering() {
        let (_dir, pool) = test_pool().await;

        let mut pinned_old = sample_new_post(
            "pinned-old",
            "Pinned Old Post",
            "",
            "published",
            Some("2026-01-01T00:00:00Z"),
            &["news"],
        );
        pinned_old.pinned = true;
        create_post(&pool, &pinned_old).await.expect("create pinned");

        create_post(
            &pool,
            &sample_new_post(
                "regular-new",
                "Regular New Post",
                "",
                "published",
                Some("2026-02-01T00:00:00Z"),
                &["news"],
            ),
        )
        .await
        .expect("create regular");

        let mut page_about = sample_new_post(
            "about",
            "About",
            "",
            "published",
            Some("2026-01-05T00:00:00Z"),
            &["page-only-tag"],
        );
        page_about.kind = "page".to_string();
        create_post(&pool, &page_about).await.expect("create about");

        let mut page_links = sample_new_post(
            "links",
            "Links",
            "",
            "published",
            Some("2026-01-06T00:00:00Z"),
            &[],
        );
        page_links.kind = "page".to_string();
        page_links.pinned = true;
        create_post(&pool, &page_links).await.expect("create links");

        let mut page_draft = sample_new_post(
            "draft-page",
            "Draft Page",
            "",
            "draft",
            None,
            &[],
        );
        page_draft.kind = "page".to_string();
        create_post(&pool, &page_draft).await.expect("create draft page");

        let mut page_future = sample_new_post(
            "future-page",
            "Future Page",
            "",
            "published",
            Some("2099-01-01T00:00:00Z"),
            &[],
        );
        page_future.kind = "page".to_string();
        create_post(&pool, &page_future).await.expect("create future page");

        // Published posts list excludes pages and orders pinned first.
        let (items, total) = list_published_post_summaries(&pool, 1, 10, None)
            .await
            .unwrap();
        assert_eq!(total, 2);
        assert_eq!(items[0].post.slug, "pinned-old");
        assert_eq!(items[0].post.pinned, 1);
        assert_eq!(items[1].post.slug, "regular-new");

        // Page lookups vs post lookups are strictly separated by kind.
        assert!(get_published_post_by_slug(&pool, "about").await.unwrap().is_none());
        assert!(get_published_page_by_slug(&pool, "pinned-old").await.unwrap().is_none());
        assert!(get_published_page_by_slug(&pool, "about").await.unwrap().is_some());
        assert!(get_published_page_by_slug(&pool, "draft-page").await.unwrap().is_none());
        assert!(get_published_page_by_slug(&pool, "future-page").await.unwrap().is_none());

        // Nav pages are ordered by pinned DESC, id ASC.
        let nav_pages = list_published_pages(&pool).await.unwrap();
        assert_eq!(nav_pages.len(), 2);
        assert_eq!(nav_pages[0].slug, "links");
        assert_eq!(nav_pages[1].slug, "about");

        let sitemap_pages = list_all_published_pages_for_sitemap(&pool).await.unwrap();
        assert_eq!(sitemap_pages.len(), 2);

        // Published tag counts ignore pages.
        let pub_tags = list_tags_with_counts(&pool, true).await.unwrap();
        assert_eq!(pub_tags.len(), 1);
        assert_eq!(pub_tags[0].slug, "news");
        assert_eq!(pub_tags[0].post_count, 2);

        // Admin kind filter returns all 4 pages.
        let (_, page_total) = list_post_summaries(
            &pool,
            &PostFilter {
                kind: Some("page".to_string()),
                ..PostFilter::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(page_total, 4);

        // list_all_published_full includes published posts AND published pages (including scheduled).
        let recompile_list = list_all_published_full(&pool).await.unwrap();
        assert_eq!(recompile_list.len(), 5);
    }

    #[tokio::test]
    async fn test_post_revisions_auto_snapshot_and_pruning() {
        let (_dir, pool) = test_pool().await;

        let mut initial = sample_new_post(
            "rev-post",
            "Title 0",
            "Summary 0",
            "draft",
            None,
            &[],
        );
        initial.source_typ = "Body 0".to_string();
        let created = create_post(&pool, &initial).await.expect("create rev-post");
        let post_id = created.post.id;

        // Metadata-only update (pinned/allow_source/tags) without title/summary/source_typ change must NOT snapshot.
        let no_change = UpdatePost {
            slug: created.post.slug.clone(),
            title: created.post.title.clone(),
            summary: created.post.summary.clone(),
            source_typ: created.post.source_typ.clone(),
            rendered_html: created.post.rendered_html.clone(),
            toc_json: created.post.toc_json.clone(),
            status: "draft".to_string(),
            kind: "post".to_string(),
            pinned: true,
            allow_pdf: true,
            allow_source: true,
            plain_text: created.post.plain_text.clone(),
            template_version: 1,
            content_hash: "hash-v1".to_string(),
            published_at: None,
            tags: vec!["meta".to_string()],
        };
        update_post(&pool, post_id, &no_change)
            .await
            .expect("metadata-only update");
        assert!(list_post_revisions(&pool, post_id, 50).await.unwrap().is_empty());

        // Perform 35 content edits -> should prune to newest 30 snapshots (Title 5 .. Title 34).
        for n in 1..=35 {
            let upd = UpdatePost {
                slug: "rev-post".to_string(),
                title: format!("Title {n}"),
                summary: format!("Summary {n}"),
                source_typ: format!("Body {n}"),
                rendered_html: format!("<p>Body {n}</p>"),
                toc_json: "[]".to_string(),
                status: "draft".to_string(),
                kind: "post".to_string(),
                pinned: false,
                allow_pdf: true,
                allow_source: false,
                plain_text: format!("Body {n}"),
                template_version: 1,
                content_hash: format!("hash-{n}"),
                published_at: None,
                tags: vec![],
            };
            update_post(&pool, post_id, &upd).await.expect("update rev");
        }

        let revs = list_post_revisions(&pool, post_id, 50).await.unwrap();
        assert_eq!(revs.len(), 30);
        assert_eq!(revs[0].title, "Title 34");
        assert_eq!(revs[0].source_len, "Body 34".len() as i64);
        assert_eq!(revs[29].title, "Title 5");

        let latest = get_post_revision(&pool, post_id, revs[0].id)
            .await
            .unwrap()
            .expect("revision exists");
        assert_eq!(latest.source_typ, "Body 34");
        assert_eq!(latest.summary, "Summary 34");

        // Wrong post_id must not return another post's revision.
        assert!(get_post_revision(&pool, post_id + 999, revs[0].id)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn test_preview_tokens_lifecycle() {
        let (_dir, pool) = test_pool().await;

        let draft = create_post(
            &pool,
            &sample_new_post("secret-draft", "Secret Draft", "", "draft", None, &[]),
        )
        .await
        .expect("create draft");
        let post_id = draft.post.id;

        create_preview_token(&pool, post_id, "expired-tok", "2020-01-01T00:00:00Z")
            .await
            .expect("create expired token");
        create_preview_token(&pool, post_id, "valid-tok-1", "2099-01-01T00:00:00Z")
            .await
            .expect("create valid token 1");
        create_preview_token(&pool, post_id, "valid-tok-2", "2099-02-01T00:00:00Z")
            .await
            .expect("create valid token 2");

        assert!(get_valid_preview_token(&pool, "expired-tok")
            .await
            .unwrap()
            .is_none());
        let valid = get_valid_preview_token(&pool, "valid-tok-1")
            .await
            .unwrap()
            .expect("valid token");
        assert_eq!(valid.post_id, post_id);

        let list = list_valid_preview_tokens_for_post(&pool, post_id)
            .await
            .unwrap();
        assert_eq!(list.len(), 2);

        let purged = purge_expired_preview_tokens(&pool).await.unwrap();
        assert_eq!(purged, 1);

        let revoked = delete_preview_tokens_for_post(&pool, post_id).await.unwrap();
        assert_eq!(revoked, 2);
        assert!(list_valid_preview_tokens_for_post(&pool, post_id)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn test_giscus_settings_sessions_and_export_queries() {
        let (_dir, pool) = test_pool().await;

        let defaults = SiteSettings::default();
        ensure_default_settings(&pool, &defaults).await.unwrap();
        let initial = get_site_settings(&pool).await.unwrap();
        assert_eq!(initial.giscus_repo, "");

        let updated = SiteSettings {
            giscus_repo: "owner/repo".to_string(),
            giscus_repo_id: "R_123".to_string(),
            giscus_category: "Announcements".to_string(),
            giscus_category_id: "DIC_456".to_string(),
            ..initial
        };
        save_site_settings(&pool, &updated).await.unwrap();
        let reloaded = get_site_settings(&pool).await.unwrap();
        assert_eq!(reloaded.giscus_repo, "owner/repo");
        assert_eq!(reloaded.giscus_repo_id, "R_123");
        assert_eq!(reloaded.giscus_category, "Announcements");
        assert_eq!(reloaded.giscus_category_id, "DIC_456");

        // Sessions: list_valid_sessions and delete_other_sessions.
        create_session(&pool, "hash-keep", "2099-01-01T00:00:00Z")
            .await
            .unwrap();
        create_session(&pool, "hash-other", "2099-01-01T00:00:00Z")
            .await
            .unwrap();
        create_session(&pool, "hash-expired", "2020-01-01T00:00:00Z")
            .await
            .unwrap();

        let valid_sessions = list_valid_sessions(&pool).await.unwrap();
        assert_eq!(valid_sessions.len(), 2);

        let removed = delete_other_sessions(&pool, "hash-keep").await.unwrap();
        assert_eq!(removed, 2);
        let remaining = list_valid_sessions(&pool).await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].token_hash, "hash-keep");

        // Export helpers.
        create_template_version(&pool, "#let x = 1", "body {}", "v1")
            .await
            .unwrap();
        create_template_version(&pool, "#let x = 2", "body {}", "v2")
            .await
            .unwrap();
        let templates = list_all_templates(&pool).await.unwrap();
        assert_eq!(templates.len(), 2);
        assert_eq!(templates[0].note, "v1");
        assert_eq!(templates[1].note, "v2");

        create_post(
            &pool,
            &sample_new_post("exp-1", "Export 1", "", "draft", None, &["backup"]),
        )
        .await
        .unwrap();
        let all_posts = list_all_posts_with_tags(&pool).await.unwrap();
        assert_eq!(all_posts.len(), 1);
        assert_eq!(all_posts[0].tags.len(), 1);
        assert_eq!(all_posts[0].tags[0].slug, "backup");
    }
}
