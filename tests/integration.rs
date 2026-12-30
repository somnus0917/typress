use std::time::Duration;

use axum::body::Body;
use axum::http::header::{COOKIE, CONTENT_TYPE, ETAG, IF_NONE_MATCH, SET_COOKIE};
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tempfile::TempDir;
use tower::ServiceExt;

use typress::config::Config;
use typress::db::queries;
use typress::uploader::{UploaderConfig, MASKED_SECRET};
use typress::{bootstrap, build_app, AppState, DEFAULT_GLOBAL_TEMPLATE};

const TEST_ADMIN_USER: &str = "admin";
const TEST_ADMIN_PASS: &str = "integration-test-secret-pass";

fn test_config(temp_dir: &TempDir) -> Config {
    Config {
        bind_addr: "127.0.0.1:0".to_string(),
        data_dir: temp_dir.path().to_path_buf(),
        admin_username: TEST_ADMIN_USER.to_string(),
        admin_password: Some(TEST_ADMIN_PASS.to_string()),
        admin_password_hash: None,
        cookie_secure: false,
        session_ttl_hours: 24,
        max_concurrent_compiles: 2,
        max_upload_mb: 15,
        cf_imgbed_base_url: "https://img.saulchen.com".to_string(),
        cf_imgbed_auth_code: Some("super-secret-auth-code".to_string()),
        cf_imgbed_api_token: Some("super-secret-api-token".to_string()),
    }
}

async fn setup_app() -> (TempDir, Config, AppState, axum::Router) {
    let dir = tempfile::tempdir().expect("create temp DATA_DIR");
    let cfg = test_config(&dir);
    let state = bootstrap(&cfg).await.expect("bootstrap TyPress");
    let app = build_app(state.clone());
    (dir, cfg, state, app)
}

async fn send_req(
    app: &axum::Router,
    req: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let resp = app.clone().oneshot(req).await.expect("oneshot request");
    let status = resp.status();
    let headers = resp.headers().clone();
    let body = resp
        .into_body()
        .collect()
        .await
        .expect("read response body")
        .to_bytes()
        .to_vec();
    (status, headers, body)
}

fn json_req(
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    with_csrf: bool,
    payload: Value,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(CONTENT_TYPE, "application/json");
    if let Some(c) = cookie {
        builder = builder.header(COOKIE, c);
    }
    if with_csrf {
        builder = builder.header("x-requested-with", "typress");
    }
    builder
        .body(Body::from(payload.to_string()))
        .expect("build json request")
}

fn empty_req(method: Method, uri: &str, cookie: Option<&str>, with_csrf: bool) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        builder = builder.header(COOKIE, c);
    }
    if with_csrf {
        builder = builder.header("x-requested-with", "typress");
    }
    builder.body(Body::empty()).expect("build empty request")
}

fn extract_cookie_pair(headers: &axum::http::HeaderMap) -> Option<String> {
    headers
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|raw| {
            let pair = raw.split(';').next()?.trim();
            if pair.starts_with("typress_session=") {
                Some(pair.to_string())
            } else {
                None
            }
        })
}

async fn login_admin(app: &axum::Router) -> String {
    let req = json_req(
        Method::POST,
        "/api/auth/login",
        None,
        false,
        json!({
            "username": TEST_ADMIN_USER,
            "password": TEST_ADMIN_PASS,
        }),
    );
    let (status, headers, body) = send_req(app, req).await;
    assert_eq!(status, StatusCode::OK, "login failed: {:?}", String::from_utf8_lossy(&body));

    let set_cookie = headers
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("Set-Cookie header present");
    assert!(set_cookie.contains("HttpOnly"), "cookie must be HttpOnly");
    assert!(set_cookie.contains("SameSite=Lax"), "cookie must be SameSite=Lax");
    assert!(set_cookie.contains("Path=/"), "cookie must have Path=/");

    let json: Value = serde_json::from_slice(&body).expect("parse login json");
    assert_eq!(json["authenticated"], true);
    assert_eq!(json["username"], TEST_ADMIN_USER);

    extract_cookie_pair(&headers).expect("typress_session cookie pair")
}

#[tokio::test]
async fn test_auth_and_csrf_guards() {
    let (_dir, _cfg, _state, app) = setup_app().await;

    // 1. Unauthenticated /api/auth/me reports authenticated: false
    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/api/auth/me", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let me: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(me["authenticated"], false);
    assert!(me["username"].is_null());

    // 2. Unauthenticated /api/admin/* endpoints must return 401
    for (method, path) in [
        (Method::GET, "/api/admin/posts"),
        (Method::POST, "/api/admin/posts"),
        (Method::GET, "/api/admin/template"),
        (Method::PUT, "/api/admin/template"),
        (Method::GET, "/api/admin/settings"),
        (Method::PUT, "/api/admin/settings"),
        (Method::POST, "/api/admin/preview"),
        (Method::POST, "/api/admin/preview/pdf"),
        (Method::GET, "/api/admin/recompile/status"),
    ] {
        let req = empty_req(method.clone(), path, None, true);
        let (status, _, _) = send_req(&app, req).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "expected 401 for unauthenticated {method} {path}"
        );
    }

    // 3. Invalid credentials return 401
    let bad_login = json_req(
        Method::POST,
        "/api/auth/login",
        None,
        false,
        json!({ "username": TEST_ADMIN_USER, "password": "wrong-password" }),
    );
    let (status, _, _) = send_req(&app, bad_login).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 4. Authenticated writes WITHOUT X-Requested-With: typress must return 403
    let cookie = login_admin(&app).await;

    let (status, _, _) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/preview",
            Some(&cookie),
            false,
            json!({ "title": "T", "source_typ": "= Hi" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _, _) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/posts",
            Some(&cookie),
            false,
            json!({ "title": "No CSRF", "source_typ": "= Body" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Wrong CSRF header value also returns 403
    let wrong_csrf = Request::builder()
        .method(Method::DELETE)
        .uri("/api/admin/posts/1")
        .header(COOKIE, &cookie)
        .header("x-requested-with", "wrong-value")
        .body(Body::empty())
        .unwrap();
    let (status, _, _) = send_req(&app, wrong_csrf).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Safe GET on /api/admin/* works without CSRF header
    let (status, _, _) = send_req(
        &app,
        empty_req(Method::GET, "/api/admin/posts", Some(&cookie), false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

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
    assert_eq!(status, StatusCode::CREATED, "create draft failed: {}", String::from_utf8_lossy(&body));
    let created: Value = serde_json::from_slice(&body).unwrap();
    let post_id = created["id"].as_i64().expect("created post id");
    assert_eq!(created["slug"], slug);

    // Draft must NOT appear on `/`, `/posts/{slug}`, `/archives`, or `/rss.xml`
    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let home_html = String::from_utf8(body).unwrap();
    assert!(!home_html.contains("Quantum Typst Guide"), "draft must not appear on /");

    let (status, _, _) = send_req(
        &app,
        empty_req(Method::GET, &format!("/posts/{slug}"), None, false),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "draft must 404 on /posts/{slug}");

    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/rss.xml", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!String::from_utf8(body).unwrap().contains("Quantum Typst Guide"));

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
    assert_eq!(status, StatusCode::OK, "publish failed: {}", String::from_utf8_lossy(&body));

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
    assert!(post_html.contains("#h-introduction"), "expected TOC anchor #h-introduction");
    assert!(post_html.contains("#h-visual-diagram"), "expected TOC anchor #h-visual-diagram");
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
    assert!(String::from_utf8(body).unwrap().contains("Quantum Typst Guide"));

    // Verify `/tags` and `/tags/{slug}`
    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/tags", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let tags_html = String::from_utf8(body).unwrap();
    assert!(tags_html.contains("Rust"));
    assert!(tags_html.contains("Typst Guide"));

    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/tags/rust", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8(body).unwrap().contains("Quantum Typst Guide"));

    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/tags/typst-guide", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8(body).unwrap().contains("Quantum Typst Guide"));

    // Verify `/rss.xml` and `/feed.xml`
    for feed_path in ["/rss.xml", "/feed.xml"] {
        let (status, headers, body) =
            send_req(&app, empty_req(Method::GET, feed_path, None, false)).await;
        assert_eq!(status, StatusCode::OK, "feed {feed_path} failed");
        let ct = headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(ct.contains("application/rss+xml"), "unexpected content-type for {feed_path}: {ct}");
        let xml = String::from_utf8(body).unwrap();
        assert!(xml.contains("<rss version=\"2.0\">"));
        assert!(xml.contains("<title>Quantum Typst Guide</title>"));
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
    assert_eq!(status, StatusCode::OK, "template update failed: {}", String::from_utf8_lossy(&body));
    let tpl_v2: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(tpl_v2["version"], 2);
    assert_eq!(tpl_v2["recompile_started"], true);

    // Wait for async recompile task to finish
    let mut final_recompile = Value::Null;
    for _ in 0..50 {
        let (st, _, b) = send_req(
            &app,
            empty_req(Method::GET, "/api/admin/recompile/status", Some(&cookie), false),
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
    assert_eq!(final_recompile["running"], false, "recompile did not finish in time");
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
    assert!(String::from_utf8(body).unwrap().contains("integration-v2-marker"));

    // Verify post template_version updated to 2
    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, &format!("/api/admin/posts/{post_id}"), Some(&cookie), false),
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
    assert_eq!(status, StatusCode::OK, "rollback failed: {}", String::from_utf8_lossy(&body));
    let rolled: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(rolled["version"], 3, "rollback must create higher monotonically increasing version");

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
    assert_eq!(status, StatusCode::OK, "PUT settings failed: {}", String::from_utf8_lossy(&body));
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
        .filter(|e| e.file_name().to_string_lossy().starts_with(&format!("{slug}-")))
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
        .filter(|e| e.file_name().to_string_lossy().starts_with(&format!("{slug}-")))
        .collect();
    assert!(
        cached_pdfs_after.is_empty(),
        "expected PDF cache for {slug} to be removed after delete"
    );

    // 10. POST /api/auth/logout invalidates session
    let (status, headers, body) = send_req(
        &app,
        empty_req(Method::POST, "/api/auth/logout", Some(&cookie), false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let logout_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(logout_json["ok"], true);
    let cleared = headers
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(cleared.contains("Max-Age=0"), "logout must clear session cookie");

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
async fn test_static_healthz_404_and_askama_xss_safety() {
    let (_dir, _cfg, _state, app) = setup_app().await;

    // /healthz
    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/healthz", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let health: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(health["status"], "ok");

    // /admin & SPA sub-route
    for path in ["/admin", "/admin/", "/admin/posts/editor"] {
        let (status, headers, body) = send_req(&app, empty_req(Method::GET, path, None, false)).await;
        assert_eq!(status, StatusCode::OK, "failed on {path}");
        let ct = headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(ct.contains("text/html"), "expected html for {path}, got {ct}");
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
    assert_eq!(status, StatusCode::CREATED, "create xss post failed: {}", String::from_utf8_lossy(&body));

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
