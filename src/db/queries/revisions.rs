use sqlx::SqlitePool;

use super::super::models::{PostRevision, PostRevisionSummary, PreviewToken};
use super::now_rfc3339;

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
