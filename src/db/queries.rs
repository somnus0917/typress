use std::collections::HashMap;

use chrono::Utc;
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use super::models::{
    NewPost, Post, PostFilter, PostWithTags, Session, SiteSettings, Tag, TagWithCount, Template,
    TemplateSummary, UpdatePost,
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

async fn attach_tags_batch(pool: &SqlitePool, posts: Vec<Post>) -> anyhow::Result<Vec<PostWithTags>> {
    if posts.is_empty() {
        return Ok(Vec::new());
    }

    let mut qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
        "SELECT pt.post_id, t.id, t.name, t.slug \
         FROM post_tags pt \
         JOIN tags t ON t.id = pt.tag_id \
         WHERE pt.post_id IN (",
    );
    let mut separated = qb.separated(", ");
    for p in &posts {
        separated.push_bind(p.id);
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

    Ok(posts
        .into_iter()
        .map(|post| {
            let tags = map.remove(&post.id).unwrap_or_default();
            PostWithTags { post, tags }
        })
        .collect())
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
        let pattern = format!("%{q}%");
        add_cond(qb);
        qb.push("(p.title LIKE ")
            .push_bind(pattern.clone())
            .push(" OR p.summary LIKE ")
            .push_bind(pattern.clone())
            .push(" OR p.slug LIKE ")
            .push_bind(pattern)
            .push(")");
    }
}

pub async fn list_posts(
    pool: &SqlitePool,
    filter: &PostFilter,
) -> anyhow::Result<(Vec<PostWithTags>, i64)> {
    let page = filter.page.max(1);
    let per_page = filter.per_page.clamp(1, 100);
    let offset = (page - 1) * per_page;

    let mut count_qb: QueryBuilder<'_, Sqlite> =
        QueryBuilder::new("SELECT COUNT(*) as cnt FROM posts p");
    push_post_filters(&mut count_qb, filter);
    let total: i64 = count_qb.build().fetch_one(pool).await?.try_get("cnt")?;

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
    .execute(pool)
    .await?;

    let post_id = result.last_insert_rowid();
    let tags = set_post_tags(pool, post_id, &input.tags).await?;
    let post = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                allow_pdf, template_version, content_hash, published_at, created_at, updated_at \
         FROM posts WHERE id = ?",
    )
    .bind(post_id)
    .fetch_one(pool)
    .await?;

    Ok(PostWithTags { post, tags })
}

pub async fn update_post(
    pool: &SqlitePool,
    id: i64,
    input: &UpdatePost,
) -> anyhow::Result<Option<PostWithTags>> {
    let existing = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                allow_pdf, template_version, content_hash, published_at, created_at, updated_at \
         FROM posts WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;

    let Some(existing) = existing else {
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
    .execute(pool)
    .await?;

    let tags = set_post_tags(pool, id, &input.tags).await?;
    let post = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                allow_pdf, template_version, content_hash, published_at, created_at, updated_at \
         FROM posts WHERE id = ?",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;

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
    let now = now_rfc3339();
    sqlx::query(
        "UPDATE posts \
         SET rendered_html = ?, toc_json = ?, template_version = ?, content_hash = ?, updated_at = ? \
         WHERE id = ?",
    )
    .bind(rendered_html)
    .bind(toc_json)
    .bind(template_version)
    .bind(content_hash)
    .bind(&now)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_post(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<Post>> {
    let existing = sqlx::query_as::<_, Post>(
        "SELECT id, slug, title, summary, source_typ, rendered_html, toc_json, status, \
                allow_pdf, template_version, content_hash, published_at, created_at, updated_at \
         FROM posts WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;

    if existing.is_some() {
        sqlx::query("DELETE FROM posts WHERE id = ?")
            .bind(id)
            .execute(pool)
            .await?;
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

pub async fn set_post_tags(
    pool: &SqlitePool,
    post_id: i64,
    tag_names: &[String],
) -> anyhow::Result<Vec<Tag>> {
    let mut tx = pool.begin().await?;

    sqlx::query("DELETE FROM post_tags WHERE post_id = ?")
        .bind(post_id)
        .execute(&mut *tx)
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
            .execute(&mut *tx)
            .await?;

        let tag = sqlx::query_as::<_, Tag>("SELECT id, name, slug FROM tags WHERE slug = ?")
            .bind(&slug)
            .fetch_one(&mut *tx)
            .await?;

        sqlx::query("INSERT OR IGNORE INTO post_tags (post_id, tag_id) VALUES (?, ?)")
            .bind(post_id)
            .bind(tag.id)
            .execute(&mut *tx)
            .await?;

        result_tags.push(tag);
    }

    // Remove orphaned tags so tag listings stay clean.
    sqlx::query("DELETE FROM tags WHERE id NOT IN (SELECT DISTINCT tag_id FROM post_tags)")
        .execute(&mut *tx)
        .await?;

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

pub async fn save_site_settings(pool: &SqlitePool, settings: &SiteSettings) -> anyhow::Result<()> {
    set_setting(pool, "site_title", &settings.site_title).await?;
    set_setting(pool, "site_subtitle", &settings.site_subtitle).await?;
    set_setting(pool, "site_url", &settings.site_url).await?;
    set_setting(pool, "author_name", &settings.author_name).await?;
    set_setting(
        pool,
        "pdf_allowed_image_hosts",
        &settings.pdf_allowed_image_hosts,
    )
    .await?;
    set_setting(pool, "uploader_config", &settings.uploader_config).await?;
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
