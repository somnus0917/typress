use std::str::FromStr;
use std::time::Duration;

use axum::body::Body;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, COOKIE, ETAG, IF_NONE_MATCH, REFERRER_POLICY,
    RETRY_AFTER, SET_COOKIE, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::Row;
use tempfile::TempDir;
use tower::ServiceExt;

use typress::auth;
use typress::config::Config;
use typress::db::queries;
use typress::uploader::{UploaderConfig, MASKED_SECRET};
use typress::{bootstrap, build_app, AppState, DEFAULT_CUSTOM_CSS, DEFAULT_GLOBAL_TEMPLATE};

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
        trust_proxy_headers: true,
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

async fn login_with_credentials(
    app: &axum::Router,
    username: &str,
    password: &str,
) -> (StatusCode, Option<String>) {
    let req = json_req(
        Method::POST,
        "/api/auth/login",
        None,
        false,
        json!({
            "username": username,
            "password": password,
        }),
    );
    let (status, headers, _) = send_req(app, req).await;
    (status, extract_cookie_pair(&headers))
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
    assert_eq!(status, StatusCode::CREATED, "create failed: {}", String::from_utf8_lossy(&body));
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
    assert_eq!(status, StatusCode::OK, "settings update failed: {}", String::from_utf8_lossy(&body));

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
    assert_ne!(etag_v2, etag_v3, "changing post title must invalidate PDF ETag");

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
    assert!(bad_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["severity"] == "error" && d["file"] == "template.typ"));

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
    assert!(String::from_utf8(html_body).unwrap().contains("Metadata works!"));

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
    assert_eq!(st, StatusCode::CREATED, "create post failed: {}", String::from_utf8_lossy(&body));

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
    assert_eq!(st, StatusCode::CREATED, "create page failed: {}", String::from_utf8_lossy(&body));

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
        empty_req(Method::GET, "/api/search?q=quantum-entanglement", None, false),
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
    assert!(zh_res["results"][0]["snippet_html"]
        .as_str()
        .unwrap()
        .contains("<mark>分布式共识</mark>"));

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
    assert!(zh2_res["results"][0]["snippet_html"]
        .as_str()
        .unwrap()
        .contains("<mark>图论</mark>"));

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
        zh1_items
            .iter()
            .any(|r| r["slug"] == "about-search" && r["kind"] == "page" && r["url"] == "/about-search" && r["kind_label"] == "页面"),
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
            empty_req(Method::GET, &format!("/api/search?q={forbidden_q}"), None, false),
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
    assert!(snippet.contains("<mark>matchtoken</mark>"), "got: {snippet}");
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
    assert!(search_html.contains("<mark>&lt;script&gt;</mark>"), "expected escaped mark in SSR search");
    assert!(!search_html.contains(r#"<script>alert("xss-search")</script>"#));

    // SSR /search empty state & valid query & home modal wiring
    let (st, _, body) = send_req(&app, empty_req(Method::GET, "/search", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    assert!(String::from_utf8(body).unwrap().contains("输入关键词开始搜索"));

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
async fn test_standalone_pages_routing_nav_sitemap_exclusions_and_reserved_slugs() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;

    // 1. Reserved slugs rejected with 400 for kind="page"
    for reserved in ["admin", "search", "api", "posts", "archives", "tags", "preview", "rss.xml"] {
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
    assert_eq!(st, StatusCode::CREATED, "create about page failed: {}", String::from_utf8_lossy(&body));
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
    assert!(sitemap.contains("/about</loc>"), "standalone page must appear in sitemap.xml");

    let (st, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/search?q=standalone-about-sentinel", None, false),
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
            !xml.contains("standalone-about-sentinel") && !xml.contains("Standalone about summary marker."),
            "standalone page must not appear in {feed_path}"
        );
    }

    // 6. Admin filter `?kind=page` vs `?kind=post`
    let (st, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/admin/posts?kind=page", Some(&cookie), false),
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
        empty_req(Method::GET, "/api/admin/posts?kind=post", Some(&cookie), false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let posts_list: Value = serde_json::from_slice(&body).unwrap();
    assert!(posts_list["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["kind"] == "post"));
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
    assert_eq!(st, StatusCode::CREATED, "create pinned failed: {}", String::from_utf8_lossy(&body));
    let pinned_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        pinned_json["post"]["published_at"],
        "2025-02-01T00:00:00+00:00",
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
    assert_eq!(st, StatusCode::CREATED, "create newer failed: {}", String::from_utf8_lossy(&body));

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
    assert_eq!(st, StatusCode::CREATED, "create scheduled failed: {}", String::from_utf8_lossy(&body));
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
    assert!(!home.contains("future-launch"), "future scheduled post must be hidden on /");

    // Future scheduled post hidden across all public endpoints
    for hidden_path in [
        "/posts/future-launch",
        "/posts/future-launch/pdf",
        "/posts/future-launch/source.typ",
    ] {
        let (st, _, _) = send_req(&app, empty_req(Method::GET, hidden_path, None, false)).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "future post must 404 on {hidden_path}");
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
    assert_eq!(st, StatusCode::OK, "reschedule failed: {}", String::from_utf8_lossy(&body));

    let (st, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/posts/future-launch", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(String::from_utf8(body).unwrap().contains("future-launch-body-token"));

    let (st, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/search?q=future-launch-body-token", None, false),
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
    assert!(headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("text/plain"));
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
    assert!(String::from_utf8(html_with_src)
        .unwrap()
        .contains(r#"href="/posts/pinned-older/source.typ""#));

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
    assert!(!String::from_utf8(html_no_src)
        .unwrap()
        .contains("/posts/newer-normal/source.typ"));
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
    assert!(serde_json::from_slice::<Value>(&body).unwrap()["revisions"]
        .as_array()
        .unwrap()
        .is_empty());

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
    assert_eq!(revs[1]["source_len"].as_i64(), Some(src_v1.chars().count() as i64));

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
    assert_eq!(st, StatusCode::OK, "restore failed: {}", String::from_utf8_lossy(&body));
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
    assert!(String::from_utf8(body)
        .unwrap()
        .contains("Original alpha revision sentinel."));

    let (st, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/search?q=alpha%20revision%20sentinel", None, false),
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
    assert!(serde_json::from_slice::<Value>(&body).unwrap()["tokens"]
        .as_array()
        .unwrap()
        .is_empty());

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
    assert_eq!(st, StatusCode::OK, "create preview token failed: {}", String::from_utf8_lossy(&body));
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
    assert!(html.contains(r#"class="preview-banner""#), "missing .preview-banner");
    assert!(html.contains("Unpublished Draft Secret"));
    assert!(html.contains("<math"));
    assert!(
        !html.contains(r#"id="giscus-container""#)
            && !html.contains(r#"class="giscus-section""#)
            && !html.contains(r#"data-repo="owner/repo""#),
        "preview must suppress Giscus section and container"
    );
    assert!(!html.contains("下载 PDF"), "preview must disable PDF button");
    assert!(!html.contains("源码 .typ"), "preview must disable source button");

    // robots.txt disallows /preview/
    let (st, _, robots_body) =
        send_req(&app, empty_req(Method::GET, "/robots.txt", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    assert!(String::from_utf8(robots_body)
        .unwrap()
        .contains("Disallow: /preview/"));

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
async fn test_account_security_password_change_and_session_management() {
    // Part A: Env-managed password instance rejects password change with 400 & supports revoking other sessions
    {
        let (_dir, _cfg, _state, app) = setup_app().await;
        let cookie_a = login_admin(&app).await;
        let cookie_b = login_admin(&app).await;

        let (st, _, body) = send_req(
            &app,
            empty_req(Method::GET, "/api/admin/account/sessions", Some(&cookie_a), false),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let sec: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(sec["password_managed_by_env"], true);
        let sessions = sec["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions.iter().filter(|s| s["is_current"] == true).count(), 1);
        assert_eq!(sessions.iter().filter(|s| s["is_current"] == false).count(), 1);

        // Env-managed password change -> 400
        let (st, _, _) = send_req(
            &app,
            json_req(
                Method::PUT,
                "/api/admin/account/password",
                Some(&cookie_a),
                true,
                json!({
                    "current_password": TEST_ADMIN_PASS,
                    "new_password": "new-password-should-fail-400"
                }),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Revoke other sessions keeps cookie_a valid and invalidates cookie_b
        let (st, _, body) = send_req(
            &app,
            empty_req(
                Method::DELETE,
                "/api/admin/account/sessions/others",
                Some(&cookie_a),
                true,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let rev: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(rev["ok"], true);
        assert_eq!(rev["revoked"], 1);

        let (st_a, _, body_a) = send_req(
            &app,
            empty_req(Method::GET, "/api/admin/account/sessions", Some(&cookie_a), false),
        )
        .await;
        assert_eq!(st_a, StatusCode::OK);
        assert_eq!(
            serde_json::from_slice::<Value>(&body_a).unwrap()["sessions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let (st_b, _, _) = send_req(
            &app,
            empty_req(Method::GET, "/api/admin/account/sessions", Some(&cookie_b), false),
        )
        .await;
        assert_eq!(st_b, StatusCode::UNAUTHORIZED);
    }

    // Part B: DB-managed password instance (admin_password: None, admin_password_hash: None)
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut cfg = test_config(&dir);
        cfg.admin_password = None;
        cfg.admin_password_hash = None;

        // Seed an initial known DB password hash before bootstrap
        let initial_pass = "initial-db-password-123";
        let updated_pass = "rotated-db-password-456";
        {
            cfg.ensure_dirs().unwrap();
            let pool = typress::db::init_pool(&cfg.db_path()).await.unwrap();
            let initial_hash = auth::hash_password(initial_pass).unwrap();
            queries::set_setting(&pool, auth::ADMIN_PASSWORD_HASH_SETTING, &initial_hash)
                .await
                .unwrap();
            pool.close().await;
        }

        let state = bootstrap(&cfg).await.expect("bootstrap DB-managed app");
        let app = build_app(state);

        let (st1, c1) = login_with_credentials(&app, TEST_ADMIN_USER, initial_pass).await;
        assert_eq!(st1, StatusCode::OK);
        let cookie1 = c1.expect("cookie1");

        let (st2, c2) = login_with_credentials(&app, TEST_ADMIN_USER, initial_pass).await;
        assert_eq!(st2, StatusCode::OK);
        let cookie2 = c2.expect("cookie2");

        // Confirm password_managed_by_env == false
        let (st, _, body) = send_req(
            &app,
            empty_req(Method::GET, "/api/admin/account/sessions", Some(&cookie1), false),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap()["password_managed_by_env"],
            false
        );

        // Too-short new password (<8 chars) rejected with 400
        let (st, _, _) = send_req(
            &app,
            json_req(
                Method::PUT,
                "/api/admin/account/password",
                Some(&cookie1),
                true,
                json!({
                    "current_password": initial_pass,
                    "new_password": "short"
                }),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Wrong current password rejected with 400
        let (st, _, _) = send_req(
            &app,
            json_req(
                Method::PUT,
                "/api/admin/account/password",
                Some(&cookie1),
                true,
                json!({
                    "current_password": "wrong-current-pass",
                    "new_password": updated_pass
                }),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // Valid password change with revoke_other_sessions: true takes effect immediately without restart
        let (st, _, body) = send_req(
            &app,
            json_req(
                Method::PUT,
                "/api/admin/account/password",
                Some(&cookie1),
                true,
                json!({
                    "current_password": initial_pass,
                    "new_password": updated_pass,
                    "revoke_other_sessions": true
                }),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "password change failed: {}", String::from_utf8_lossy(&body));
        let changed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(changed["ok"], true);
        assert_eq!(changed["revoked"], 1);

        // cookie2 revoked, cookie1 still valid
        let (st_c2, _, _) = send_req(
            &app,
            empty_req(Method::GET, "/api/admin/posts", Some(&cookie2), false),
        )
        .await;
        assert_eq!(st_c2, StatusCode::UNAUTHORIZED);
        let (st_c1, _, _) = send_req(
            &app,
            empty_req(Method::GET, "/api/admin/posts", Some(&cookie1), false),
        )
        .await;
        assert_eq!(st_c1, StatusCode::OK);

        // Old password immediately rejected without restart
        let (st_old, _) = login_with_credentials(&app, TEST_ADMIN_USER, initial_pass).await;
        assert_eq!(st_old, StatusCode::UNAUTHORIZED);

        // New password immediately accepted without restart
        let (st_new, c_new) = login_with_credentials(&app, TEST_ADMIN_USER, updated_pass).await;
        assert_eq!(st_new, StatusCode::OK);
        assert!(c_new.is_some());

        // Persisted across simulated restart (re-bootstrap same data_dir)
        let restarted_state = bootstrap(&cfg).await.expect("re-bootstrap");
        let restarted_app = build_app(restarted_state);
        let (st_old_r, _) =
            login_with_credentials(&restarted_app, TEST_ADMIN_USER, initial_pass).await;
        assert_eq!(st_old_r, StatusCode::UNAUTHORIZED);
        let (st_new_r, _) =
            login_with_credentials(&restarted_app, TEST_ADMIN_USER, updated_pass).await;
        assert_eq!(st_new_r, StatusCode::OK);
    }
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
        empty_req(Method::GET, "/api/admin/template/default", Some(&cookie), false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let def_tpl: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(def_tpl["typst_code"].as_str(), Some(DEFAULT_GLOBAL_TEMPLATE));
    assert_eq!(def_tpl["custom_css"].as_str(), Some(DEFAULT_CUSTOM_CSS));
    assert!(def_tpl["typst_code"].as_str().unwrap().contains("typress_doc"));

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
    assert_eq!(st, StatusCode::OK, "settings failed: {}", String::from_utf8_lossy(&body));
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
    assert!(headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("application/json"));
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
    assert!(exported_posts.iter().any(|p| p["slug"] == "welcome-to-typress"));
    assert!(exported_posts
        .iter()
        .any(|p| p["slug"] == "colophon" && p["kind"] == "page"));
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
    let mig_count: i64 = sqlx::query("SELECT COUNT(*) AS cnt FROM _sqlx_migrations WHERE success = 1")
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
        empty_req(Method::GET, "/posts/legacy-volcengine-post/pdf", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "PDF export failed on migrated legacy post");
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
    assert!(!fake_pdf.exists(), "changing author_name must clear PDF cache");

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
async fn test_change_password_rate_limit_returns_429() {
    let dir = tempfile::tempdir().expect("create temp DATA_DIR");
    let initial_hash = auth::hash_password("initial-db-password").unwrap();
    let cfg = Config {
        bind_addr: "127.0.0.1:0".to_string(),
        data_dir: dir.path().to_path_buf(),
        admin_username: TEST_ADMIN_USER.to_string(),
        admin_password: None,
        admin_password_hash: None,
        cookie_secure: false,
        session_ttl_hours: 24,
        max_concurrent_compiles: 2,
        max_upload_mb: 15,
        cf_imgbed_base_url: "https://img.saulchen.com".to_string(),
        cf_imgbed_auth_code: None,
        cf_imgbed_api_token: None,
        trust_proxy_headers: true,
    };
    let state = bootstrap(&cfg).await.expect("bootstrap");
    queries::set_setting(&state.pool, auth::ADMIN_PASSWORD_HASH_SETTING, &initial_hash)
        .await
        .unwrap();
    *state.admin_password_hash.write() = initial_hash;
    let app = build_app(state);

    let (st, headers, _) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/auth/login",
            None,
            false,
            json!({ "username": TEST_ADMIN_USER, "password": "initial-db-password" }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = extract_cookie_pair(&headers).unwrap();

    for _ in 0..10 {
        let (st, _, _) = send_req(
            &app,
            json_req(
                Method::PUT,
                "/api/admin/account/password",
                Some(&cookie),
                true,
                json!({
                    "current_password": "wrong-password",
                    "new_password": "brand-new-strong-password",
                    "revoke_other_sessions": false
                }),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }

    let (st, headers, _) = send_req(
        &app,
        json_req(
            Method::PUT,
            "/api/admin/account/password",
            Some(&cookie),
            true,
            json!({
                "current_password": "wrong-password",
                "new_password": "brand-new-strong-password",
                "revoke_other_sessions": false
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
    assert!(headers.get(RETRY_AFTER).is_some());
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
    assert_eq!(st, StatusCode::OK, "import failed: {}", String::from_utf8_lossy(&body));
    let res: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(res["created_posts"], 1);
    assert_eq!(res["skipped_posts"], 1); // welcome-to-typress already exists
    assert_eq!(res["settings_imported"], true);

    // Verify FTS search finds the restored post
    let (st, _, body) = send_req(
        &app,
        empty_req(Method::GET, "/api/search?q=backup-restore-xyz123", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let search_res: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(search_res["results"].as_array().unwrap().len(), 1);
    assert_eq!(search_res["results"][0]["slug"], "backup-sentinel");

    // Verify stored uploader secrets were preserved verbatim
    let settings = queries::get_site_settings(&state.pool).await.unwrap();
    let stored_uploader: UploaderConfig =
        serde_json::from_str(&settings.uploader_config).unwrap();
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

#[tokio::test]
async fn test_security_headers_csp_and_offline_cm6_bundle() {
    let (_dir, _cfg, _state, app) = setup_app().await;

    // 1. Public HTML gets public CSP allowing giscus.app + Permissions-Policy
    let (st, headers, _) = send_req(&app, empty_req(Method::GET, "/", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let pub_csp = headers
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .expect("public HTML must include CSP");
    assert!(pub_csp.contains("https://giscus.app"));
    assert_eq!(
        headers.get("permissions-policy").and_then(|v| v.to_str().ok()),
        Some("camera=(), microphone=(), geolocation=(), payment=()")
    );

    // 2. /admin HTML gets stricter admin CSP (no giscus.app, no esm.sh)
    let (st, headers, _) = send_req(&app, empty_req(Method::GET, "/admin", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let admin_csp = headers
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .expect("/admin HTML must include CSP");
    assert!(!admin_csp.contains("giscus.app"));
    assert!(!admin_csp.contains("esm.sh"));
    assert!(admin_csp.contains("frame-src 'none'"));

    // 3. PDF response has Permissions-Policy and NO CSP (so built-in PDF viewers work)
    let (st, headers, pdf_body) = send_req(
        &app,
        empty_req(Method::GET, "/posts/welcome-to-typress/pdf", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(pdf_body.starts_with(b"%PDF-"));
    assert!(headers.get("permissions-policy").is_some());
    assert!(
        headers.get("content-security-policy").is_none(),
        "PDF responses must NOT include CSP header"
    );

    // 4. Offline CM6 + Typst bundle is served and admin.js has zero esm.sh references
    let (st, _, cm_body) = send_req(
        &app,
        empty_req(Method::GET, "/static/admin/vendor/cm6-typst.js", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(cm_body.len() > 10_000, "CM6 bundle should be non-trivial");

    let (st, _, admin_js_body) = send_req(
        &app,
        empty_req(Method::GET, "/static/admin/admin.js", None, false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_js = String::from_utf8(admin_js_body).unwrap();
    assert!(!admin_js.contains("esm.sh"));
    assert!(admin_js.contains("/static/admin/vendor/cm6-typst.js"));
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
    assert!(admin_html.contains(&format!("/static/admin/admin.js?v={ver}")));

    // 3. Public CSS includes safe-area insets and mobile nav panel rules
    let (st, _, blog_css_body) =
        send_req(&app, empty_req(Method::GET, "/static/css/blog.css", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let blog_css = String::from_utf8(blog_css_body).unwrap();
    assert!(blog_css.contains("safe-area-inset-"));
    assert!(blog_css.contains(".mobile-nav-panel"));

    // 4. Admin CSS includes <=640px responsive rules, cards view, and safe-area support
    let (st, _, admin_css_body) =
        send_req(&app, empty_req(Method::GET, "/static/admin/admin.css", None, false)).await;
    assert_eq!(st, StatusCode::OK);
    let admin_css = String::from_utf8(admin_css_body).unwrap();
    assert!(admin_css.contains("@media (max-width: 640px)"));
    assert!(admin_css.contains(".posts-cards"));
    assert!(admin_css.contains(".admin-mobile-topbar"));
    assert!(admin_css.contains(".diff-lineno-single"));
    assert!(admin_css.contains("flex: 0 0 auto;"));
}

