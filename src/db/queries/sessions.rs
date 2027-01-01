use sqlx::SqlitePool;

use super::super::models::Session;
use super::now_rfc3339;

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
