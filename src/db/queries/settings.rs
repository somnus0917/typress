use std::collections::HashMap;

use sqlx::{Row, Sqlite, SqlitePool};

use super::super::models::SiteSettings;
use super::{begin_immediate, now_rfc3339};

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
        site_subtitle: map
            .remove("site_subtitle")
            .unwrap_or(defaults.site_subtitle),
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
