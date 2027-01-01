mod common;

use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header::CACHE_CONTROL;
use axum::http::header::CONTENT_TYPE;
use axum::http::header::ETAG;
use axum::http::header::IF_MODIFIED_SINCE;
use axum::http::header::IF_NONE_MATCH;
use axum::http::header::LAST_MODIFIED;
use serde_json::Value;
use serde_json::json;

use common::*;

#[tokio::test]
async fn test_static_healthz_404_and_askama_xss_safety() {
    let (_dir, _cfg, _state, app) = setup_app().await;

    // /healthz
    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/healthz", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let health: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(health["status"], "ok");

    // /admin & SPA sub-route
    for path in ["/admin", "/admin/", "/admin/posts/editor"] {
        let (status, headers, body) =
            send_req(&app, empty_req(Method::GET, path, None, false)).await;
        assert_eq!(status, StatusCode::OK, "failed on {path}");
        let ct = headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            ct.contains("text/html"),
            "expected html for {path}, got {ct}"
        );
        let html = String::from_utf8(body).unwrap();
        assert!(html.contains("/static/admin/admin.js"));
    }

    // /static/admin/admin.js
    let (status, headers, body) = send_req(
        &app,
        empty_req(Method::GET, "/static/admin/admin.js", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let ct = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.contains("javascript"), "expected js mime, got {ct}");
    let js = String::from_utf8(body).unwrap();
    assert!(js.contains("X-Requested-With"));

    // /static/css/blog.css
    let (status, headers, body) = send_req(
        &app,
        empty_req(Method::GET, "/static/css/blog.css", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let ct = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.contains("text/css"), "expected css mime, got {ct}");
    assert!(!body.is_empty());

    // 404 fallback (HTML for pages, JSON for /api/*)
    let (status, headers, body) = send_req(
        &app,
        empty_req(Method::GET, "/nonexistent-route-404", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let ct = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.contains("text/html"));
    assert!(String::from_utf8(body).unwrap().contains("404"));

    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/nonexistent-endpoint", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let err_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(err_json["error"], "Not found");

    // Askama auto-escaping XSS check on post title, summary, and tag
    let cookie = login_admin(&app).await;
    let xss_title = r#"XSS <script>alert("pwn")</script> Test"#;
    let xss_summary = r#"<img src=x onerror=alert(1)>"#;
    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": xss_title,
                "slug": "xss-safety-check",
                "summary": xss_summary,
                "source_typ": "= Safe Body\n\nPlain text.",
                "status": "published",
                "allow_pdf": false,
                "tags": ["<b>boldtag</b>"]
            }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "create xss post failed: {}",
        String::from_utf8_lossy(&body)
    );

    // Check `/` and `/posts/xss-safety-check` escape HTML tags in metadata
    for path in ["/", "/posts/xss-safety-check"] {
        let (status, _, body) = send_req(&app, empty_req(Method::GET, path, None, false)).await;
        assert_eq!(status, StatusCode::OK);
        let html = String::from_utf8(body).unwrap();
        assert!(
            !html.contains(r#"<script>alert("pwn")</script>"#),
            "unescaped script tag found on {path}"
        );
        assert!(
            html.contains("&lt;script&gt;") || html.contains("&#60;script&#62;"),
            "expected escaped script tag on {path}"
        );
        assert!(
            !html.contains(r#"<img src=x onerror=alert(1)>"#),
            "unescaped img xss found on {path}"
        );
        assert!(
            !html.contains("<b>boldtag</b>"),
            "unescaped tag name found on {path}"
        );
    }

    // Check `/rss.xml` escapes XML entities properly
    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/rss.xml", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let rss_xml = String::from_utf8(body).unwrap();
    assert!(!rss_xml.contains(r#"<script>alert("pwn")</script>"#));
    assert!(rss_xml.contains("&lt;script&gt;"));

    // Check allow_pdf = false returns 404 on /posts/xss-safety-check/pdf
    let (status, _, _) = send_req(
        &app,
        empty_req(Method::GET, "/posts/xss-safety-check/pdf", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_titles_seo_sitemap_robots_and_enhanced_rss() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    // Configure deterministic site_url (also exercises site_cache invalidation)
    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::PUT,
            "/api/admin/settings",
            Some(&cookie),
            true,
            json!({
                "site_title": "TyPress",
                "site_subtitle": "Default site subtitle",
                "site_url": "https://blog.typress.test/",
                "author_name": "Saul",
                "pdf_allowed_image_hosts": "img.saulchen.com",
                "uploader_config": {}
            }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "settings update failed: {}",
        String::from_utf8_lossy(&body)
    );

    // Create a published post with summary, tags, and `]]>` in body to verify RSS CDATA escaping
    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "SEO Deep Dive",
                "slug": "seo-deep-dive",
                "summary": "Custom SEO summary for post detail page.",
                "source_typ": "= Overview\n\nBody text with CDATA token `]]>` inside code.\n",
                "status": "published",
                "allow_pdf": true,
                "tags": ["RustLang", "Web Perf"]
            }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "create published post failed: {}",
        String::from_utf8_lossy(&body)
    );

    // Create a draft post that must be excluded from sitemap and RSS
    let (status, _, _) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Hidden Draft Post",
                "slug": "hidden-draft-post",
                "summary": "Should not leak.",
                "source_typ": "= Draft\n\nSecret.",
                "status": "draft",
                "allow_pdf": false,
                "tags": ["DraftOnlyTag"]
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // 1. Verify single <title> (no duplicate `· TyPress`) and SEO meta tags on every route
    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let home_html = String::from_utf8(body).unwrap();
    assert_eq!(extract_html_title(&home_html), "TyPress");
    assert!(!home_html.contains("· TyPress · TyPress"));
    assert!(home_html.contains(r#"<meta name="description" content="Default site subtitle">"#));
    assert!(home_html.contains(r#"<link rel="canonical" href="https://blog.typress.test/">"#));
    assert!(home_html.contains(r#"<meta property="og:title" content="TyPress">"#));
    assert!(home_html.contains(r#"<meta property="og:type" content="website">"#));
    assert!(home_html.contains(r#"<meta property="og:site_name" content="TyPress">"#));

    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/posts/seo-deep-dive", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let post_html = String::from_utf8(body).unwrap();
    assert_eq!(extract_html_title(&post_html), "SEO Deep Dive · TyPress");
    assert!(post_html.contains(
        r#"<meta name="description" content="Custom SEO summary for post detail page.">"#
    ));
    assert!(post_html.contains(
        r#"<link rel="canonical" href="https://blog.typress.test/posts/seo-deep-dive">"#
    ));
    assert!(post_html.contains(r#"<meta property="og:title" content="SEO Deep Dive">"#));
    assert!(post_html.contains(r#"<meta property="og:type" content="article">"#));
    assert!(post_html.contains(
        r#"<meta property="og:description" content="Custom SEO summary for post detail page.">"#
    ));
    assert!(post_html.contains(
        r#"<meta property="og:url" content="https://blog.typress.test/posts/seo-deep-dive">"#
    ));

    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/archives", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let archives_html = String::from_utf8(body).unwrap();
    assert_eq!(extract_html_title(&archives_html), "归档 · TyPress");
    assert!(
        archives_html
            .contains(r#"<link rel="canonical" href="https://blog.typress.test/archives">"#)
    );

    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/tags", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let tags_html = String::from_utf8(body).unwrap();
    assert_eq!(extract_html_title(&tags_html), "标签 · TyPress");
    assert!(tags_html.contains(r#"<link rel="canonical" href="https://blog.typress.test/tags">"#));

    let (status, _, body) =
        send_req(&app, empty_req(Method::GET, "/tags/web-perf", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let tag_detail_html = String::from_utf8(body).unwrap();
    assert_eq!(extract_html_title(&tag_detail_html), "# Web Perf · TyPress");
    assert!(
        tag_detail_html
            .contains(r#"<link rel="canonical" href="https://blog.typress.test/tags/web-perf">"#)
    );

    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/this-page-does-not-exist", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let not_found_html = String::from_utf8(body).unwrap();
    assert_eq!(
        extract_html_title(&not_found_html),
        "404 Not Found · TyPress"
    );
    assert!(!not_found_html.contains(r#"rel="canonical""#));

    // 2. GET /sitemap.xml
    let (status, headers, body) =
        send_req(&app, empty_req(Method::GET, "/sitemap.xml", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let ct = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        ct.contains("application/xml"),
        "unexpected sitemap content-type: {ct}"
    );
    let sitemap = String::from_utf8(body).unwrap();
    assert!(sitemap.contains(r#"<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">"#));
    assert!(sitemap.contains("<loc>https://blog.typress.test/</loc>"));
    assert!(sitemap.contains("<loc>https://blog.typress.test/archives</loc>"));
    assert!(sitemap.contains("<loc>https://blog.typress.test/tags</loc>"));
    assert!(sitemap.contains("<loc>https://blog.typress.test/posts/seo-deep-dive</loc>"));
    assert!(sitemap.contains("<lastmod>"));
    assert!(sitemap.contains("<loc>https://blog.typress.test/tags/rustlang</loc>"));
    assert!(sitemap.contains("<loc>https://blog.typress.test/tags/web-perf</loc>"));
    assert!(
        !sitemap.contains("hidden-draft-post"),
        "draft must not appear in sitemap.xml"
    );
    assert!(
        !sitemap.contains("draftonlytag"),
        "draft-only tag must not appear in sitemap.xml"
    );

    // 3. GET /robots.txt
    let (status, headers, body) =
        send_req(&app, empty_req(Method::GET, "/robots.txt", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let ct = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        ct.contains("text/plain"),
        "unexpected robots.txt content-type: {ct}"
    );
    let robots = String::from_utf8(body).unwrap();
    assert!(robots.contains("User-agent: *"));
    assert!(robots.contains("Allow: /"));
    assert!(robots.contains("Disallow: /admin"));
    assert!(robots.contains("Disallow: /api/"));
    assert!(robots.contains("Sitemap: https://blog.typress.test/sitemap.xml"));

    // 4. Enhanced /rss.xml (atom:link, category, content:encoded with CDATA escaping)
    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/rss.xml", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let rss = String::from_utf8(body).unwrap();
    assert!(rss.contains(r#"<atom:link href="https://blog.typress.test/rss.xml" rel="self" type="application/rss+xml" />"#));
    assert!(rss.contains("<category>RustLang</category>"));
    assert!(rss.contains("<category>Web Perf</category>"));
    assert!(rss.contains("<content:encoded><![CDATA["));
    assert!(
        rss.contains("]]]]><![CDATA[>"),
        "RSS CDATA must escape embedded `]]>` sequences safely"
    );
    assert!(!rss.contains("hidden-draft-post"));
}

#[tokio::test]
async fn test_post_detail_etag_reading_stats_prev_next_and_security_headers() {
    let (_dir, _cfg, state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    // Anchor the seeded welcome post earlier than our deterministic 2026-03-* posts
    sqlx::query("UPDATE posts SET published_at = ? WHERE slug = 'welcome-to-typress'")
        .bind("2025-01-01T00:00:00Z")
        .execute(&state.pool)
        .await
        .unwrap();

    // Create 3 published posts + 1 draft between them with deterministic published_at timestamps
    for (slug, title, status_str, source_typ, ts) in [
        (
            "nav-alpha",
            "Alpha Older Post",
            "published",
            "= Alpha\n\nOlder content.",
            "2026-03-01T00:00:00Z",
        ),
        (
            "nav-beta",
            "Beta Middle Post",
            "published",
            "= Beta\n\n使用 Rust 和 Typst 编写高质量文章，支持代码复制按钮。\n\n```rust\nfn main() { println!(\"hi\"); }\n```\n",
            "2026-03-02T00:00:00Z",
        ),
        (
            "nav-draft-gap",
            "Draft Between Beta And Gamma",
            "draft",
            "= Draft\n\nHidden.",
            "2026-03-02T12:00:00Z",
        ),
        (
            "nav-gamma",
            "Gamma Newer Post",
            "published",
            "= Gamma\n\nNewer content.",
            "2026-03-03T00:00:00Z",
        ),
    ] {
        let (st, _, b) = send_req(
            &app,
            json_req(
                Method::POST,
                "/api/admin/posts",
                Some(&cookie),
                true,
                json!({
                    "title": title,
                    "slug": slug,
                    "summary": format!("Summary for {slug}"),
                    "source_typ": source_typ,
                    "status": status_str,
                    "allow_pdf": true,
                    "tags": []
                }),
            ),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::CREATED,
            "failed creating {slug}: {}",
            String::from_utf8_lossy(&b)
        );
        let created: Value = serde_json::from_slice(&b).unwrap();
        let id = created["id"].as_i64().unwrap();
        sqlx::query("UPDATE posts SET published_at = ? WHERE id = ?")
            .bind(ts)
            .bind(id)
            .execute(&state.pool)
            .await
            .unwrap();
    }

    // Check security headers across HTML, API, static, and text routes
    for path in [
        "/",
        "/posts/nav-beta",
        "/api/auth/me",
        "/static/css/blog.css",
        "/robots.txt",
    ] {
        let (st, headers, _) = send_req(&app, empty_req(Method::GET, path, None, false)).await;
        assert_eq!(st, StatusCode::OK, "expected 200 on {path}");
        assert_security_headers(&headers, path);
    }

    // Inspect middle post `/posts/nav-beta`
    let (status, headers, body) =
        send_req(&app, empty_req(Method::GET, "/posts/nav-beta", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let etag = headers
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .expect("post detail HTML must include ETag")
        .to_string();
    assert!(etag.starts_with('"') && etag.ends_with('"'));
    assert_eq!(
        headers.get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
        Some("public, max-age=60, must-revalidate")
    );

    let html = String::from_utf8(body).unwrap();
    // Reading stats + code copy button script
    assert!(
        html.contains(" 字</span>"),
        "expected word count in post detail"
    );
    assert!(
        html.contains("约 1 分钟阅读"),
        "expected reading time in post detail"
    );
    assert!(
        html.contains("code-copy-btn"),
        "expected code copy button script"
    );

    // Prev / Next navigation links (skipping draft)
    assert!(
        html.contains(r#"class="post-nav-card post-nav-prev" href="/posts/nav-alpha" rel="prev""#),
        "expected prev link to nav-alpha"
    );
    assert!(html.contains("Alpha Older Post"));
    assert!(
        html.contains(r#"class="post-nav-card post-nav-next" href="/posts/nav-gamma" rel="next""#),
        "expected next link to nav-gamma"
    );
    assert!(html.contains("Gamma Newer Post"));
    assert!(
        !html.contains("nav-draft-gap"),
        "draft must never appear in prev/next nav"
    );

    // Conditional request with exact ETag -> 304 Not Modified
    let cond_req = Request::builder()
        .method(Method::GET)
        .uri("/posts/nav-beta")
        .header(IF_NONE_MATCH, &etag)
        .body(Body::empty())
        .unwrap();
    let (status, cond_headers, cond_body) = send_req(&app, cond_req).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(cond_body.is_empty());
    assert_eq!(
        cond_headers.get(ETAG).and_then(|v| v.to_str().ok()),
        Some(etag.as_str())
    );
    assert_security_headers(&cond_headers, "/posts/nav-beta 304");

    // Weak ETag format also matches -> 304
    let weak_req = Request::builder()
        .method(Method::GET)
        .uri("/posts/nav-beta")
        .header(IF_NONE_MATCH, format!("W/{etag}"))
        .body(Body::empty())
        .unwrap();
    let (status, _, weak_body) = send_req(&app, weak_req).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(weak_body.is_empty());

    // Newest post (`nav-gamma`) has prev=nav-beta and no next card
    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/posts/nav-gamma", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let gamma_html = String::from_utf8(body).unwrap();
    assert!(gamma_html.contains(r#"href="/posts/nav-beta" rel="prev""#));
    assert!(!gamma_html.contains("post-nav-next"));
}

#[tokio::test]
async fn test_static_assets_etag_304_stylesheet_versioning_and_clamped_pagination() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    // 1. Verify `?v=<fingerprint>` stylesheet versioning in rendered HTML
    let expected_ver = typress::routes::static_assets::assets_fingerprint();
    assert_eq!(expected_ver.len(), 12);

    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let home_html = String::from_utf8(body).unwrap();
    let versioned_css_href = format!("/static/css/blog.css?v={expected_ver}");
    assert!(
        home_html.contains(&format!(r#"href="{versioned_css_href}""#)),
        "expected versioned stylesheet href {versioned_css_href} in home HTML"
    );

    // 2. Verify static asset ETag + 304 Not Modified on CSS, JS, and /admin
    for asset_path in [
        versioned_css_href.as_str(),
        "/static/admin/admin.js",
        "/admin",
    ] {
        let (status, headers, body) =
            send_req(&app, empty_req(Method::GET, asset_path, None, false)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "asset {asset_path} should return 200"
        );
        assert!(!body.is_empty());
        let etag = headers
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_else(|| panic!("missing ETag on {asset_path}"))
            .to_string();
        assert!(
            etag.starts_with("\"sha256-"),
            "expected sha256 ETag on {asset_path}, got {etag}"
        );

        let cond_req = Request::builder()
            .method(Method::GET)
            .uri(asset_path)
            .header(IF_NONE_MATCH, &etag)
            .body(Body::empty())
            .unwrap();
        let (status, cond_headers, cond_body) = send_req(&app, cond_req).await;
        assert_eq!(
            status,
            StatusCode::NOT_MODIFIED,
            "expected 304 on {asset_path}"
        );
        assert!(cond_body.is_empty());
        assert_eq!(
            cond_headers.get(ETAG).and_then(|v| v.to_str().ok()),
            Some(etag.as_str())
        );
    }

    // 3. Out-of-range pagination returns clamped last page posts rather than an empty list
    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/?page=99", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let page99_html = String::from_utf8(body).unwrap();
    assert!(
        page99_html.contains("/posts/welcome-to-typress"),
        "GET /?page=99 must return clamped page posts"
    );
    assert!(
        !page99_html.contains("暂无已发布文章"),
        "GET /?page=99 must not render empty state when published posts exist"
    );

    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/tags/typst?page=99", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let tag_page99_html = String::from_utf8(body).unwrap();
    assert!(tag_page99_html.contains("/posts/welcome-to-typress"));
    assert!(!tag_page99_html.contains("此标签下暂无文章"));

    // Admin API list_posts also clamps out-of-range page and omits heavy body columns
    let (status, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            "/api/admin/posts?page=99&per_page=10",
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let list_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(list_json["page"], 1);
    assert_eq!(list_json["total_pages"], 1);
    let items = list_json["items"].as_array().unwrap();
    assert!(
        !items.is_empty(),
        "clamped admin post list must not be empty"
    );
    assert!(
        items[0].get("source_typ").is_none() && items[0].get("rendered_html").is_none(),
        "list_post_summaries must not include heavy source_typ/rendered_html fields"
    );
}

#[tokio::test]
async fn test_full_text_search_fts5_cjk_fallback_exclusions_and_xss_safety() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    // 1. Published post with English body, Chinese >=3 char & 2-char phrases, and XSS text
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Systems & Consensus Notes",
                "slug": "consensus-notes",
                "summary": "Overview of Raft and Paxos.",
                "source_typ": "= Consensus\n\nWe examine quantum-entanglement-protocol and 分布式共识算法 with 图论 basics.\n\nCode snippet: `<script>alert(\"xss-search\")</script> & <b>matchtoken</b>`.\n",
                "status": "published",
                "kind": "post",
                "allow_pdf": true,
                "tags": ["Distributed"]
            }),
        ),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create post failed: {}",
        String::from_utf8_lossy(&body)
    );

    // 2. Published standalone page
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "关于本站",
                "slug": "about-search",
                "summary": "站点架构说明",
                "source_typ": "= 关于\n\n这是基于 Rust 编写的自托管博客引擎，聚焦简洁排版。\n",
                "status": "published",
                "kind": "page",
                "allow_pdf": true,
                "tags": []
            }),
        ),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create page failed: {}",
        String::from_utf8_lossy(&body)
    );

    // 3. Draft post (must be excluded from search)
    let (st, _, _) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Secret Draft",
                "slug": "secret-draft-search",
                "summary": "Hidden草稿",
                "source_typ": "= Draft\n\nContains secret-draft-needle and 草稿内容.\n",
                "status": "draft",
                "kind": "post"
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // 4. Future scheduled post (must be excluded from search)
    let (st, _, _) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Scheduled Future Article",
                "slug": "future-search-post",
                "summary": "未来计划",
                "source_typ": "= Future\n\nContains future-scheduled-needle and 未来特性.\n",
                "status": "published",
                "kind": "post",
                "published_at": "2099-01-01T00:00:00Z"
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // >=3 char English body search via FTS5
    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            "/api/search?q=quantum-entanglement",
            None,
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let en_res: Value = serde_json::from_slice(&body).unwrap();
    let en_items = en_res["results"].as_array().unwrap();
    assert_eq!(en_items.len(), 1);
    assert_eq!(en_items[0]["slug"], "consensus-notes");
    assert_eq!(en_items[0]["url"], "/posts/consensus-notes");
    assert_eq!(en_items[0]["kind"], "post");
    assert_eq!(en_items[0]["kind_label"], "文章");
    assert!(
        en_items[0]["snippet_html"]
            .as_str()
            .unwrap()
            .contains("<mark>quantum-entanglement</mark>"),
        "expected highlighted snippet: {}",
        en_items[0]["snippet_html"]
    );

    // >=3 char Chinese body search via FTS5
    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            "/api/search?q=%E5%88%86%E5%B8%83%E5%BC%8F%E5%85%B1%E8%AF%86",
            None,
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let zh_res: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(zh_res["results"].as_array().unwrap().len(), 1);
    assert_eq!(zh_res["results"][0]["slug"], "consensus-notes");
    assert!(
        zh_res["results"][0]["snippet_html"]
            .as_str()
            .unwrap()
            .contains("<mark>分布式共识</mark>")
    );

    // 2-char Chinese search via LIKE fallback ("图论")
    let (st, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/search?q=%E5%9B%BE%E8%AE%BA", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let zh2_res: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(zh2_res["results"].as_array().unwrap().len(), 1);
    assert_eq!(zh2_res["results"][0]["slug"], "consensus-notes");
    assert!(
        zh2_res["results"][0]["snippet_html"]
            .as_str()
            .unwrap()
            .contains("<mark>图论</mark>")
    );

    // 1-char Chinese search via LIKE fallback ("架" matches standalone page "站点架构说明")
    let (st, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/search?q=%E6%9E%B6", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let zh1_res: Value = serde_json::from_slice(&body).unwrap();
    let zh1_items = zh1_res["results"].as_array().unwrap();
    assert!(
        zh1_items.iter().any(|r| r["slug"] == "about-search"
            && r["kind"] == "page"
            && r["url"] == "/about-search"
            && r["kind_label"] == "页面"),
        "1-char Chinese LIKE fallback must find standalone page: {zh1_res}"
    );

    // Draft & future scheduled posts MUST be excluded (both >=3 char FTS5 and 2-char LIKE)
    for forbidden_q in [
        "secret-draft-needle",
        "%E8%8D%89%E7%A8%BF", // 草稿
        "future-scheduled-needle",
        "%E6%9C%AA%E6%9D%A5", // 未来
    ] {
        let (st, _, body) = send_req(
            &app,
            empty_req(
                Method::GET,
                &format!("/api/search?q={forbidden_q}"),
                None,
                false,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let res: Value = serde_json::from_slice(&body).unwrap();
        assert!(
            res["results"].as_array().unwrap().is_empty(),
            "draft/scheduled query {forbidden_q} leaked results: {res}"
        );
    }

    // XSS-safe snippet_html in both JSON API and SSR `/search`
    let (st, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/search?q=matchtoken", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let xss_res: Value = serde_json::from_slice(&body).unwrap();
    let snippet = xss_res["results"][0]["snippet_html"].as_str().unwrap();
    assert!(
        snippet.contains("<mark>matchtoken</mark>"),
        "got: {snippet}"
    );
    assert!(
        !snippet.contains("<script>") && !snippet.contains("<b>"),
        "unescaped HTML tags leaked into snippet_html: {snippet}"
    );
    assert!(
        snippet.contains("&lt;script&gt;") && snippet.contains("&lt;b&gt;"),
        "expected HTML-escaped tags in snippet_html: {snippet}"
    );

    // Searching directly for `<script>` must highlight escaped `&lt;script&gt;` without emitting raw `<script>`
    let (st, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/search?q=%3Cscript%3E", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let search_html = String::from_utf8(body).unwrap();
    assert!(
        search_html.contains("<mark>&lt;script&gt;</mark>"),
        "expected escaped mark in SSR search"
    );
    assert!(!search_html.contains(r#"<script>alert("xss-search")</script>"#));

    // SSR /search empty state & valid query & home modal wiring
    let (st, _, body) = send_req(&app, empty_req(Method::GET, "/search", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        String::from_utf8(body)
            .unwrap()
            .contains("输入关键词开始搜索")
    );

    let (st, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/search?q=quantum-entanglement", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ssr_hit = String::from_utf8(body).unwrap();
    assert!(
        ssr_hit.contains("Systems &amp; Consensus Notes")
            || ssr_hit.contains("Systems &#38; Consensus Notes"),
        "expected escaped title in SSR search output"
    );
    assert!(ssr_hit.contains("<mark>quantum-entanglement</mark>"));

    let (st, _, body) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let home = String::from_utf8(body).unwrap();
    assert!(home.contains(r#"id="search-trigger""#));
    assert!(home.contains(r#"id="search-modal""#));
}

#[tokio::test]
async fn test_mobile_adaptation_markup_and_styles() {
    let (_dir, _cfg, _state, app) = setup_app().await;

    // 1. Public home HTML includes viewport-fit=cover and mobile hamburger nav markup
    let (st, _, home_body) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let home_html = String::from_utf8(home_body).unwrap();
    assert!(home_html.contains("viewport-fit=cover"));
    assert!(home_html.contains("id=\"mobile-nav-toggle\""));
    assert!(home_html.contains("id=\"mobile-nav-panel\""));
    assert!(home_html.contains("id=\"mobile-nav-backdrop\""));

    // 2. Admin SPA HTML includes viewport-fit=cover and ?v= asset cache-busting
    let ver = typress::routes::static_assets::assets_fingerprint();
    let (st, _, admin_body) = send_req(&app, empty_req(Method::GET, "/admin", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let admin_html = String::from_utf8(admin_body).unwrap();
    assert!(admin_html.contains("viewport-fit=cover"));
    assert!(admin_html.contains(&format!("/static/css/blog.css?v={ver}")));
    assert!(admin_html.contains(&format!("/static/admin/admin.css?v={ver}")));
    assert!(admin_html.contains(&format!("/static/admin/theme-init.js?v={ver}")));
    assert!(admin_html.contains(&format!("/static/admin/admin.js?v={ver}")));

    // 3. Public CSS includes safe-area insets and mobile nav panel rules
    let (st, _, blog_css_body) = send_req(
        &app,
        empty_req(Method::GET, "/static/css/blog.css", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let blog_css = String::from_utf8(blog_css_body).unwrap();
    assert!(blog_css.contains("safe-area-inset-"));
    assert!(blog_css.contains(".mobile-nav-panel"));

    // 4. Admin CSS includes <=640px responsive rules, cards view, and safe-area support
    let (st, _, admin_css_body) = send_req(
        &app,
        empty_req(Method::GET, "/static/admin/admin.css", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_css = String::from_utf8(admin_css_body).unwrap();
    assert!(admin_css.contains("@media (max-width: 640px)"));
    assert!(admin_css.contains(".posts-cards"));
    assert!(admin_css.contains(".admin-mobile-topbar"));
    assert!(admin_css.contains(".diff-lineno-single"));
    assert!(admin_css.contains("flex: 0 0 auto;"));
}

#[tokio::test]
async fn test_public_caching_last_modified_immutable_compression_and_page_cache() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;
    let ver = typress::routes::static_assets::assets_fingerprint();

    // 1. Static assets with matching ?v=<fingerprint> return immutable long-term cache; without ?v= return 1-day cache.
    let (st, imm_headers, _) = send_req(
        &app,
        empty_req(
            Method::GET,
            &format!("/static/css/blog.css?v={ver}"),
            None,
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        imm_headers.get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
        Some("public, max-age=31536000, immutable")
    );

    let (st, plain_headers, _) = send_req(
        &app,
        empty_req(Method::GET, "/static/css/blog.css", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        plain_headers
            .get(CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("public, max-age=86400")
    );

    // 2. Post detail exposes Last-Modified and honors If-Modified-Since -> 304 Not Modified.
    let (st, headers, _) = send_req(
        &app,
        empty_req(Method::GET, "/posts/welcome-to-typress", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let last_mod = headers
        .get(LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .expect("post detail must include Last-Modified")
        .to_string();
    let ims_req = Request::builder()
        .method(Method::GET)
        .uri("/posts/welcome-to-typress")
        .header(IF_MODIFIED_SINCE, &last_mod)
        .body(Body::empty())
        .unwrap();
    let (st, _, ims_body) = send_req(&app, ims_req).await;
    assert_eq!(st, StatusCode::NOT_MODIFIED);
    assert!(ims_body.is_empty());

    // 3. Public listing & feed endpoints return ETag + Cache-Control and honor 304.
    for (path, expected_cc) in [
        ("/", "public, max-age=60, must-revalidate"),
        ("/archives", "public, max-age=60, must-revalidate"),
        ("/tags", "public, max-age=60, must-revalidate"),
        ("/rss.xml", "public, max-age=300, must-revalidate"),
        ("/sitemap.xml", "public, max-age=300"),
    ] {
        let (st, h, _) = send_req(&app, empty_req(Method::GET, path, None, false)).await;
        assert_eq!(st, StatusCode::OK, "expected 200 on {path}");
        assert_eq!(
            h.get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some(expected_cc),
            "unexpected Cache-Control on {path}"
        );
        let etag = h
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_else(|| panic!("missing ETag on {path}"))
            .to_string();
        let req304 = Request::builder()
            .method(Method::GET)
            .uri(path)
            .header(IF_NONE_MATCH, &etag)
            .body(Body::empty())
            .unwrap();
        let (st304, _, body304) = send_req(&app, req304).await;
        assert_eq!(st304, StatusCode::NOT_MODIFIED, "expected 304 on {path}");
        assert!(body304.is_empty());
    }

    // 4. Compression supports Brotli (br) and Zstd (zstd).
    for enc in ["br", "zstd"] {
        let req = Request::builder()
            .method(Method::GET)
            .uri("/static/css/blog.css")
            .header("accept-encoding", enc)
            .body(Body::empty())
            .unwrap();
        let (st, h, body) = send_req(&app, req).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            h.get("content-encoding").and_then(|v| v.to_str().ok()),
            Some(enc),
            "expected content-encoding: {enc}"
        );
        assert!(!body.is_empty());
    }

    // 5. Hot PageCache serves cached home HTML and invalidates immediately on post creation.
    let (st, h1, body1) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let etag1 = h1
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .unwrap()
        .to_string();
    assert!(!String::from_utf8_lossy(&body1).contains("Cache Bust Marker Post"));

    let (st, _, _) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Cache Bust Marker Post",
                "slug": "cache-bust-marker",
                "source_typ": "Fresh content.",
                "status": "published"
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, h2, body2) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let etag2 = h2
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .unwrap()
        .to_string();
    assert_ne!(etag1, etag2);
    assert!(String::from_utf8_lossy(&body2).contains("Cache Bust Marker Post"));
}
