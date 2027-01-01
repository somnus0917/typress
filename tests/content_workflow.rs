mod common;

use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header::CACHE_CONTROL;
use axum::http::header::CONTENT_TYPE;
use axum::http::header::ETAG;
use axum::http::header::IF_NONE_MATCH;
use axum::http::header::SET_COOKIE;
use serde_json::Value;
use serde_json::json;
use std::time::Duration;
use typress::DEFAULT_GLOBAL_TEMPLATE;
use typress::db::queries;
use typress::uploader::MASKED_SECRET;
use typress::uploader::UploaderConfig;

use common::*;

#[tokio::test]
async fn test_full_closed_loop_workflow() {
    let (_dir, cfg, state, app) = setup_app().await;

    // 1. Login & verify /api/auth/me
    let cookie = login_admin(&app).await;
    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/auth/me", Some(&cookie), false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let me: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(me["authenticated"], true);
    assert_eq!(me["username"], TEST_ADMIN_USER);

    // 2. Create draft post
    let slug = "quantum-typst-guide";
    let post_source = r#"= Introduction

Welcome to our deep dive on $E = m c^2$.

== Visual Diagram

#pic("https://img.saulchen.com/file/demo-diagram.png", alt: "Architecture diagram", caption: [System overview])

== Callout Note

#callout(kind: "tip", title: "Pro Tip")[
  Typst compiles to both semantic HTML and paged PDF.
]
"#;

    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Quantum Typst Guide",
                "slug": slug,
                "summary": "A complete guide to MathML and remote images in TyPress.",
                "source_typ": post_source,
                "status": "draft",
                "allow_pdf": true,
                "tags": ["Rust", "Typst Guide"]
            }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "create draft failed: {}",
        String::from_utf8_lossy(&body)
    );
    let created: Value = serde_json::from_slice(&body).unwrap();
    let post_id = created["id"].as_i64().expect("created post id");
    assert_eq!(created["slug"], slug);

    // Draft must NOT appear on `/`, `/posts/{slug}`, `/archives`, or `/rss.xml`
    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let home_html = String::from_utf8(body).unwrap();
    assert!(
        !home_html.contains("Quantum Typst Guide"),
        "draft must not appear on /"
    );

    let (status, _, _) = send_req(
        &app,
        empty_req(Method::GET, &format!("/posts/{slug}"), None, false),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "draft must 404 on /posts/{slug}"
    );

    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/rss.xml", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !String::from_utf8(body)
            .unwrap()
            .contains("Quantum Typst Guide")
    );

    // 3. Publish the post via PUT /api/admin/posts/{id}
    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::PUT,
            &format!("/api/admin/posts/{post_id}"),
            Some(&cookie),
            true,
            json!({
                "title": "Quantum Typst Guide",
                "slug": slug,
                "summary": "A complete guide to MathML and remote images in TyPress.",
                "source_typ": post_source,
                "status": "published",
                "allow_pdf": true,
                "tags": ["Rust", "Typst Guide"]
            }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "publish failed: {}",
        String::from_utf8_lossy(&body)
    );

    // Verify `/`
    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let home_html = String::from_utf8(body).unwrap();
    assert!(home_html.contains("Quantum Typst Guide"));
    assert!(home_html.contains(&format!("/posts/{slug}")));

    // Verify `/posts/{slug}`: HTML + TOC + MathML + external <img> without base64
    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, &format!("/posts/{slug}"), None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let post_html = String::from_utf8(body).unwrap();
    assert!(post_html.contains("Quantum Typst Guide"));
    assert!(post_html.contains("toc-sidebar"), "expected TOC sidebar");
    assert!(
        post_html.contains("#h-introduction"),
        "expected TOC anchor #h-introduction"
    );
    assert!(
        post_html.contains("#h-visual-diagram"),
        "expected TOC anchor #h-visual-diagram"
    );
    assert!(post_html.contains("<math"), "expected native MathML <math>");
    assert!(
        post_html.contains(r#"src="https://img.saulchen.com/file/demo-diagram.png""#),
        "expected native external <img> src"
    );
    assert!(
        !post_html.contains("data:image"),
        "HTML output must NOT embed base64 images"
    );

    // Verify `/archives`
    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/archives", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        String::from_utf8(body)
            .unwrap()
            .contains("Quantum Typst Guide")
    );

    // Verify `/tags` and `/tags/{slug}`
    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/tags", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let tags_html = String::from_utf8(body).unwrap();
    assert!(tags_html.contains("Rust"));
    assert!(tags_html.contains("Typst Guide"));

    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/tags/rust", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        String::from_utf8(body)
            .unwrap()
            .contains("Quantum Typst Guide")
    );

    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/tags/typst-guide", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        String::from_utf8(body)
            .unwrap()
            .contains("Quantum Typst Guide")
    );

    // Verify `/rss.xml` and `/feed.xml`
    for feed_path in ["/rss.xml", "/feed.xml"] {
        let (status, headers, body) =
            send_req(&app, empty_req(Method::GET, feed_path, None, false)).await;
        assert_eq!(status, StatusCode::OK, "feed {feed_path} failed");
        let ct = headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            ct.contains("application/rss+xml"),
            "unexpected content-type for {feed_path}: {ct}"
        );
        let xml = String::from_utf8(body).unwrap();
        assert!(xml.contains("<rss version=\"2.0\""));
        assert!(xml.contains("xmlns:content=\"http://purl.org/rss/1.0/modules/content/\""));
        assert!(xml.contains("xmlns:atom=\"http://www.w3.org/2005/Atom\""));
        assert!(xml.contains("<atom:link "));
        assert!(xml.contains("rel=\"self\" type=\"application/rss+xml\""));
        assert!(xml.contains("<title>Quantum Typst Guide</title>"));
        assert!(xml.contains("<category>Rust</category>"));
        assert!(xml.contains("<category>Typst Guide</category>"));
        assert!(xml.contains("<content:encoded><![CDATA["));
        assert!(xml.contains(&format!("/posts/{slug}</link>")));
    }

    // 4. POST /api/admin/preview (valid HTML + TOC, and syntax error with line offset)
    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/preview",
            Some(&cookie),
            true,
            json!({
                "title": "Preview Demo",
                "source_typ": "= Heading One\n\nMath: $a^2 + b^2 = c^2$\n",
                "template_code": null
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let preview_ok: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(preview_ok["ok"], true);
    assert!(preview_ok["html"].as_str().unwrap().contains("<math"));
    assert_eq!(preview_ok["toc"][0]["id"], "h-heading-one");
    assert_eq!(preview_ok["toc"][0]["text"], "Heading One");

    // Error on line 3 of post.typ (verifying MAIN_HEADER_LINES=1 offset subtraction)
    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/preview",
            Some(&cookie),
            true,
            json!({
                "title": "Broken Preview",
                "source_typ": "= Line One\n\n#nonexistent_symbol_abc\n",
                "template_code": null
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let preview_err: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(preview_err["ok"], false);
    let diags = preview_err["diagnostics"].as_array().unwrap();
    let err_diag = diags
        .iter()
        .find(|d| d["severity"] == "error")
        .expect("expected error diagnostic");
    assert_eq!(err_diag["file"], "post.typ");
    assert_eq!(err_diag["line"], 3, "line offset mismatch: {err_diag:?}");

    // 5. POST /api/admin/preview/pdf and GET /posts/{slug}/pdf (ETag + 304)
    let (status, headers, pdf_preview_bytes) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/preview/pdf",
            Some(&cookie),
            true,
            json!({
                "title": "PDF Preview",
                "source_typ": "= PDF Preview\n\nEquation $x^2 + y^2 = r^2$.\n",
                "template_code": null
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("application/pdf")
    );
    assert!(
        pdf_preview_bytes.starts_with(b"%PDF-"),
        "preview PDF must start with %PDF-"
    );

    let (status, headers, post_pdf_bytes) = send_req(
        &app,
        empty_req(Method::GET, &format!("/posts/{slug}/pdf"), None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("application/pdf")
    );
    assert!(
        post_pdf_bytes.starts_with(b"%PDF-"),
        "post PDF must start with %PDF-"
    );
    let etag = headers
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .expect("ETag header on PDF response")
        .to_string();
    assert!(!etag.is_empty());

    // Conditional request with If-None-Match -> 304 Not Modified
    let cond_req = Request::builder()
        .method(Method::GET)
        .uri(format!("/posts/{slug}/pdf"))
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

    // 6. PUT /api/admin/template (invalid rejected with 400 + diagnostics; valid increments version & triggers recompile)
    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::PUT,
            "/api/admin/template",
            Some(&cookie),
            true,
            json!({
                "typst_code": "// broken template\n#let oops = undefined_tpl_ident\n",
                "custom_css": "",
                "note": "Broken attempt",
                "recompile_all": false
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let bad_tpl: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(bad_tpl["ok"], false);
    let tpl_diags = bad_tpl["diagnostics"].as_array().unwrap();
    assert!(!tpl_diags.is_empty());
    assert_eq!(tpl_diags[0]["file"], "template.typ");

    let custom_css_v2 = "/* integration-v2-marker */ .prose { letter-spacing: 0.01em; }";
    let valid_tpl_v2 = format!("{DEFAULT_GLOBAL_TEMPLATE}\n// updated v2\n");
    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::PUT,
            "/api/admin/template",
            Some(&cookie),
            true,
            json!({
                "typst_code": valid_tpl_v2,
                "custom_css": custom_css_v2,
                "note": "Bump to v2",
                "recompile_all": true
            }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "template update failed: {}",
        String::from_utf8_lossy(&body)
    );
    let tpl_v2: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(tpl_v2["version"], 2);
    assert_eq!(tpl_v2["recompile_started"], true);

    // Wait for async recompile task to finish
    let mut final_recompile = Value::Null;
    for _ in 0..50 {
        let (st, _, b) = send_req(
            &app,
            empty_req(
                Method::GET,
                "/api/admin/recompile/status",
                Some(&cookie),
                false,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let parsed: Value = serde_json::from_slice(&b).unwrap();
        if parsed["running"] == false {
            final_recompile = parsed;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        final_recompile["running"], false,
        "recompile did not finish in time"
    );
    assert!(
        final_recompile["done"].as_u64().unwrap_or(0) >= 2,
        "expected welcome + test post recompiled: {final_recompile}"
    );
    assert!(
        final_recompile["failed"].as_array().unwrap().is_empty(),
        "expected zero recompile failures: {final_recompile}"
    );

    // Verify custom CSS from v2 is injected into SSR page
    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        String::from_utf8(body)
            .unwrap()
            .contains("integration-v2-marker")
    );

    // Verify post template_version updated to 2
    let (status, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            &format!("/api/admin/posts/{post_id}"),
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let refreshed_post: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(refreshed_post["template_version"], 2);

    // 7. POST /api/admin/template/rollback/1 creates monotonically higher version (v3)
    let (status, _, body) = send_req(
        &app,
        empty_req(
            Method::POST,
            "/api/admin/template/rollback/1",
            Some(&cookie),
            true,
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "rollback failed: {}",
        String::from_utf8_lossy(&body)
    );
    let rolled: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        rolled["version"], 3,
        "rollback must create higher monotonically increasing version"
    );

    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/admin/template", Some(&cookie), false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let tpl_state: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(tpl_state["active"]["version"], 3);
    assert_eq!(tpl_state["history"].as_array().unwrap().len(), 3);

    // 8. GET /api/admin/settings masks secrets & PUT retains original secrets when masked
    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/admin/settings", Some(&cookie), false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let raw_settings_str = String::from_utf8(body.clone()).unwrap();
    assert!(
        !raw_settings_str.contains("super-secret-auth-code"),
        "GET /api/admin/settings leaked auth_code!"
    );
    assert!(
        !raw_settings_str.contains("super-secret-api-token"),
        "GET /api/admin/settings leaked api_token!"
    );
    let settings_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(settings_json["uploader_config"]["auth_code"], MASKED_SECRET);
    assert_eq!(settings_json["uploader_config"]["api_token"], MASKED_SECRET);

    // Save settings sending masked secret for auth_code and empty string for api_token
    let mut updated_uploader = settings_json["uploader_config"].clone();
    updated_uploader["auth_code"] = json!(MASKED_SECRET);
    updated_uploader["api_token"] = json!("");
    updated_uploader["upload_folder"] = json!("articles");

    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::PUT,
            "/api/admin/settings",
            Some(&cookie),
            true,
            json!({
                "site_title": "TyPress Verified",
                "site_subtitle": "Integration test subtitle",
                "site_url": "https://blog.example.com",
                "author_name": "Verifier",
                "pdf_allowed_image_hosts": "img.saulchen.com",
                "uploader_config": updated_uploader
            }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "PUT settings failed: {}",
        String::from_utf8_lossy(&body)
    );
    let put_settings: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(put_settings["site_title"], "TyPress Verified");
    assert_eq!(put_settings["uploader_config"]["auth_code"], MASKED_SECRET);
    assert_eq!(put_settings["uploader_config"]["api_token"], MASKED_SECRET);

    // Confirm original secrets are retained in SQLite DB
    let db_settings = queries::get_site_settings(&state.pool)
        .await
        .expect("read settings from db");
    let db_uploader: UploaderConfig =
        serde_json::from_str(&db_settings.uploader_config).expect("parse db uploader_config");
    assert_eq!(db_uploader.auth_code, "super-secret-auth-code");
    assert_eq!(db_uploader.api_token, "super-secret-api-token");
    assert_eq!(db_uploader.upload_folder, "articles");

    // 9. DELETE /api/admin/posts/{id} deletes post and cleans PDF cache file
    // First fetch PDF so a fresh cache file is guaranteed on disk for this post
    let (status, _, pdf_bytes) = send_req(
        &app,
        empty_req(Method::GET, &format!("/posts/{slug}/pdf"), None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    let cached_pdfs_before: Vec<_> = std::fs::read_dir(cfg.pdf_cache_dir())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(&format!("{slug}-"))
        })
        .collect();
    assert_eq!(
        cached_pdfs_before.len(),
        1,
        "expected cached PDF file for {slug} before delete"
    );

    let (status, _, body) = send_req(
        &app,
        empty_req(
            Method::DELETE,
            &format!("/api/admin/posts/{post_id}"),
            Some(&cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let del_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(del_json["ok"], true);
    assert_eq!(del_json["deleted_id"], post_id);

    // Post is gone from public route
    let (status, _, _) = send_req(
        &app,
        empty_req(Method::GET, &format!("/posts/{slug}"), None, false),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Cached PDF file is cleaned up
    let cached_pdfs_after: Vec<_> = std::fs::read_dir(cfg.pdf_cache_dir())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(&format!("{slug}-"))
        })
        .collect();
    assert!(
        cached_pdfs_after.is_empty(),
        "expected PDF cache for {slug} to be removed after delete"
    );

    // 10. POST /api/auth/logout requires CSRF header (403 without, 200 with) and invalidates session
    let (status, _, _) = send_req(
        &app,
        empty_req(Method::POST, "/api/auth/logout", Some(&cookie), false),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "logout without CSRF header must be rejected"
    );

    // Session is still valid after rejected logout
    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/auth/me", Some(&cookie), false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let me_still: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(me_still["authenticated"], true);

    let (status, headers, body) = send_req(
        &app,
        empty_req(Method::POST, "/api/auth/logout", Some(&cookie), true),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let logout_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(logout_json["ok"], true);
    let cleared = headers
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        cleared.contains("Max-Age=0"),
        "logout must clear session cookie"
    );

    // Subsequent admin request with old cookie returns 401
    let (status, _, _) = send_req(
        &app,
        empty_req(Method::GET, "/api/admin/posts", Some(&cookie), false),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/auth/me", Some(&cookie), false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let me_after: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(me_after["authenticated"], false);
}

#[tokio::test]
async fn test_delete_post_cleans_up_orphaned_tags() {
    let (_dir, _cfg, state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    let (st1, _, b1) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Post With Ephemeral Tag",
                "slug": "post-ephemeral-tag",
                "summary": "",
                "source_typ": "= One\n\nBody.",
                "status": "published",
                "allow_pdf": false,
                "tags": ["SharedKeep", "OrphanRemove"]
            }),
        ),
    )
    .await;
    assert_eq!(st1, StatusCode::CREATED);
    let post1_id = serde_json::from_slice::<Value>(&b1).unwrap()["id"]
        .as_i64()
        .unwrap();

    let (st2, _, _) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Post Keeping Shared Tag",
                "slug": "post-shared-tag",
                "summary": "",
                "source_typ": "= Two\n\nBody.",
                "status": "published",
                "allow_pdf": false,
                "tags": ["SharedKeep"]
            }),
        ),
    )
    .await;
    assert_eq!(st2, StatusCode::CREATED);

    // Before delete: both tags exist
    let (status, _, _) = send_req(
        &app,
        empty_req(Method::GET, "/tags/orphanremove", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Delete first post -> `OrphanRemove` must be cleaned up while `SharedKeep` remains
    let (status, _, _) = send_req(
        &app,
        empty_req(
            Method::DELETE,
            &format!("/api/admin/posts/{post1_id}"),
            Some(&cookie),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let all_tags = queries::list_tags_with_counts(&state.pool, false)
        .await
        .unwrap();
    assert!(
        all_tags.iter().all(|t| t.slug != "orphanremove"),
        "orphaned tag must be purged from tags table: {all_tags:?}"
    );
    assert!(
        all_tags.iter().any(|t| t.slug == "sharedkeep"),
        "shared tag must still exist"
    );

    let (status, _, _) = send_req(
        &app,
        empty_req(Method::GET, "/tags/orphanremove", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_standalone_pages_routing_nav_sitemap_exclusions_and_reserved_slugs() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    // 1. Reserved slugs rejected with 400 for kind="page"
    for reserved in [
        "admin", "search", "api", "posts", "archives", "tags", "preview", "rss.xml",
    ] {
        let (st, _, body) = send_req(
            &app,
            json_req(
                Method::POST,
                "/api/admin/posts",
                Some(&cookie),
                true,
                json!({
                    "title": format!("Reserved {reserved}"),
                    "slug": reserved,
                    "summary": "",
                    "source_typ": "= Reserved\n\nNope.",
                    "status": "published",
                    "kind": "page"
                }),
            ),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::BAD_REQUEST,
            "reserved page slug `{reserved}` must be rejected with 400, got: {}",
            String::from_utf8_lossy(&body)
        );
    }

    // 2. Create standalone page `about`
    let about_source = "= 关于我\n\n这是独立页面内容，包含唯一词 standalone-about-sentinel。\n";
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "关于我",
                "slug": "about",
                "summary": "Standalone about summary marker.",
                "source_typ": about_source,
                "status": "published",
                "kind": "page",
                "allow_pdf": true,
                "allow_source": true,
                "tags": ["PageOnlyTag"]
            }),
        ),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create about page failed: {}",
        String::from_utf8_lossy(&body)
    );
    let about_id = serde_json::from_slice::<Value>(&body).unwrap()["id"]
        .as_i64()
        .unwrap();

    // Updating existing page to a reserved slug is also rejected with 400
    let (st, _, _) = send_req(
        &app,
        json_req(
            Method::PUT,
            &format!("/api/admin/posts/{about_id}"),
            Some(&cookie),
            true,
            json!({
                "title": "Hijack Search",
                "slug": "search",
                "summary": "",
                "source_typ": about_source,
                "status": "published",
                "kind": "page"
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 3. `/about` and `/p/about` both render 200 with active nav, PDF & source links, and NO prev/next nav
    for page_url in ["/about", "/p/about"] {
        let (st, _, body) = send_req(&app, empty_req(Method::GET, page_url, None, false)).await;
        assert_eq!(st, StatusCode::OK, "expected 200 on {page_url}");
        let html = String::from_utf8(body).unwrap();
        assert!(html.contains("关于我"));
        assert!(html.contains("standalone-about-sentinel"));
        assert!(html.contains(r#"href="/p/about/pdf""#));
        assert!(html.contains(r#"href="/p/about/source.typ""#));
        assert!(
            html.contains(r#"<a href="/about" class="nav-link is-active">关于我</a>"#),
            "expected active nav link on {page_url}"
        );
        assert!(
            !html.contains("post-nav-card"),
            "standalone page must not render prev/next article nav"
        );
    }

    // `/posts/about` must 404 (kind='page' is not served under /posts/)
    let (st, _, _) = send_req(&app, empty_req(Method::GET, "/posts/about", None, false)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // `/about/pdf` and `/p/about/pdf` both return valid PDF
    for pdf_url in ["/about/pdf", "/p/about/pdf"] {
        let (st, headers, pdf) = send_req(&app, empty_req(Method::GET, pdf_url, None, false)).await;
        assert_eq!(st, StatusCode::OK, "expected 200 on {pdf_url}");
        assert_eq!(
            headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
            Some("application/pdf")
        );
        assert!(pdf.starts_with(b"%PDF-"));
    }

    // `/about/source.typ` and `/p/about/source.typ` return raw Typst source
    for src_url in ["/about/source.typ", "/p/about/source.typ"] {
        let (st, headers, src_body) =
            send_req(&app, empty_req(Method::GET, src_url, None, false)).await;
        assert_eq!(st, StatusCode::OK, "expected 200 on {src_url}");
        let ct = headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(ct.contains("text/plain"), "unexpected content-type: {ct}");
        assert_eq!(String::from_utf8(src_body).unwrap(), about_source);
    }

    // `/api/pdf` and `/api/source.typ` must return JSON 404 (not HTML page handler)
    for api_404 in ["/api/pdf", "/api/source.typ"] {
        let (st, _, body) = send_req(&app, empty_req(Method::GET, api_404, None, false)).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let err_json: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(err_json["error"], "Not found");
    }

    // 4. Included in top nav, `/sitemap.xml`, and `/api/search`
    let (st, _, body) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let home_html = String::from_utf8(body).unwrap();
    assert!(
        home_html.contains(r#"<a href="/about" class="nav-link">关于我</a>"#),
        "standalone page must appear in top nav"
    );
    // Excluded from `/` post list cards
    assert!(
        !home_html.contains("Standalone about summary marker."),
        "standalone page must not appear in home post cards"
    );
    assert!(!home_html.contains("/posts/about"));

    let (st, _, body) = send_req(&app, empty_req(Method::GET, "/sitemap.xml", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let sitemap = String::from_utf8(body).unwrap();
    assert!(
        sitemap.contains("/about</loc>"),
        "standalone page must appear in sitemap.xml"
    );

    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            "/api/search?q=standalone-about-sentinel",
            None,
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let search_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(search_json["results"].as_array().unwrap().len(), 1);
    assert_eq!(search_json["results"][0]["url"], "/about");
    assert_eq!(search_json["results"][0]["kind"], "page");

    // 5. Excluded from `/archives`, `/tags`, `/rss.xml`, `/feed.xml`
    let (st, _, body) = send_req(&app, empty_req(Method::GET, "/archives", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let archives_html = String::from_utf8(body).unwrap();
    assert!(!archives_html.contains("/posts/about"));
    assert!(
        !archives_html.contains(r#"class="archive-link" href="/posts/about""#),
        "standalone page must not appear in archives"
    );

    let (st, _, body) = send_req(&app, empty_req(Method::GET, "/tags", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !String::from_utf8(body).unwrap().contains("PageOnlyTag"),
        "standalone page tags must not appear on /tags"
    );

    for feed_path in ["/rss.xml", "/feed.xml"] {
        let (st, _, body) = send_req(&app, empty_req(Method::GET, feed_path, None, false)).await;
        assert_eq!(st, StatusCode::OK);
        let xml = String::from_utf8(body).unwrap();
        assert!(
            !xml.contains("standalone-about-sentinel")
                && !xml.contains("Standalone about summary marker."),
            "standalone page must not appear in {feed_path}"
        );
    }

    // 6. Admin filter `?kind=page` vs `?kind=post`
    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            "/api/admin/posts?kind=page",
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let pages_list: Value = serde_json::from_slice(&body).unwrap();
    let page_items = pages_list["items"].as_array().unwrap();
    assert_eq!(page_items.len(), 1);
    assert_eq!(page_items[0]["slug"], "about");
    assert_eq!(page_items[0]["kind"], "page");

    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            "/api/admin/posts?kind=post",
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let posts_list: Value = serde_json::from_slice(&body).unwrap();
    assert!(
        posts_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["kind"] == "post")
    );
}

#[tokio::test]
async fn test_pinned_ordering_scheduled_publishing_and_source_export() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    // Invalid published_at rejected with 400
    let (st, _, _) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Bad Timestamp",
                "slug": "bad-ts",
                "source_typ": "= Bad",
                "status": "published",
                "published_at": "not-a-valid-date"
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 1. Create older pinned post (with +08:00 timezone offset) and allow_source: true
    let pinned_src = "= Pinned Older\n\nThis post is pinned and exposes source.typ.\n";
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Pinned Older Post",
                "slug": "pinned-older",
                "summary": "Pinned summary",
                "source_typ": pinned_src,
                "status": "published",
                "pinned": true,
                "allow_pdf": true,
                "allow_source": true,
                "published_at": "2025-02-01T08:00:00+08:00",
                "tags": ["PinTag"]
            }),
        ),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create pinned failed: {}",
        String::from_utf8_lossy(&body)
    );
    let pinned_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        pinned_json["post"]["published_at"], "2025-02-01T00:00:00+00:00",
        "published_at must be normalized to UTC RFC3339"
    );

    // 2. Create newer non-pinned post with allow_source: false
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Newer Normal Post",
                "slug": "newer-normal",
                "summary": "Newer summary",
                "source_typ": "= Newer\n\nNot pinned, source disabled.\n",
                "status": "published",
                "pinned": false,
                "allow_pdf": true,
                "allow_source": false,
                "published_at": "2026-06-01T00:00:00Z",
                "tags": ["NormalTag"]
            }),
        ),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create newer failed: {}",
        String::from_utf8_lossy(&body)
    );

    // 3. Create future scheduled post
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Future Scheduled Launch",
                "slug": "future-launch",
                "summary": "Scheduled for 2099",
                "source_typ": "= Future\n\nUnique future-launch-body-token.\n",
                "status": "published",
                "pinned": false,
                "allow_pdf": true,
                "allow_source": true,
                "published_at": "2099-05-01T12:00:00Z",
                "tags": ["FutureOnlyTag"]
            }),
        ),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create scheduled failed: {}",
        String::from_utf8_lossy(&body)
    );
    let future_id = serde_json::from_slice::<Value>(&body).unwrap()["id"]
        .as_i64()
        .unwrap();

    // Verify `/` puts `pinned-older` BEFORE `newer-normal` and shows `置顶` badge, and hides `future-launch`
    let (st, _, body) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let home = String::from_utf8(body).unwrap();
    let idx_pinned = home
        .find("/posts/pinned-older")
        .expect("pinned-older must appear on /");
    let idx_newer = home
        .find("/posts/newer-normal")
        .expect("newer-normal must appear on /");
    assert!(
        idx_pinned < idx_newer,
        "pinned older post must be ordered ahead of newer non-pinned post"
    );
    assert!(home.contains(r#"<span class="pin-badge">置顶</span>"#));
    assert!(home.contains("post-card is-pinned"));
    assert!(
        !home.contains("future-launch"),
        "future scheduled post must be hidden on /"
    );

    // Future scheduled post hidden across all public endpoints
    for hidden_path in [
        "/posts/future-launch",
        "/posts/future-launch/pdf",
        "/posts/future-launch/source.typ",
    ] {
        let (st, _, _) = send_req(&app, empty_req(Method::GET, hidden_path, None, false)).await;
        assert_eq!(
            st,
            StatusCode::NOT_FOUND,
            "future post must 404 on {hidden_path}"
        );
    }
    for feed_or_list in ["/archives", "/tags", "/rss.xml", "/sitemap.xml"] {
        let (st, _, body) = send_req(&app, empty_req(Method::GET, feed_or_list, None, false)).await;
        assert_eq!(st, StatusCode::OK);
        let text = String::from_utf8(body).unwrap();
        assert!(
            !text.contains("future-launch") && !text.contains("FutureOnlyTag"),
            "future scheduled post leaked into {feed_or_list}"
        );
    }

    // Move scheduled post's published_at into the past -> becomes publicly visible immediately
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::PUT,
            &format!("/api/admin/posts/{future_id}"),
            Some(&cookie),
            true,
            json!({
                "title": "Future Scheduled Launch",
                "slug": "future-launch",
                "summary": "Now live",
                "source_typ": "= Future\n\nUnique future-launch-body-token.\n",
                "status": "published",
                "pinned": false,
                "allow_pdf": true,
                "allow_source": true,
                "published_at": "2026-03-01T00:00:00Z",
                "tags": ["FutureOnlyTag"]
            }),
        ),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "reschedule failed: {}",
        String::from_utf8_lossy(&body)
    );

    let (st, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/posts/future-launch", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        String::from_utf8(body)
            .unwrap()
            .contains("future-launch-body-token")
    );

    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            "/api/search?q=future-launch-body-token",
            None,
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let search_live: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(search_live["results"].as_array().unwrap().len(), 1);

    // 4. `allow_source` export (`200` + ETag/304 when enabled, `404` when disabled)
    let (st, headers, src_body) = send_req(
        &app,
        empty_req(Method::GET, "/posts/pinned-older/source.typ", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .contains("text/plain")
    );
    assert_eq!(String::from_utf8(src_body).unwrap(), pinned_src);
    let src_etag = headers
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .expect("source.typ ETag present")
        .to_string();

    let cond = Request::builder()
        .method(Method::GET)
        .uri("/posts/pinned-older/source.typ")
        .header(IF_NONE_MATCH, &src_etag)
        .body(Body::empty())
        .unwrap();
    let (st, _, cond_body) = send_req(&app, cond).await;
    assert_eq!(st, StatusCode::NOT_MODIFIED);
    assert!(cond_body.is_empty());

    let (st, _, html_with_src) = send_req(
        &app,
        empty_req(Method::GET, "/posts/pinned-older", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        String::from_utf8(html_with_src)
            .unwrap()
            .contains(r#"href="/posts/pinned-older/source.typ""#)
    );

    let (st, _, _) = send_req(
        &app,
        empty_req(Method::GET, "/posts/newer-normal/source.typ", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (st, _, html_no_src) = send_req(
        &app,
        empty_req(Method::GET, "/posts/newer-normal", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !String::from_utf8(html_no_src)
            .unwrap()
            .contains("/posts/newer-normal/source.typ")
    );
}

#[tokio::test]
async fn test_post_revisions_snapshot_inspect_and_restore() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    let src_v1 = "= Revision One\n\nOriginal alpha revision sentinel.\n";
    let src_v2 = "= Revision Two\n\nSecond beta revision content.\n";
    let src_v3 = "= Revision Three\n\nThird gamma revision content.\n";

    // Create v1
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Revision Title v1",
                "slug": "revisions-demo",
                "summary": "Summary v1",
                "source_typ": src_v1,
                "status": "published"
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let post_id = serde_json::from_slice::<Value>(&body).unwrap()["id"]
        .as_i64()
        .unwrap();

    // Initially 0 revisions
    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            &format!("/api/admin/posts/{post_id}/revisions"),
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        serde_json::from_slice::<Value>(&body).unwrap()["revisions"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Update to v2 (auto-snapshots v1)
    let (st, _, _) = send_req(
        &app,
        json_req(
            Method::PUT,
            &format!("/api/admin/posts/{post_id}"),
            Some(&cookie),
            true,
            json!({
                "title": "Revision Title v2",
                "slug": "revisions-demo",
                "summary": "Summary v2",
                "source_typ": src_v2,
                "status": "published"
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Update to v3 (auto-snapshots v2)
    let (st, _, _) = send_req(
        &app,
        json_req(
            Method::PUT,
            &format!("/api/admin/posts/{post_id}"),
            Some(&cookie),
            true,
            json!({
                "title": "Revision Title v3",
                "slug": "revisions-demo",
                "summary": "Summary v3",
                "source_typ": src_v3,
                "status": "published"
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // GET /revisions returns 2 snapshots (newest first: v2, then v1)
    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            &format!("/api/admin/posts/{post_id}/revisions"),
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let rev_list = serde_json::from_slice::<Value>(&body).unwrap();
    let revs = rev_list["revisions"].as_array().unwrap();
    assert_eq!(revs.len(), 2);
    assert_eq!(revs[0]["title"], "Revision Title v2");
    assert_eq!(revs[1]["title"], "Revision Title v1");
    assert_eq!(
        revs[1]["source_len"].as_i64(),
        Some(src_v1.chars().count() as i64)
    );

    let rev1_id = revs[1]["id"].as_i64().unwrap();

    // GET /revisions/{rev_id} returns full snapshot source
    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            &format!("/api/admin/posts/{post_id}/revisions/{rev1_id}"),
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let rev1: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(rev1["title"], "Revision Title v1");
    assert_eq!(rev1["summary"], "Summary v1");
    assert_eq!(rev1["source_typ"], src_v1);

    // Nonexistent revision returns 404
    let (st, _, _) = send_req(
        &app,
        empty_req(
            Method::GET,
            &format!("/api/admin/posts/{post_id}/revisions/999999"),
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Restore without CSRF rejected with 403
    let (st, _, _) = send_req(
        &app,
        empty_req(
            Method::POST,
            &format!("/api/admin/posts/{post_id}/revisions/{rev1_id}/restore"),
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // POST /revisions/{rev1_id}/restore restores v1 AND creates reverse snapshot of v3
    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::POST,
            &format!("/api/admin/posts/{post_id}/revisions/{rev1_id}/restore"),
            Some(&cookie),
            true,
        ),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "restore failed: {}",
        String::from_utf8_lossy(&body)
    );
    let restored: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(restored["ok"], true);
    assert_eq!(restored["post"]["title"], "Revision Title v1");
    assert_eq!(restored["post"]["source_typ"], src_v1);

    // Public page & search index immediately reflect restored v1 content
    let (st, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/posts/revisions-demo", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        String::from_utf8(body)
            .unwrap()
            .contains("Original alpha revision sentinel.")
    );

    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            "/api/search?q=alpha%20revision%20sentinel",
            None,
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["results"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Revisions list now has 3 snapshots, with newest being the reverse snapshot of v3
    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            &format!("/api/admin/posts/{post_id}/revisions"),
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let after_revs = serde_json::from_slice::<Value>(&body).unwrap();
    let after_arr = after_revs["revisions"].as_array().unwrap();
    assert_eq!(after_arr.len(), 3);
    assert_eq!(
        after_arr[0]["title"], "Revision Title v3",
        "restoring a revision must create a reverse snapshot of the previous state"
    );
}

#[tokio::test]
async fn test_private_draft_preview_tokens_lifecycle_and_headers() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    // Enable Giscus so we verify preview links explicitly suppress comments
    let (st, _, _) = send_req(
        &app,
        json_req(
            Method::PUT,
            "/api/admin/settings",
            Some(&cookie),
            true,
            json!({
                "site_title": "TyPress",
                "site_subtitle": "Sub",
                "site_url": "https://blog.example.com",
                "author_name": "Author",
                "pdf_allowed_image_hosts": "img.saulchen.com",
                "giscus_repo": "owner/repo",
                "giscus_repo_id": "R_123",
                "giscus_category": "General",
                "giscus_category_id": "DIC_456",
                "uploader_config": {}
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Create draft post
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Unpublished Draft Secret",
                "slug": "draft-preview-demo",
                "summary": "Review copy",
                "source_typ": "= Draft Section\n\nSecret draft equation $E = m c^2$.\n",
                "status": "draft",
                "allow_pdf": true,
                "allow_source": true
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let post_id = serde_json::from_slice::<Value>(&body).unwrap()["id"]
        .as_i64()
        .unwrap();

    // Draft is 404 publicly
    let (st, _, _) = send_req(
        &app,
        empty_req(Method::GET, "/posts/draft-preview-demo", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // GET /preview-token initially empty
    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            &format!("/api/admin/posts/{post_id}/preview-token"),
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        serde_json::from_slice::<Value>(&body).unwrap()["tokens"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // POST /preview-token creates a shareable token
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            &format!("/api/admin/posts/{post_id}/preview-token"),
            Some(&cookie),
            true,
            json!({ "ttl_hours": 48 }),
        ),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "create preview token failed: {}",
        String::from_utf8_lossy(&body)
    );
    let created: Value = serde_json::from_slice(&body).unwrap();
    let token = created["token"].as_str().expect("token string").to_string();
    let preview_url = created["url"].as_str().expect("url string").to_string();
    assert_eq!(preview_url, format!("/preview/{token}"));
    assert!(!created["expires_at"].as_str().unwrap_or("").is_empty());

    // GET /preview-token lists active token
    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            &format!("/api/admin/posts/{post_id}/preview-token"),
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let listed = serde_json::from_slice::<Value>(&body).unwrap();
    assert_eq!(listed["tokens"].as_array().unwrap().len(), 1);
    assert_eq!(listed["tokens"][0]["token"], token);

    // Unauthenticated GET /preview/{token} renders draft with banner & strict headers
    let (st, headers, body) =
        send_req(&app, empty_req(Method::GET, &preview_url, None, false)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        headers.get("x-robots-tag").and_then(|v| v.to_str().ok()),
        Some("noindex, nofollow")
    );
    assert_eq!(
        headers.get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let html = String::from_utf8(body).unwrap();
    assert!(
        html.contains(r#"class="preview-banner""#),
        "missing .preview-banner"
    );
    assert!(html.contains("Unpublished Draft Secret"));
    assert!(html.contains("<math"));
    assert!(
        !html.contains(r#"id="giscus-container""#)
            && !html.contains(r#"class="giscus-section""#)
            && !html.contains(r#"data-repo="owner/repo""#),
        "preview must suppress Giscus section and container"
    );
    assert!(
        !html.contains("下载 PDF"),
        "preview must disable PDF button"
    );
    assert!(
        !html.contains("源码 .typ"),
        "preview must disable source button"
    );

    // robots.txt disallows /preview/
    let (st, _, robots_body) =
        send_req(&app, empty_req(Method::GET, "/robots.txt", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        String::from_utf8(robots_body)
            .unwrap()
            .contains("Disallow: /preview/")
    );

    // DELETE /preview-token revokes all tokens
    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::DELETE,
            &format!("/api/admin/posts/{post_id}/preview-token"),
            Some(&cookie),
            true,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let revoked: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(revoked["ok"], true);
    assert_eq!(revoked["revoked"], 1);

    // Revoked token returns 404
    let (st, _, _) = send_req(&app, empty_req(Method::GET, &preview_url, None, false)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Unknown token returns 404
    let (st, _, _) = send_req(
        &app,
        empty_req(Method::GET, "/preview/totally-unknown-token", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_scheduled_page_appears_in_nav_automatically_after_publish_time() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    let future_ts = (chrono::Utc::now() + chrono::Duration::seconds(2)).to_rfc3339();
    let (st, _, _) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Future Nav Page",
                "slug": "future-nav",
                "source_typ": "Hello future page.",
                "status": "published",
                "kind": "page",
                "published_at": future_ts
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Warm cache while page is still in the future.
    let (st, _, body) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let html_before = String::from_utf8(body).unwrap();
    assert!(!html_before.contains("Future Nav Page"));

    // Wait past published_at without triggering any admin cache invalidation.
    tokio::time::sleep(Duration::from_millis(2300)).await;

    let (st, _, body) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let html_after = String::from_utf8(body).unwrap();
    assert!(
        html_after.contains("Future Nav Page"),
        "scheduled standalone page must appear in nav automatically once published_at passes"
    );
}

#[tokio::test]
async fn test_uncompiled_draft_preview_shows_warning_callout() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Broken Draft",
                "slug": "broken-draft",
                "source_typ": "#let broken = (",
                "status": "draft"
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let created: Value = serde_json::from_slice(&body).unwrap();
    let post_id = created["id"].as_i64().unwrap();
    assert_eq!(created["compiled_ok"], false);

    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            &format!("/api/admin/posts/{post_id}/preview-token"),
            Some(&cookie),
            true,
            json!({ "ttl_hours": 24 }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let tok: Value = serde_json::from_slice(&body).unwrap();
    let url = tok["url"].as_str().unwrap();

    let (st, _, body) = send_req(&app, empty_req(Method::GET, url, None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let html = String::from_utf8(body).unwrap();
    assert!(
        html.contains("草稿尚未通过编译"),
        "uncompiled draft preview must show warning callout"
    );
}
