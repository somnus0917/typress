use sqlx::{Row, Sqlite, SqlitePool};

use super::super::models::SearchResultRow;
use super::{begin_immediate, escape_like_pattern, now_rfc3339};

pub(super) async fn upsert_fts_tx(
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
    sqlx::query("INSERT INTO posts_fts (post_id, title, summary, plain_text) VALUES (?, ?, ?, ?)")
        .bind(post_id)
        .bind(title)
        .bind(summary)
        .bind(plain_text)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(super) async fn delete_fts_tx(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    post_id: i64,
) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM posts_fts WHERE post_id = ?")
        .bind(post_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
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

pub(super) fn build_search_snippet(plain_text: &str, summary: &str, query: &str) -> String {
    let needle_lower: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
    let plain_norm = normalize_whitespace(plain_text);
    let summary_norm = normalize_whitespace(summary);

    let plain_chars: Vec<char> = plain_norm.chars().collect();
    let summary_chars: Vec<char> = summary_norm.chars().collect();

    let (source_chars, first_match) = if let Some(m) = find_first_match(&plain_chars, &needle_lower)
    {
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
    out.push_str(&highlight_escaped(
        &source_chars[win_start..win_end],
        &needle_lower,
    ));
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
