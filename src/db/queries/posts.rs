use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use super::super::models::{
    AdjacentPost, ArchivePostRow, NavPage, NewPost, Post, PostFilter, PostListItem,
    PostListItemWithTags, PostWithTags, UpdatePost,
};
use super::search::{delete_fts_tx, upsert_fts_tx};
use super::tags::{
    attach_tags_batch, attach_tags_batch_for_list, get_tags_for_post, set_post_tags_tx,
};
use super::{begin_immediate, escape_like_pattern, now_rfc3339};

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

    if let Some(status) = filter
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        add_cond(qb);
        qb.push("p.status = ").push_bind(status.to_string());
    }

    if let Some(kind) = filter
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        add_cond(qb);
        qb.push("p.kind = ").push_bind(kind.to_string());
    }

    if let Some(cutoff) = published_before {
        add_cond(qb);
        qb.push("(p.published_at IS NULL OR p.published_at <= ")
            .push_bind(cutoff.to_string())
            .push(")");
    }

    if let Some(tag) = filter
        .tag
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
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

pub async fn get_next_scheduled_publish_at(pool: &SqlitePool) -> anyhow::Result<Option<String>> {
    let now = now_rfc3339();
    let row = sqlx::query(
        "SELECT MIN(published_at) AS next_at \
         FROM posts \
         WHERE status = 'published' \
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

pub async fn list_recent_published(
    pool: &SqlitePool,
    limit: i64,
) -> anyhow::Result<Vec<PostWithTags>> {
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

pub async fn get_post_by_slug(
    pool: &SqlitePool,
    slug: &str,
) -> anyhow::Result<Option<PostWithTags>> {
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
    upsert_fts_tx(
        &mut tx,
        post_id,
        &input.title,
        &input.summary,
        &input.plain_text,
    )
    .await?;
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
