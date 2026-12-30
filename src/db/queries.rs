use std::collections::HashMap;

use chrono::Utc;
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use super::models::{
    AdjacentPost, ArchivePostRow, NewPost, Post, PostFilter, PostListItem, PostListItemWithTags,
    PostWithTags, Session, SiteSettings, Tag, TagWithCount, Template, TemplateSummary, UpdatePost,
};

pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339()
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

fn push_post_filters(qb: &mut QueryBuilder<'_, Sqlite>, filter: &PostFilter) {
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

pub async fn list_posts(
    pool: &SqlitePool,
    filter: &PostFilter,
) -> anyhow::Result<(Vec<PostWithTags>, i64)> {
    let page = filter.page.max(1);
    let per_page = filter.per_page.clamp(1, 100);

    let mut count_qb: QueryBuilder<'_, Sqlite> =
        QueryBuilder::new("SELECT COUNT(*) as cnt FROM posts p");
    push_post_filters(&mut count_qb, filter);
    let total: i64 = count_qb.build().fetch_one(pool).await?.try_get("cnt")?;

    let total_pages = (total.saturating_add(per_page - 1) / per_page).max(1);
    let effective_page = page.clamp(1, total_pages);
    let offset = (effective_page - 1) * per_page;

    let mut data_qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
        "SELECT p.id, p.slug, p.title, p.summary, p.source_typ, p.rendered_html, \
                p.toc_json, p.status, p.allow_pdf, p.template_version, p.content_hash, \
                p.published_at, p.created_at, p.updated_at \
         FROM posts p",
    );
    push_post_filters(&mut data_qb, filter);
    data_qb
        .push(" ORDER BY COALESCE(p.published_at, p.created_at) DESC, p.id DESC LIMIT ")
        .push_bind(per_page)
        .push(" OFFSET ")
        .push_bind(offset);

    let posts: Vec<Post> = data_qb.build_query_as::<Post>().fetch_all(pool).await?;
    let items = attach_tags_batch(pool, posts).await?;
    Ok((items, total))
}

pub async fn list_post_summaries(
    pool: &SqlitePool,
    filter: &PostFilter,
) -> anyhow::Result<(Vec<PostListItemWithTags>, i64)> {
    let page = filter.page.max(1);
    let per_page = filter.per_page.clamp(1, 100);

    let mut count_qb: QueryBuilder<'_, Sqlite> =
        QueryBuilder::new("SELECT COUNT(*) as cnt FROM posts p");
    push_post_filters(&mut count_qb, filter);
    let total: i64 = count_qb.build().fetch_one(pool).await?.try_get("cnt")?;

    let total_pages = (total.saturating_add(per_page - 1) / per_page).max(1);
    let effective_page = page.clamp(1, total_pages);
    let offset = (effective_page - 1) * per_page;

    let mut data_qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
        "SELECT p.id, p.slug, p.title, p.summary, p.status, p.allow_pdf, \
                p.template_version, p.content_hash, p.published_at, p.created_at, p.updated_at \
         FROM posts p",
    );
    push_post_filters(&mut data_qb, filter);
    data_qb
        .push(" ORDER BY COALESCE(p.published_at, p.created_at) DESC, p.id DESC LIMIT ")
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

pub async fn list_published_posts(
    pool: &SqlitePool,
    page: i64,
    per_page: i64,
    tag_slug: Option<&str>,
) -> anyhow::Result<(Vec<PostWithTags>, i64)> {
    let filter = PostFilter {
        status: Some("published".to_string()),
        tag: tag_slug.map(|s| s.to_string()),
        q: None,
        page,
        per_page,
    };
    list_posts(pool, &filter).await
}

pub async fn list_published_post_summaries(
    pool: &SqlitePool,
    page: i64,
    per_page: i64,
    tag_slug: Option<&str>,
) -> anyhow::Result<(Vec<PostListItemWithTags>, i64)> {
    let filter = PostFilter {
        status: Some("published".to_string()),
        tag: tag_slug.map(|s| s.to_string()),
        q: None,
        page,
        per_page,
    };
    list_post_summaries(pool, &filter).await
}

pub async fn list_archive_posts(pool: &SqlitePool) -> anyhow::Result<Vec<ArchivePostRow>> {
    let posts = sqlx::query_as::<_, ArchivePostRow>(
        "SELECT id, slug, title, published_at, created_at, updated_at \
         FROM posts \
         WHERE status = 'published' \
         ORDER BY COALESCE(published_at, created_at) DESC, id DESC",
    )
    .fetch_all(pool)
    .await?;
    Ok(posts)
}

pub async fn get_adjacent_published_posts(
    pool: &SqlitePool,
    post_id: i64,
    sort_ts: &str,
) -> anyhow::Result<(Option<AdjacentPost>, Option<AdjacentPost>)> {
    let prev_older = sqlx::query_as::<_, AdjacentPost>(
        "SELECT slug, title \
         FROM posts \
         WHERE status = 'published' \
           AND (COALESCE(published_at, created_at) < ? \
                OR (COALESCE(published_at, created_at) = ? AND id < ?)) \
         ORDER BY COALESCE(published_at, created_at) DESC, id DESC \
         LIMIT 1",
    )
    .bind(sort_ts)
    .bind(sort_ts)
    .bind(post_id)
    .fetch_optional(pool)
    .await?;

    let next_newer = sqlx::query_as::<_, AdjacentPost>(
        "SELECT slug, title \
         FROM posts \
         WHERE status = 'published' \
           AND (COALESCE(published_at, created_at) > ? \
                OR (COALESCE(published_at, created_at) = ? AND id > ?)) \
         ORDER BY COALESCE(published_at, created_at) ASC, id ASC \
         LIMIT 1",
    )
    .bind(sort_ts)
    .bind(sort_ts)
    .bind(post_id)
    .fetch_optional(pool)
    .await?;

    Ok((prev_older, next_newer))
}

pub async fn list_all_published_for_archive(pool: &SqlitePool) -> anyhow::Result<Vec<Post>> {
    let posts = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                allow_pdf, template_version, content_hash, published_at, created_at, updated_at \
         FROM posts \
         WHERE status = 'published' \
         ORDER BY COALESCE(published_at, created_at) DESC, id DESC",
    )
    .fetch_all(pool)
    .await?;
    Ok(posts)
}

pub async fn list_recent_published(pool: &SqlitePool, limit: i64) -> anyhow::Result<Vec<PostWithTags>> {
    let limit = limit.clamp(1, 100);
    let posts = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                allow_pdf, template_version, content_hash, published_at, created_at, updated_at \
         FROM posts \
         WHERE status = 'published' \
         ORDER BY COALESCE(published_at, created_at) DESC, id DESC \
         LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;
    attach_tags_batch(pool, posts).await
}

pub async fn list_all_published_full(pool: &SqlitePool) -> anyhow::Result<Vec<Post>> {
    list_all_published_for_archive(pool).await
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
                allow_pdf, template_version, content_hash, published_at, created_at, updated_at \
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
                allow_pdf, template_version, content_hash, published_at, created_at, updated_at \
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
    let post = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                allow_pdf, template_version, content_hash, published_at, created_at, updated_at \
         FROM posts WHERE slug = ? AND status = 'published'",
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

pub async fn create_post(pool: &SqlitePool, input: &NewPost) -> anyhow::Result<PostWithTags> {
    let now = now_rfc3339();
    let published_at = if input.status == "published" {
        input.published_at.clone().or_else(|| Some(now.clone()))
    } else {
        input.published_at.clone()
    };

    let mut tx = pool.begin().await?;

    let result = sqlx::query(
        "INSERT INTO posts (slug, title, summary, source_typ, rendered_html, toc_json, \
                            status, allow_pdf, template_version, content_hash, \
                            published_at, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&input.slug)
    .bind(&input.title)
    .bind(&input.summary)
    .bind(&input.source_typ)
    .bind(&input.rendered_html)
    .bind(&input.toc_json)
    .bind(&input.status)
    .bind(if input.allow_pdf { 1_i64 } else { 0_i64 })
    .bind(input.template_version)
    .bind(&input.content_hash)
    .bind(&published_at)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let post_id = result.last_insert_rowid();
    let tags = set_post_tags_tx(&mut tx, post_id, &input.tags).await?;
    let post = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                allow_pdf, template_version, content_hash, published_at, created_at, updated_at \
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
    let mut tx = pool.begin().await?;

    let existing = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                allow_pdf, template_version, content_hash, published_at, created_at, updated_at \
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
             toc_json = ?, status = ?, allow_pdf = ?, template_version = ?, \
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
    .bind(if input.allow_pdf { 1_i64 } else { 0_i64 })
    .bind(input.template_version)
    .bind(&input.content_hash)
    .bind(&published_at)
    .bind(&now)
    .bind(id)
    .execute(&mut *tx)
    .await?;

    let tags = set_post_tags_tx(&mut tx, id, &input.tags).await?;
    let post = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                allow_pdf, template_version, content_hash, published_at, created_at, updated_at \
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
    template_version: i64,
    content_hash: &str,
) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE posts \
         SET rendered_html = ?, toc_json = ?, template_version = ?, content_hash = ? \
         WHERE id = ?",
    )
    .bind(rendered_html)
    .bind(toc_json)
    .bind(template_version)
    .bind(content_hash)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_post(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<Post>> {
    let mut tx = pool.begin().await?;

    let existing = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                allow_pdf, template_version, content_hash, published_at, created_at, updated_at \
         FROM posts WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;

    if existing.is_some() {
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
    let mut tx = pool.begin().await?;
    let result_tags = set_post_tags_tx(&mut tx, post_id, tag_names).await?;
    tx.commit().await?;
    Ok(result_tags)
}

pub async fn list_tags_with_counts(
    pool: &SqlitePool,
    published_only: bool,
) -> anyhow::Result<Vec<TagWithCount>> {
    let sql = if published_only {
        "SELECT t.id, t.name, t.slug, COUNT(p.id) as post_count \
         FROM tags t \
         JOIN post_tags pt ON pt.tag_id = t.id \
         JOIN posts p ON p.id = pt.post_id AND p.status = 'published' \
         GROUP BY t.id, t.name, t.slug \
         HAVING COUNT(p.id) > 0 \
         ORDER BY post_count DESC, t.name COLLATE NOCASE ASC"
    } else {
        "SELECT t.id, t.name, t.slug, COUNT(pt.post_id) as post_count \
         FROM tags t \
         LEFT JOIN post_tags pt ON pt.tag_id = t.id \
         GROUP BY t.id, t.name, t.slug \
         ORDER BY post_count DESC, t.name COLLATE NOCASE ASC"
    };

    let tags = sqlx::query_as::<_, TagWithCount>(sql)
        .fetch_all(pool)
        .await?;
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

pub async fn create_template_version(
    pool: &SqlitePool,
    typst_code: &str,
    custom_css: &str,
    note: &str,
) -> anyhow::Result<Template> {
    let now = now_rfc3339();
    let mut tx = pool.begin().await?;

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
    let mut tx = pool.begin().await?;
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

pub async fn delete_session(pool: &SqlitePool, token_hash: &str) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
        .bind(token_hash)
        .execute(pool)
        .await?;
    Ok(())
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
            allow_pdf: true,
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
        assert_eq!(fetched.post.template_version, 4);
        assert_eq!(fetched.post.content_hash, "hash-v4");
        assert_eq!(
            fetched.post.updated_at, sentinel_ts,
            "update_post_compiled must preserve updated_at"
        );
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
}
