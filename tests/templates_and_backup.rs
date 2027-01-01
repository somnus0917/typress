mod common;

use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header::CACHE_CONTROL;
use axum::http::header::CONTENT_DISPOSITION;
use axum::http::header::CONTENT_TYPE;
use axum::http::header::ETAG;
use axum::http::header::IF_NONE_MATCH;
use serde_json::Value;
use serde_json::json;
use sqlx::Row;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::sqlite::SqlitePoolOptions;
use std::str::FromStr;
use typress::DEFAULT_CUSTOM_CSS;
use typress::DEFAULT_GLOBAL_TEMPLATE;
use typress::bootstrap;
use typress::build_app;
use typress::db::queries;
use typress::uploader::MASKED_SECRET;
use typress::uploader::UploaderConfig;

use common::*;

#[tokio::test]
async fn test_settings_accepts_null_uploader_fields_and_retains_secrets() {
    let (_dir, _cfg, state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::PUT,
            "/api/admin/settings",
            Some(&cookie),
            true,
            json!({
                "site_title": "TyPress Null Safe",
                "site_subtitle": "Subtitle",
                "site_url": "https://nullsafe.example.com",
                "author_name": "Tester",
                "pdf_allowed_image_hosts": "img.saulchen.com",
                "uploader_config": {
                    "mode": "cloudflare_imgbed",
                    "base_url": "https://img.saulchen.com",
                    "upload_path": "/upload",
                    "upload_folder": "blog",
                    "upload_channel": null,
                    "auth_code": null,
                    "api_token": null,
                    "custom_headers": null,
                    "r2_secret_access_key": null
                }
            }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "PUT /api/admin/settings with JSON null uploader fields failed: {}",
        String::from_utf8_lossy(&body)
    );

    let resp_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(resp_json["site_title"], "TyPress Null Safe");
    assert_eq!(resp_json["uploader_config"]["upload_channel"], "");
    assert_eq!(resp_json["uploader_config"]["auth_code"], MASKED_SECRET);
    assert_eq!(resp_json["uploader_config"]["api_token"], MASKED_SECRET);
    assert_eq!(resp_json["uploader_config"]["r2_secret_access_key"], "");

    // Verify original secrets are still persisted intact in SQLite
    let db_settings = queries::get_site_settings(&state.pool).await.unwrap();
    let db_uploader: UploaderConfig = serde_json::from_str(&db_settings.uploader_config).unwrap();
    assert_eq!(db_uploader.auth_code, "super-secret-auth-code");
    assert_eq!(db_uploader.api_token, "super-secret-api-token");
    assert_eq!(db_uploader.upload_channel, "");
    assert_eq!(db_uploader.r2_secret_access_key, "");
}

#[tokio::test]
async fn test_template_paged_validation_recompile_preserves_updated_at_and_preview_custom_css() {
    let (_dir, _cfg, state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    // 1. PUT /api/admin/template rejects errors hidden inside `if target() == "paged"`
    //    (both top-level `#show` rules and macros invoked by probe posts)
    let bad_paged_show_tpl = format!(
        "{DEFAULT_GLOBAL_TEMPLATE}\n\
         #show: doc => context if target() == \"paged\" {{\n\
           let oops = unknown_paged_show_symbol\n\
           doc\n\
         }} else {{\n\
           doc\n\
         }}\n"
    );
    let bad_paged_macro_tpl = format!(
        "{DEFAULT_GLOBAL_TEMPLATE}\n\
         #let callout(kind: \"note\", title: none, body) = context {{\n\
           if target() == \"paged\" {{\n\
             let oops = unknown_paged_only_symbol\n\
             body\n\
           }} else {{\n\
             body\n\
           }}\n\
         }}\n"
    );
    for (label, bad_tpl) in [
        ("top-level #show paged branch", bad_paged_show_tpl),
        ("macro paged branch", bad_paged_macro_tpl),
    ] {
        let (status, _, body) = send_req(
            &app,
            json_req(
                Method::PUT,
                "/api/admin/template",
                Some(&cookie),
                true,
                json!({
                    "typst_code": bad_tpl,
                    "custom_css": "",
                    "note": label,
                    "recompile_all": false
                }),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{label} must be rejected: {}",
            String::from_utf8_lossy(&body)
        );
        let bad_json: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(bad_json["ok"], false);
        assert!(
            bad_json["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["severity"] == "error" && d["file"] == "template.typ"),
            "expected template.typ error diagnostic for {label}: {bad_json}"
        );
    }

    // 2. Recompile preserves `updated_at`, and POST /api/admin/preview returns live `custom_css`
    let welcome = queries::get_post_by_slug(&state.pool, "welcome-to-typress")
        .await
        .unwrap()
        .expect("welcome post exists");
    let sentinel_updated_at = "2025-01-02T03:04:05Z";
    sqlx::query("UPDATE posts SET updated_at = ? WHERE id = ?")
        .bind(sentinel_updated_at)
        .bind(welcome.post.id)
        .execute(&state.pool)
        .await
        .unwrap();

    let custom_css_v2 = "/* preview-live-css-v2 */ .prose { line-height: 1.85; } </style>";
    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::PUT,
            "/api/admin/template",
            Some(&cookie),
            true,
            json!({
                "typst_code": format!("{DEFAULT_GLOBAL_TEMPLATE}\n// v2 valid\n"),
                "custom_css": custom_css_v2,
                "note": "v2 custom css",
                "recompile_all": true
            }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "valid template save failed: {}",
        String::from_utf8_lossy(&body)
    );
    let saved_tpl: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(saved_tpl["version"], 2);
    assert_eq!(saved_tpl["recompile_started"], true);

    let recompile_done = wait_for_recompile(&app, &cookie).await;
    assert!(recompile_done["failed"].as_array().unwrap().is_empty());

    let refreshed = queries::get_post_by_id(&state.pool, welcome.post.id)
        .await
        .unwrap()
        .expect("welcome post still exists");
    assert_eq!(refreshed.post.template_version, 2);
    assert_eq!(
        refreshed.post.updated_at, sentinel_updated_at,
        "template recompile must preserve post updated_at"
    );

    // POST /api/admin/preview reflects live (sanitized) custom_css from updated template
    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/preview",
            Some(&cookie),
            true,
            json!({
                "title": "Preview CSS Check",
                "source_typ": "= Hello\n\nPreview body.",
                "template_code": null
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let preview_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(preview_json["ok"], true);
    let returned_css = preview_json["custom_css"]
        .as_str()
        .expect("preview response must include custom_css string");
    assert!(returned_css.contains("preview-live-css-v2"));
    assert!(
        !returned_css.to_ascii_lowercase().contains("</style"),
        "preview custom_css must sanitize closing style tags"
    );
}

const LEGACY_TEMPLATE_WITHOUT_TYPRESS_DOC: &str = r#"// Legacy v1 template without typress_doc
#let pic(url, alt: "", caption: none, width: auto) = context {
  if target() == "html" {
    html.elem("figure", attrs: (class: "typ-figure"), {
      html.elem("img", attrs: (src: url, alt: alt))
      if caption != none { html.elem("figcaption", caption) }
    })
  } else {
    block(inset: 8pt, stroke: 0.5pt + luma(180))[Image: #alt]
  }
}

#let callout(kind: "note", title: none, body) = context {
  let label = if title != none { title } else { "Note" }
  if target() == "html" {
    html.elem("aside", attrs: (class: "typ-callout typ-callout-" + kind), {
      html.elem("div", attrs: (class: "typ-callout-title"), label)
      html.elem("div", attrs: (class: "typ-callout-body"), body)
    })
  } else {
    block(width: 100%, inset: 8pt, stroke: (left: 2pt + luma(80)))[*#label*: #body]
  }
}

#let frame(body) = context {
  if target() == "html" {
    html.elem("div", attrs: (class: "typ-frame"), html.frame(body))
  } else {
    body
  }
}

#set text(lang: "zh")
#show: doc => context if target() == "paged" {
  set page(paper: "a4", margin: 2cm)
  doc
} else {
  doc
}
"#;

#[tokio::test]
async fn test_typress_doc_pdf_metadata_cache_invalidation_and_legacy_template_compat() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    // 1. Create published post with metadata (title, summary, tags)
    let slug = "pdf-meta-compat";
    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Publication Grade PDF",
                "slug": slug,
                "summary": "Initial summary for PDF metadata header.",
                "source_typ": "= Overview\n\nBody text with math $a^2 + b^2 = c^2$.\n\n#callout(kind: \"tip\")[Metadata works!]\n",
                "status": "published",
                "allow_pdf": true,
                "tags": ["Typst", "PDF"]
            }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "create failed: {}",
        String::from_utf8_lossy(&body)
    );
    let post_id = serde_json::from_slice::<Value>(&body).unwrap()["id"]
        .as_i64()
        .unwrap();

    // 2. Preview PDF with full DocMeta fields succeeds
    let (status, headers, preview_pdf) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/preview/pdf",
            Some(&cookie),
            true,
            json!({
                "title": "Preview Header Title",
                "summary": "Preview subtitle",
                "tags": ["Rust", "Typst"],
                "published_at": "2026-04-15T10:00:00Z",
                "source_typ": "= Preview Body\n\nHello PDF.\n",
                "template_code": null
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "preview/pdf failed");
    assert_eq!(
        headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("application/pdf")
    );
    assert!(preview_pdf.starts_with(b"%PDF-"));

    // 3. Public PDF export returns valid PDF + ETag
    let (status, headers, pdf_v1) = send_req(
        &app,
        empty_req(Method::GET, &format!("/posts/{slug}/pdf"), None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(pdf_v1.starts_with(b"%PDF-"));
    let etag_v1 = headers
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .expect("PDF ETag present")
        .to_string();

    // 4. Changing site author_name invalidates PDF cache hash & ETag without touching post source
    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::PUT,
            "/api/admin/settings",
            Some(&cookie),
            true,
            json!({
                "site_title": "TyPress",
                "site_subtitle": "Subtitle",
                "site_url": "https://blog.example.com",
                "author_name": "Ada Lovelace",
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

    let (status, headers, pdf_v2) = send_req(
        &app,
        empty_req(Method::GET, &format!("/posts/{slug}/pdf"), None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(pdf_v2.starts_with(b"%PDF-"));
    let etag_v2 = headers
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .expect("updated PDF ETag present")
        .to_string();
    assert_ne!(
        etag_v1, etag_v2,
        "changing author_name in DocMeta must produce a new PDF cache hash / ETag"
    );

    // Conditional request with updated ETag -> 304
    let cond = Request::builder()
        .method(Method::GET)
        .uri(format!("/posts/{slug}/pdf"))
        .header(IF_NONE_MATCH, &etag_v2)
        .body(Body::empty())
        .unwrap();
    let (status, _, cond_body) = send_req(&app, cond).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(cond_body.is_empty());

    // 5. Updating post title changes PDF ETag again
    let (status, _, _) = send_req(
        &app,
        json_req(
            Method::PUT,
            &format!("/api/admin/posts/{post_id}"),
            Some(&cookie),
            true,
            json!({
                "title": "Publication Grade PDF (Revised)",
                "slug": slug,
                "summary": "Updated summary",
                "source_typ": "= Overview\n\nBody text with math $a^2 + b^2 = c^2$.\n\n#callout(kind: \"tip\")[Metadata works!]\n",
                "status": "published",
                "allow_pdf": true,
                "tags": ["Typst", "PDF"]
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, headers, pdf_v3) = send_req(
        &app,
        empty_req(Method::GET, &format!("/posts/{slug}/pdf"), None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(pdf_v3.starts_with(b"%PDF-"));
    let etag_v3 = headers
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .unwrap()
        .to_string();
    assert_ne!(
        etag_v2, etag_v3,
        "changing post title must invalidate PDF ETag"
    );

    // 6. Broken paged-only error inside typress_doc is rejected by template validator (400)
    let broken_typress_doc = format!(
        "{LEGACY_TEMPLATE_WITHOUT_TYPRESS_DOC}\n\
         #let typress_doc(meta, body) = {{\n\
           show: doc => context if target() == \"paged\" {{\n\
             let boom = nonexistent_typress_doc_sym\n\
             doc\n\
           }} else {{ doc }}\n\
           body\n\
         }}\n"
    );
    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::PUT,
            "/api/admin/template",
            Some(&cookie),
            true,
            json!({
                "typst_code": broken_typress_doc,
                "custom_css": "",
                "note": "broken typress_doc",
                "recompile_all": false
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let bad_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(bad_json["ok"], false);
    assert!(
        bad_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["severity"] == "error" && d["file"] == "template.typ")
    );

    // 7. Install legacy template WITHOUT typress_doc -> backward compatibility in HTML & PDF
    let (status, _, body) = send_req(
        &app,
        json_req(
            Method::PUT,
            "/api/admin/template",
            Some(&cookie),
            true,
            json!({
                "typst_code": LEGACY_TEMPLATE_WITHOUT_TYPRESS_DOC,
                "custom_css": "/* legacy-compat */",
                "note": "Legacy template without typress_doc",
                "recompile_all": true
            }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "legacy template without typress_doc must validate & save: {}",
        String::from_utf8_lossy(&body)
    );
    let recompile = wait_for_recompile(&app, &cookie).await;
    assert!(
        recompile["failed"].as_array().unwrap().is_empty(),
        "legacy template recompile had failures: {recompile}"
    );

    let (status, _, html_body) = send_req(
        &app,
        empty_req(Method::GET, &format!("/posts/{slug}"), None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        String::from_utf8(html_body)
            .unwrap()
            .contains("Metadata works!")
    );

    let (status, _, legacy_pdf) = send_req(
        &app,
        empty_req(Method::GET, &format!("/posts/{slug}/pdf"), None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        legacy_pdf.starts_with(b"%PDF-"),
        "legacy template must still export valid PDF"
    );
}

#[tokio::test]
async fn test_export_default_template_and_giscus_rendering() {
    let (_dir, _cfg, _state, app) = setup_app().await;

    // Unauthenticated access to new admin endpoints must return 401
    for (method, path) in [
        (Method::GET, "/api/admin/export"),
        (Method::GET, "/api/admin/template/default"),
        (Method::GET, "/api/admin/account/sessions"),
        (Method::DELETE, "/api/admin/account/sessions/others"),
        (Method::PUT, "/api/admin/account/password"),
        (Method::GET, "/api/admin/posts/1/revisions"),
        (Method::GET, "/api/admin/posts/1/preview-token"),
    ] {
        let (st, _, _) = send_req(&app, empty_req(method.clone(), path, None, true)).await;
        assert_eq!(
            st,
            StatusCode::UNAUTHORIZED,
            "expected 401 for unauthenticated {method} {path}"
        );
    }

    let cookie = login_admin(&app).await;

    // 1. GET /api/admin/template/default
    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            "/api/admin/template/default",
            Some(&cookie),
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let def_tpl: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        def_tpl["typst_code"].as_str(),
        Some(DEFAULT_GLOBAL_TEMPLATE)
    );
    assert_eq!(def_tpl["custom_css"].as_str(), Some(DEFAULT_CUSTOM_CSS));
    assert!(
        def_tpl["typst_code"]
            .as_str()
            .unwrap()
            .contains("typress_doc")
    );

    // 2. Configure Giscus settings & verify post vs standalone page vs preview rendering
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::PUT,
            "/api/admin/settings",
            Some(&cookie),
            true,
            json!({
                "site_title": "TyPress Giscus",
                "site_subtitle": "Sub",
                "site_url": "https://blog.example.com",
                "author_name": "Saul",
                "pdf_allowed_image_hosts": "img.saulchen.com",
                "giscus_repo": "somnus0917/typress",
                "giscus_repo_id": "R_kgDO12345",
                "giscus_category": "Announcements",
                "giscus_category_id": "DIC_kwDO67890",
                "uploader_config": {}
            }),
        ),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "settings failed: {}",
        String::from_utf8_lossy(&body)
    );
    let saved_settings: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(saved_settings["giscus_repo"], "somnus0917/typress");
    assert_eq!(saved_settings["giscus_repo_id"], "R_kgDO12345");
    assert_eq!(saved_settings["giscus_category"], "Announcements");
    assert_eq!(saved_settings["giscus_category_id"], "DIC_kwDO67890");

    // Create a standalone page to verify Giscus is NOT rendered on pages
    let (st, _, _) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Colophon",
                "slug": "colophon",
                "summary": "About this site",
                "source_typ": "= Colophon\n\nStatic info.",
                "status": "published",
                "kind": "page"
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Post page renders Giscus
    let (st, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/posts/welcome-to-typress", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let post_html = String::from_utf8(body).unwrap();
    assert!(post_html.contains(r#"id="giscus-container""#));
    assert!(post_html.contains(r#"data-repo="somnus0917/typress""#));
    assert!(post_html.contains(r#"data-repo-id="R_kgDO12345""#));
    assert!(post_html.contains(r#"data-category="Announcements""#));
    assert!(post_html.contains(r#"data-category-id="DIC_kwDO67890""#));
    assert!(post_html.contains("typress-theme-change"));

    // Standalone page does NOT render Giscus
    let (st, _, body) = send_req(&app, empty_req(Method::GET, "/colophon", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let page_html = String::from_utf8(body).unwrap();
    assert!(!page_html.contains(r#"id="giscus-container""#));
    assert!(!page_html.contains(r#"data-repo="somnus0917/typress""#));

    // 3. GET /api/admin/export produces valid JSON backup with NO leaked secrets
    let (st, headers, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/admin/export", Some(&cookie), false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .contains("application/json")
    );
    let cd = headers
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        cd.contains("attachment; filename=\"typress-export-") && cd.ends_with(".json\""),
        "unexpected Content-Disposition: {cd}"
    );
    assert_eq!(
        headers.get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
        Some("no-store")
    );

    let raw_export = String::from_utf8(body.clone()).unwrap();
    assert!(
        !raw_export.contains("super-secret-auth-code"),
        "export leaked uploader auth_code!"
    );
    assert!(
        !raw_export.contains("super-secret-api-token"),
        "export leaked uploader api_token!"
    );
    assert!(
        !raw_export.contains("$argon2"),
        "export must never include admin password hash!"
    );

    let export_json: Value = serde_json::from_slice(&body).expect("valid JSON export bundle");
    assert_eq!(export_json["format_version"], 1);
    assert!(!export_json["exported_at"].as_str().unwrap_or("").is_empty());
    assert_eq!(export_json["settings"]["site_title"], "TyPress Giscus");
    assert_eq!(export_json["settings"]["giscus_repo"], "somnus0917/typress");
    assert_eq!(
        export_json["settings"]["uploader_config"]["auth_code"],
        MASKED_SECRET
    );
    assert_eq!(
        export_json["settings"]["uploader_config"]["api_token"],
        MASKED_SECRET
    );
    assert!(!export_json["templates"].as_array().unwrap().is_empty());
    let exported_posts = export_json["posts"].as_array().unwrap();
    assert!(
        exported_posts
            .iter()
            .any(|p| p["slug"] == "welcome-to-typress")
    );
    assert!(
        exported_posts
            .iter()
            .any(|p| p["slug"] == "colophon" && p["kind"] == "page")
    );
}

#[tokio::test]
async fn test_real_upgrade_migration_0001_to_0002_backfill_render_and_pdf() {
    let data_dir = tempfile::tempdir().expect("create DATA_DIR");
    let cfg = test_config(&data_dir);
    cfg.ensure_dirs().unwrap();

    // 1. Initialize a v1 SQLite database using ONLY migrations/0001_init.sql
    let v1_migrations_dir = tempfile::tempdir().expect("create v1 migrations dir");
    let init_sql = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations/0001_init.sql"),
    )
    .expect("read migrations/0001_init.sql");
    std::fs::write(v1_migrations_dir.path().join("0001_init.sql"), init_sql).unwrap();

    let db_url = format!("sqlite://{}", cfg.db_path().to_string_lossy());
    let opts = SqliteConnectOptions::from_str(&db_url)
        .unwrap()
        .create_if_missing(true)
        .foreign_keys(true);
    let legacy_pool = SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(opts)
        .await
        .expect("connect legacy sqlite");

    let v1_migrator = sqlx::migrate::Migrator::new(v1_migrations_dir.path())
        .await
        .expect("load v1 migrator");
    v1_migrator
        .run(&legacy_pool)
        .await
        .expect("apply 0001_init.sql");

    // Verify 0002 schema does not exist yet
    let fts_exists: i64 = sqlx::query(
        "SELECT COUNT(*) AS cnt FROM sqlite_master WHERE type = 'table' AND name = 'posts_fts'",
    )
    .fetch_one(&legacy_pool)
    .await
    .unwrap()
    .get("cnt");
    assert_eq!(fts_exists, 0);

    // Seed legacy v1 template (WITHOUT typress_doc), legacy setting, and pre-existing post
    let legacy_ts = "2025-11-11T11:11:11+00:00";
    sqlx::query(
        "INSERT INTO templates (typst_code, custom_css, note, is_active, created_at) \
         VALUES (?, ?, ?, 1, ?)",
    )
    .bind(LEGACY_TEMPLATE_WITHOUT_TYPRESS_DOC)
    .bind("/* legacy-prod-css */")
    .bind("Legacy Volcengine v1 template")
    .bind(legacy_ts)
    .execute(&legacy_pool)
    .await
    .unwrap();

    sqlx::query("INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?)")
        .bind("site_title")
        .bind("Volcengine Legacy Blog")
        .bind(legacy_ts)
        .execute(&legacy_pool)
        .await
        .unwrap();

    let legacy_source = "= 遗留文章标题\n\nThis is a legacy Volcengine post discussing 量子计算 and backfill-sentinel-xyz.\n\n#callout(kind: \"note\")[Legacy callout still renders.]\n";
    let legacy_html = "<style>.ignore-css-token { color: red; }</style><h1 id=\"h-legacy\">遗留文章标题</h1><p>This is a legacy Volcengine post discussing <em>量子计算</em> and <strong>backfill-sentinel-xyz</strong>.</p>";
    sqlx::query(
        "INSERT INTO posts (slug, title, summary, source_typ, rendered_html, toc_json, status, \
                            allow_pdf, template_version, content_hash, published_at, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, 'published', 1, 1, 'legacy-hash', ?, ?, ?)",
    )
    .bind("legacy-volcengine-post")
    .bind("遗留生产文章")
    .bind("迁移前已存在的文章摘要")
    .bind(legacy_source)
    .bind(legacy_html)
    .bind(r#"[{"level":1,"id":"h-legacy","text":"遗留文章标题"}]"#)
    .bind(legacy_ts)
    .bind(legacy_ts)
    .bind(legacy_ts)
    .execute(&legacy_pool)
    .await
    .unwrap();

    legacy_pool.close().await;

    // 2. Run full TyPress bootstrap(&cfg) -> applies 0002_features.sql and runs backfill_search_index
    let state = bootstrap(&cfg)
        .await
        .expect("bootstrap upgrade from 0001_init.sql to 0002_features.sql must succeed");
    let app = build_app(state.clone());

    // Confirm both migrations are recorded
    let mig_count: i64 =
        sqlx::query("SELECT COUNT(*) AS cnt FROM _sqlx_migrations WHERE success = 1")
            .fetch_one(&state.pool)
            .await
            .unwrap()
            .get("cnt");
    assert_eq!(mig_count, 2, "expected 0001 and 0002 migrations applied");

    // Confirm legacy post defaulted new columns cleanly and backfilled plain_text (stripping <style>)
    let upgraded = queries::get_post_by_slug(&state.pool, "legacy-volcengine-post")
        .await
        .unwrap()
        .expect("legacy post exists after migration");
    assert_eq!(upgraded.post.kind, "post");
    assert_eq!(upgraded.post.pinned, 0);
    assert_eq!(upgraded.post.allow_source, 0);
    assert!(upgraded.post.plain_text.contains("backfill-sentinel-xyz"));
    assert!(upgraded.post.plain_text.contains("量子计算"));
    assert!(
        !upgraded.post.plain_text.contains("ignore-css-token"),
        "backfill must strip <style> blocks from plain_text: {}",
        upgraded.post.plain_text
    );

    // 3. Legacy post is immediately searchable via `/api/search` (FTS5 >=3 chars & 2-char Chinese LIKE)
    for query in [
        "backfill-sentinel-xyz",
        "%E9%87%8F%E5%AD%90%E8%AE%A1%E7%AE%97", // 量子计算 (4 chars -> FTS5)
        "%E9%81%97%E7%95%99",                   // 遗留 (2 chars -> LIKE)
    ] {
        let (st, _, body) = send_req(
            &app,
            empty_req(Method::GET, &format!("/api/search?q={query}"), None, false),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let res: Value = serde_json::from_slice(&body).unwrap();
        let hits = res["results"].as_array().unwrap();
        assert_eq!(
            hits.len(),
            1,
            "expected legacy post to be searchable for `{query}`, got: {res}"
        );
        assert_eq!(hits[0]["slug"], "legacy-volcengine-post");
    }

    // 4. Legacy post renders HTML and exports valid PDF using the legacy template (no typress_doc)
    let (st, _, html_body) = send_req(
        &app,
        empty_req(Method::GET, "/posts/legacy-volcengine-post", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let html = String::from_utf8(html_body).unwrap();
    assert!(html.contains("Volcengine Legacy Blog"));
    assert!(html.contains("legacy-prod-css"));
    assert!(html.contains("遗留生产文章"));

    let (st, headers, pdf_body) = send_req(
        &app,
        empty_req(
            Method::GET,
            "/posts/legacy-volcengine-post/pdf",
            None,
            false,
        ),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "PDF export failed on migrated legacy post"
    );
    assert_eq!(
        headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("application/pdf")
    );
    assert!(
        pdf_body.starts_with(b"%PDF-"),
        "migrated legacy post PDF must start with %PDF-"
    );
}

#[tokio::test]
async fn test_concurrent_update_post_no_sqlite_busy() {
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
                "title": "Concurrent Post",
                "slug": "concurrent-post",
                "summary": "init",
                "source_typ": "Hello world.",
                "status": "published",
                "tags": ["concurrency"]
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let created: Value = serde_json::from_slice(&body).unwrap();
    let post_id = created["id"].as_i64().unwrap();

    let mut join_set = tokio::task::JoinSet::new();
    for i in 0..8 {
        let app_clone = app.clone();
        let cookie_clone = cookie.clone();
        join_set.spawn(async move {
            send_req(
                &app_clone,
                json_req(
                    Method::PUT,
                    &format!("/api/admin/posts/{post_id}"),
                    Some(&cookie_clone),
                    true,
                    json!({
                        "title": format!("Concurrent Post #{i}"),
                        "slug": "concurrent-post",
                        "summary": format!("summary {i}"),
                        "source_typ": format!("Body update iteration {i}."),
                        "status": "published",
                        "tags": ["concurrency"]
                    }),
                ),
            )
            .await
        });
    }

    while let Some(res) = join_set.join_next().await {
        let (st, _, resp_body) = res.expect("task should not panic");
        assert_eq!(
            st,
            StatusCode::OK,
            "concurrent update must succeed without SQLITE_BUSY/500, got: {}",
            String::from_utf8_lossy(&resp_body)
        );
    }
}

#[tokio::test]
async fn test_settings_preserve_omitted_giscus_and_invalidate_pdf_on_author_change() {
    let (dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    // 1. Configure Giscus initially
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
                "author_name": "Author A",
                "pdf_allowed_image_hosts": "img.saulchen.com",
                "uploader_config": { "mode": "disabled" },
                "giscus_repo": "owner/repo",
                "giscus_repo_id": "R_123",
                "giscus_category": "General",
                "giscus_category_id": "DIC_456"
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Seed a cached PDF file to verify full invalidation when author_name changes.
    let pdf_cache_dir = dir.path().join("pdf-cache");
    let fake_pdf = pdf_cache_dir.join("welcome-to-typress-0123456789abcdef.pdf");
    std::fs::write(&fake_pdf, b"%PDF-1.7 fake").unwrap();
    assert!(fake_pdf.exists());

    // 2. Update settings omitting giscus_* AND changing author_name
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::PUT,
            "/api/admin/settings",
            Some(&cookie),
            true,
            json!({
                "site_title": "TyPress Updated",
                "site_subtitle": "Sub",
                "site_url": "https://blog.example.com",
                "author_name": "Author B",
                "pdf_allowed_image_hosts": "img.saulchen.com",
                "uploader_config": { "mode": "disabled" }
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let updated: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(updated["giscus_repo"], "owner/repo");
    assert_eq!(updated["giscus_repo_id"], "R_123");
    assert_eq!(updated["giscus_category"], "General");
    assert_eq!(updated["giscus_category_id"], "DIC_456");
    assert!(
        !fake_pdf.exists(),
        "changing author_name must clear PDF cache"
    );

    // 3. Explicit empty strings clear giscus_*
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::PUT,
            "/api/admin/settings",
            Some(&cookie),
            true,
            json!({
                "site_title": "TyPress Updated",
                "site_subtitle": "Sub",
                "site_url": "https://blog.example.com",
                "author_name": "Author B",
                "pdf_allowed_image_hosts": "img.saulchen.com",
                "uploader_config": { "mode": "disabled" },
                "giscus_repo": "",
                "giscus_repo_id": "",
                "giscus_category": "",
                "giscus_category_id": ""
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cleared: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(cleared["giscus_repo"], "");
    assert_eq!(cleared["giscus_repo_id"], "");
    assert_eq!(cleared["giscus_category"], "");
    assert_eq!(cleared["giscus_category_id"], "");
}

#[tokio::test]
async fn test_backup_import_roundtrip_and_secret_preservation() {
    let (_dir, _cfg, state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    // Create a post to export
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            true,
            json!({
                "title": "Backup Sentinel",
                "slug": "backup-sentinel",
                "summary": "Round-trip summary",
                "source_typ": "Unique token backup-restore-xyz123 inside body.",
                "status": "published",
                "tags": ["backup", "rust"]
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let created: Value = serde_json::from_slice(&body).unwrap();
    let post_id = created["id"].as_i64().unwrap();

    // Export backup (contains masked "***" uploader secrets)
    let (st, _, export_bytes) = send_req(
        &app,
        empty_req(Method::GET, "/api/admin/export", Some(&cookie), false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let backup: Value = serde_json::from_slice(&export_bytes).unwrap();
    assert_eq!(
        backup["settings"]["uploader_config"]["auth_code"],
        MASKED_SECRET
    );

    // Delete the post and verify invalid template import is rejected with 400
    let (st, _, _) = send_req(
        &app,
        empty_req(
            Method::DELETE,
            &format!("/api/admin/posts/{post_id}"),
            Some(&cookie),
            true,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/import",
            Some(&cookie),
            true,
            json!({
                "mode": "skip_existing",
                "import_templates": true,
                "import_settings": false,
                "backup": {
                    "format_version": 1,
                    "templates": [{ "typst_code": "#let bad = (", "custom_css": "", "is_active": 1 }],
                    "posts": []
                }
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Import real backup with import_settings: true (masked secrets MUST NOT overwrite DB secrets)
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/import",
            Some(&cookie),
            true,
            json!({
                "mode": "skip_existing",
                "import_templates": false,
                "import_settings": true,
                "backup": backup
            }),
        ),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "import failed: {}",
        String::from_utf8_lossy(&body)
    );
    let res: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(res["created_posts"], 1);
    assert_eq!(res["skipped_posts"], 1); // welcome-to-typress already exists
    assert_eq!(res["settings_imported"], true);

    // Verify FTS search finds the restored post
    let (st, _, body) = send_req(
        &app,
        empty_req(
            Method::GET,
            "/api/search?q=backup-restore-xyz123",
            None,
            false,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let search_res: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(search_res["results"].as_array().unwrap().len(), 1);
    assert_eq!(search_res["results"][0]["slug"], "backup-sentinel");

    // Verify stored uploader secrets were preserved verbatim
    let settings = queries::get_site_settings(&state.pool).await.unwrap();
    let stored_uploader: UploaderConfig = serde_json::from_str(&settings.uploader_config).unwrap();
    assert_eq!(stored_uploader.auth_code, "super-secret-auth-code");
    assert_eq!(stored_uploader.api_token, "super-secret-api-token");

    // Import again in overwrite mode -> updates both posts
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/import",
            Some(&cookie),
            true,
            json!({
                "mode": "overwrite",
                "import_templates": false,
                "import_settings": false,
                "backup": backup
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let overwrite_res: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(overwrite_res["created_posts"], 0);
    assert_eq!(overwrite_res["updated_posts"], 2);
}
