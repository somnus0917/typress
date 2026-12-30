use std::time::Duration;

use axum::body::Body;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_TYPE, COOKIE, ETAG, IF_NONE_MATCH, REFERRER_POLICY, RETRY_AFTER,
    SET_COOKIE, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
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

    // 10. POST /api/auth/logout requires CSRF header (403 without, 200 with) and invalidates session
    let (status, _, _) = send_req(
        &app,
        empty_req(Method::POST, "/api/auth/logout", Some(&cookie), false),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "logout without CSRF header must be rejected");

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

fn extract_html_title(html: &str) -> &str {
    let start = html.find("<title>").expect("missing <title> tag") + "<title>".len();
    let rest = &html[start..];
    let end = rest.find("</title>").expect("missing </title> tag");
    &rest[..end]
}

fn assert_security_headers(headers: &axum::http::HeaderMap, context: &str) {
    assert_eq!(
        headers
            .get(X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff"),
        "missing X-Content-Type-Options on {context}"
    );
    assert_eq!(
        headers
            .get(REFERRER_POLICY)
            .and_then(|v| v.to_str().ok()),
        Some("strict-origin-when-cross-origin"),
        "missing Referrer-Policy on {context}"
    );
    assert_eq!(
        headers
            .get(X_FRAME_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("SAMEORIGIN"),
        "missing X-Frame-Options on {context}"
    );
}

async fn wait_for_recompile(app: &axum::Router, cookie: &str) -> Value {
    for _ in 0..80 {
        let (st, _, b) = send_req(
            app,
            empty_req(Method::GET, "/api/admin/recompile/status", Some(cookie), false),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let parsed: Value = serde_json::from_slice(&b).unwrap();
        if parsed["running"] == false {
            return parsed;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("recompile task did not finish in time");
}

fn multipart_upload_req(
    cookie: &str,
    filename: &str,
    part_content_type: &str,
    payload: &[u8],
) -> Request<Body> {
    let boundary = "----TyPressTestBoundary7MA4YWxkTrZu0gW";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\n\
             Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\n\
             Content-Type: {part_content_type}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(payload);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    Request::builder()
        .method(Method::POST)
        .uri("/api/admin/upload-image")
        .header(COOKIE, cookie)
        .header("x-requested-with", "typress")
        .header(
            CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .expect("build multipart upload request")
}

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
    assert_eq!(status, StatusCode::OK, "settings update failed: {}", String::from_utf8_lossy(&body));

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
    assert_eq!(status, StatusCode::CREATED, "create published post failed: {}", String::from_utf8_lossy(&body));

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
    assert!(post_html.contains(r#"<meta name="description" content="Custom SEO summary for post detail page.">"#));
    assert!(post_html.contains(r#"<link rel="canonical" href="https://blog.typress.test/posts/seo-deep-dive">"#));
    assert!(post_html.contains(r#"<meta property="og:title" content="SEO Deep Dive">"#));
    assert!(post_html.contains(r#"<meta property="og:type" content="article">"#));
    assert!(post_html.contains(r#"<meta property="og:description" content="Custom SEO summary for post detail page.">"#));
    assert!(post_html.contains(r#"<meta property="og:url" content="https://blog.typress.test/posts/seo-deep-dive">"#));

    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/archives", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let archives_html = String::from_utf8(body).unwrap();
    assert_eq!(extract_html_title(&archives_html), "归档 · TyPress");
    assert!(archives_html.contains(r#"<link rel="canonical" href="https://blog.typress.test/archives">"#));

    let (status, _, body) = send_req(&app, empty_req(Method::GET, "/tags", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let tags_html = String::from_utf8(body).unwrap();
    assert_eq!(extract_html_title(&tags_html), "标签 · TyPress");
    assert!(tags_html.contains(r#"<link rel="canonical" href="https://blog.typress.test/tags">"#));

    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/tags/web-perf", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let tag_detail_html = String::from_utf8(body).unwrap();
    assert_eq!(extract_html_title(&tag_detail_html), "# Web Perf · TyPress");
    assert!(tag_detail_html.contains(r#"<link rel="canonical" href="https://blog.typress.test/tags/web-perf">"#));

    let (status, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/this-page-does-not-exist", None, false),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let not_found_html = String::from_utf8(body).unwrap();
    assert_eq!(extract_html_title(&not_found_html), "404 Not Found · TyPress");
    assert!(!not_found_html.contains(r#"rel="canonical""#));

    // 2. GET /sitemap.xml
    let (status, headers, body) =
        send_req(&app, empty_req(Method::GET, "/sitemap.xml", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let ct = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.contains("application/xml"), "unexpected sitemap content-type: {ct}");
    let sitemap = String::from_utf8(body).unwrap();
    assert!(sitemap.contains(r#"<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">"#));
    assert!(sitemap.contains("<loc>https://blog.typress.test/</loc>"));
    assert!(sitemap.contains("<loc>https://blog.typress.test/archives</loc>"));
    assert!(sitemap.contains("<loc>https://blog.typress.test/tags</loc>"));
    assert!(sitemap.contains("<loc>https://blog.typress.test/posts/seo-deep-dive</loc>"));
    assert!(sitemap.contains("<lastmod>"));
    assert!(sitemap.contains("<loc>https://blog.typress.test/tags/rustlang</loc>"));
    assert!(sitemap.contains("<loc>https://blog.typress.test/tags/web-perf</loc>"));
    assert!(!sitemap.contains("hidden-draft-post"), "draft must not appear in sitemap.xml");
    assert!(!sitemap.contains("draftonlytag"), "draft-only tag must not appear in sitemap.xml");

    // 3. GET /robots.txt
    let (status, headers, body) =
        send_req(&app, empty_req(Method::GET, "/robots.txt", None, false)).await;
    assert_eq!(status, StatusCode::OK);
    let ct = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.contains("text/plain"), "unexpected robots.txt content-type: {ct}");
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
        assert_eq!(st, StatusCode::CREATED, "failed creating {slug}: {}", String::from_utf8_lossy(&b));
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
    for path in ["/", "/posts/nav-beta", "/api/auth/me", "/static/css/blog.css", "/robots.txt"] {
        let (st, headers, _) = send_req(&app, empty_req(Method::GET, path, None, false)).await;
        assert_eq!(st, StatusCode::OK, "expected 200 on {path}");
        assert_security_headers(&headers, path);
    }

    // Inspect middle post `/posts/nav-beta`
    let (status, headers, body) = send_req(
        &app,
        empty_req(Method::GET, "/posts/nav-beta", None, false),
    )
    .await;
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
    assert!(html.contains(" 字</span>"), "expected word count in post detail");
    assert!(html.contains("约 1 分钟阅读"), "expected reading time in post detail");
    assert!(html.contains("code-copy-btn"), "expected code copy button script");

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
    assert!(!html.contains("nav-draft-gap"), "draft must never appear in prev/next nav");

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
    for asset_path in [versioned_css_href.as_str(), "/static/admin/admin.js", "/admin"] {
        let (status, headers, body) =
            send_req(&app, empty_req(Method::GET, asset_path, None, false)).await;
        assert_eq!(status, StatusCode::OK, "asset {asset_path} should return 200");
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
        assert_eq!(status, StatusCode::NOT_MODIFIED, "expected 304 on {asset_path}");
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
        empty_req(Method::GET, "/api/admin/posts?page=99&per_page=10", Some(&cookie), false),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let list_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(list_json["page"], 1);
    assert_eq!(list_json["total_pages"], 1);
    let items = list_json["items"].as_array().unwrap();
    assert!(!items.is_empty(), "clamped admin post list must not be empty");
    assert!(
        items[0].get("source_typ").is_none() && items[0].get("rendered_html").is_none(),
        "list_post_summaries must not include heavy source_typ/rendered_html fields"
    );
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
    assert_eq!(status, StatusCode::OK, "valid template save failed: {}", String::from_utf8_lossy(&body));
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
async fn test_login_rate_limiting_per_ip_with_retry_after() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let throttled_ip = "203.0.113.77";
    let clean_ip = "198.51.100.88";

    // 10 failed attempts from the same CF-Connecting-IP return 401
    for attempt in 1..=10 {
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/auth/login")
            .header(CONTENT_TYPE, "application/json")
            .header("cf-connecting-ip", throttled_ip)
            .body(Body::from(
                json!({
                    "username": TEST_ADMIN_USER,
                    "password": "wrong-password"
                })
                .to_string(),
            ))
            .unwrap();
        let (status, _, _) = send_req(&app, req).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "attempt {attempt} should return 401 before limit is exceeded"
        );
    }

    // 11th attempt from same IP (even with valid password) returns 429 + Retry-After
    let blocked_req = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/login")
        .header(CONTENT_TYPE, "application/json")
        .header("cf-connecting-ip", throttled_ip)
        .body(Body::from(
            json!({
                "username": TEST_ADMIN_USER,
                "password": TEST_ADMIN_PASS
            })
            .to_string(),
        ))
        .unwrap();
    let (status, headers, body) = send_req(&app, blocked_req).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let retry_after: u64 = headers
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .expect("429 response must include Retry-After header")
        .parse()
        .expect("Retry-After must be a positive integer");
    assert!((1..=300).contains(&retry_after));
    let err_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(err_json["retry_after"].as_u64(), Some(retry_after));

    // A different client IP can still log in cleanly
    let other_req = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/login")
        .header(CONTENT_TYPE, "application/json")
        .header("cf-connecting-ip", clean_ip)
        .body(Body::from(
            json!({
                "username": TEST_ADMIN_USER,
                "password": TEST_ADMIN_PASS
            })
            .to_string(),
        ))
        .unwrap();
    let (status, _, _) = send_req(&app, other_req).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn test_upload_image_rejects_spoofed_svg_html() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    let spoofed_svg_req = multipart_upload_req(
        &cookie,
        "evil.svg",
        "image/svg+xml",
        b"<!DOCTYPE html><html><body><script>alert(1)</script></body></html>",
    );
    let (status, _, body) = send_req(&app, spoofed_svg_req).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "spoofed image/svg+xml containing HTML must be rejected: {}",
        String::from_utf8_lossy(&body)
    );
    let err_json: Value = serde_json::from_slice(&body).unwrap();
    assert!(
        err_json["error"]
            .as_str()
            .unwrap_or("")
            .contains("Unsupported or invalid image format"),
        "unexpected error body: {err_json}"
    );

    // Also verify spoofed image/png with non-PNG bytes is rejected
    let spoofed_png_req = multipart_upload_req(
        &cookie,
        "fake.png",
        "image/png",
        b"<script>alert('xss')</script>",
    );
    let (status, _, _) = send_req(&app, spoofed_png_req).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

