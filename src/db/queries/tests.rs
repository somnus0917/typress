use super::super::models::*;
use super::search::build_search_snippet;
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

    let deleted = delete_post(&pool, p1.post.id).await.expect("delete p1");
    assert!(deleted.is_some());

    let tags = list_tags_with_counts(&pool, false)
        .await
        .expect("list tags after p1 delete");
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].slug, "shared");
    assert_eq!(tags[0].post_count, 1);

    let deleted2 = delete_post(&pool, p2.post.id).await.expect("delete p2");
    assert!(deleted2.is_some());

    let remaining_tags = list_tags_with_counts(&pool, false)
        .await
        .expect("list tags after p2 delete");
    assert!(
        remaining_tags.is_empty(),
        "all orphan tags should be removed"
    );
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
    p1.plain_text =
        "这是一篇关于异步 Rust 与 Typst 排版和 <script>alert(1)</script> & 安全测试的文章。"
            .to_string();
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
    assert!(
        search_published_posts(&pool, "   ", 10)
            .await
            .unwrap()
            .is_empty()
    );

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
    assert!(
        xss_hits[0]
            .snippet_html
            .contains("<mark>&lt;script&gt;</mark>")
    );
    assert!(!xss_hits[0].snippet_html.contains("<script>"));
    assert!(xss_hits[0].snippet_html.contains("&amp;"));

    // Entity integrity: searching "amp" must not corrupt escaped '&amp;' into '&<mark>amp</mark>;'.
    let amp_snippet = build_search_snippet("Tom & Jerry", "", "amp");
    assert_eq!(amp_snippet, "Tom &amp; Jerry");

    // Backfill search index restores missing FTS rows and empty plain_text.
    sqlx::query("DELETE FROM posts_fts")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE posts SET plain_text = '', rendered_html = '<p>BackfilledMagic</p>' WHERE id = ?",
    )
    .bind(created1.post.id)
    .execute(&pool)
    .await
    .unwrap();

    let backfilled =
        backfill_search_index(&pool, |html| html.replace("<p>", "").replace("</p>", ""))
            .await
            .expect("backfill_search_index");
    assert_eq!(backfilled, 5);

    let bf_hits = search_published_posts(&pool, "BackfilledMagic", 10)
        .await
        .expect("search backfilled");
    assert_eq!(bf_hits.len(), 1);
    assert_eq!(bf_hits[0].slug, "typst-guide");

    // Deleting a post removes it from posts_fts.
    delete_post(&pool, created1.post.id)
        .await
        .expect("delete p1");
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
    create_post(&pool, &future_input)
        .await
        .expect("create future");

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

    assert!(
        get_published_post_by_slug(&pool, "future-post")
            .await
            .unwrap()
            .is_none()
    );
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

    assert!(
        search_published_posts(&pool, "ScheduledFutureToken", 10)
            .await
            .unwrap()
            .is_empty()
    );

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
    create_post(&pool, &pinned_old)
        .await
        .expect("create pinned");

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

    let mut page_draft = sample_new_post("draft-page", "Draft Page", "", "draft", None, &[]);
    page_draft.kind = "page".to_string();
    create_post(&pool, &page_draft)
        .await
        .expect("create draft page");

    let mut page_future = sample_new_post(
        "future-page",
        "Future Page",
        "",
        "published",
        Some("2099-01-01T00:00:00Z"),
        &[],
    );
    page_future.kind = "page".to_string();
    create_post(&pool, &page_future)
        .await
        .expect("create future page");

    // Published posts list excludes pages and orders pinned first.
    let (items, total) = list_published_post_summaries(&pool, 1, 10, None)
        .await
        .unwrap();
    assert_eq!(total, 2);
    assert_eq!(items[0].post.slug, "pinned-old");
    assert_eq!(items[0].post.pinned, 1);
    assert_eq!(items[1].post.slug, "regular-new");

    // Page lookups vs post lookups are strictly separated by kind.
    assert!(
        get_published_post_by_slug(&pool, "about")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        get_published_page_by_slug(&pool, "pinned-old")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        get_published_page_by_slug(&pool, "about")
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        get_published_page_by_slug(&pool, "draft-page")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        get_published_page_by_slug(&pool, "future-page")
            .await
            .unwrap()
            .is_none()
    );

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

    let mut initial = sample_new_post("rev-post", "Title 0", "Summary 0", "draft", None, &[]);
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
    assert!(
        list_post_revisions(&pool, post_id, 50)
            .await
            .unwrap()
            .is_empty()
    );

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
    assert!(
        get_post_revision(&pool, post_id + 999, revs[0].id)
            .await
            .unwrap()
            .is_none()
    );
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

    assert!(
        get_valid_preview_token(&pool, "expired-tok")
            .await
            .unwrap()
            .is_none()
    );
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

    let revoked = delete_preview_tokens_for_post(&pool, post_id)
        .await
        .unwrap();
    assert_eq!(revoked, 2);
    assert!(
        list_valid_preview_tokens_for_post(&pool, post_id)
            .await
            .unwrap()
            .is_empty()
    );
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
