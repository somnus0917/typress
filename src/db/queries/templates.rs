use sqlx::SqlitePool;

use super::super::models::{Template, TemplateSummary};
use super::{begin_immediate, now_rfc3339};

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
