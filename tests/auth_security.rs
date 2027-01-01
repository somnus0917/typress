mod common;

use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::http::header::COOKIE;
use axum::http::header::HOST;
use axum::http::header::ORIGIN;
use axum::http::header::REFERER;
use axum::http::header::RETRY_AFTER;
use serde_json::Value;
use serde_json::json;
use typress::auth;
use typress::bootstrap;
use typress::build_app;
use typress::config::Config;
use typress::db::queries;

use common::*;

#[tokio::test]
async fn test_auth_and_csrf_guards() {
    let (_dir, _cfg, _state, app) = setup_app().await;

    // 1. Unauthenticated /api/auth/me reports authenticated: false
    let (status, _, body) =
        send_req(&app, empty_req(Method::GET, "/api/auth/me", None, false)).await;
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

#[tokio::test]
async fn test_account_security_password_change_and_session_management() {
    // Part A: Env-managed password instance rejects password change with 400 & supports revoking other sessions
    {
        let (_dir, _cfg, _state, app) = setup_app().await;
        let cookie_a = login_admin(&app).await;
        let cookie_b = login_admin(&app).await;

        let (st, _, body) = send_req(
            &app,
            empty_req(
                Method::GET,
                "/api/admin/account/sessions",
                Some(&cookie_a),
                false,
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let sec: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(sec["password_managed_by_env"], true);
        let sessions = sec["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 2);
        assert_eq!(
            sessions.iter().filter(|s| s["is_current"] == true).count(),
            1
        );
        assert_eq!(
            sessions.iter().filter(|s| s["is_current"] == false).count(),
            1
        );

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
            empty_req(
                Method::GET,
                "/api/admin/account/sessions",
                Some(&cookie_a),
                false,
            ),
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
            empty_req(
                Method::GET,
                "/api/admin/account/sessions",
                Some(&cookie_b),
                false,
            ),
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
            empty_req(
                Method::GET,
                "/api/admin/account/sessions",
                Some(&cookie1),
                false,
            ),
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
        assert_eq!(
            st,
            StatusCode::OK,
            "password change failed: {}",
            String::from_utf8_lossy(&body)
        );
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
        trusted_proxy_hops: 1,
        compile_timeout_secs: 15,
        compile_memory_limit_mb: 384,
        compile_worker_exe: None,
    };
    let state = bootstrap(&cfg).await.expect("bootstrap");
    queries::set_setting(
        &state.pool,
        auth::ADMIN_PASSWORD_HASH_SETTING,
        &initial_hash,
    )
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
        headers
            .get("permissions-policy")
            .and_then(|v| v.to_str().ok()),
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
    assert!(admin_csp.contains("script-src 'self';"));
    assert!(!admin_csp.contains("script-src 'self' 'unsafe-inline'"));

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
        empty_req(
            Method::GET,
            "/static/admin/vendor/cm6-typst.js",
            None,
            false,
        ),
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
async fn test_per_session_csrf_token_and_same_origin_enforcement() {
    let (_dir, _cfg, _state, app) = setup_app().await;
    let cookie = login_admin(&app).await;
    let csrf = csrf_token_for_cookie(&cookie).expect("csrf token");

    // /api/auth/me exposes the same per-session csrf_token
    let (st, _, me_body) = send_req(
        &app,
        empty_req(Method::GET, "/api/auth/me", Some(&cookie), false),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let me: Value = serde_json::from_slice(&me_body).unwrap();
    assert_eq!(me["csrf_token"].as_str(), Some(csrf.as_str()));

    // Missing X-CSRF-Token (even with X-Requested-With: typress) -> 403
    let req_no_tok = Request::builder()
        .method(Method::POST)
        .uri("/api/admin/posts")
        .header(COOKIE, &cookie)
        .header(CONTENT_TYPE, "application/json")
        .header("x-requested-with", "typress")
        .body(Body::from(
            json!({ "title": "No Token", "source_typ": "Hi" }).to_string(),
        ))
        .unwrap();
    let (st, _, _) = send_req(&app, req_no_tok).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Wrong X-CSRF-Token -> 403
    let req_bad_tok = Request::builder()
        .method(Method::POST)
        .uri("/api/admin/posts")
        .header(COOKIE, &cookie)
        .header(CONTENT_TYPE, "application/json")
        .header("x-requested-with", "typress")
        .header(
            auth::CSRF_TOKEN_HEADER_NAME,
            "00000000000000000000000000000000",
        )
        .body(Body::from(
            json!({ "title": "Bad Token", "source_typ": "Hi" }).to_string(),
        ))
        .unwrap();
    let (st, _, _) = send_req(&app, req_bad_tok).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Cross-origin Origin header -> 403 on admin write
    let req_cross_origin = Request::builder()
        .method(Method::POST)
        .uri("/api/admin/posts")
        .header(COOKIE, &cookie)
        .header(HOST, "blog.example.com")
        .header(ORIGIN, "https://evil.example.net")
        .header(CONTENT_TYPE, "application/json")
        .header("x-requested-with", "typress")
        .header(auth::CSRF_TOKEN_HEADER_NAME, &csrf)
        .body(Body::from(
            json!({ "title": "Evil", "source_typ": "Hi" }).to_string(),
        ))
        .unwrap();
    let (st, _, _) = send_req(&app, req_cross_origin).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Cross-site Sec-Fetch-Site -> 403 on admin write
    let req_sfs = Request::builder()
        .method(Method::POST)
        .uri("/api/admin/posts")
        .header(COOKIE, &cookie)
        .header(HOST, "blog.example.com")
        .header("sec-fetch-site", "cross-site")
        .header(CONTENT_TYPE, "application/json")
        .header("x-requested-with", "typress")
        .header(auth::CSRF_TOKEN_HEADER_NAME, &csrf)
        .body(Body::from(
            json!({ "title": "Evil", "source_typ": "Hi" }).to_string(),
        ))
        .unwrap();
    let (st, _, _) = send_req(&app, req_sfs).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Cross-origin login -> 403
    let req_login_csrf = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/login")
        .header(HOST, "blog.example.com")
        .header(ORIGIN, "https://evil.example.net")
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "username": TEST_ADMIN_USER, "password": TEST_ADMIN_PASS }).to_string(),
        ))
        .unwrap();
    let (st, _, _) = send_req(&app, req_login_csrf).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Same-origin Referer + valid CSRF token + X-Requested-With -> 201 Created
    let req_ok = Request::builder()
        .method(Method::POST)
        .uri("/api/admin/posts")
        .header(COOKIE, &cookie)
        .header(HOST, "blog.example.com")
        .header(REFERER, "https://blog.example.com/admin")
        .header(CONTENT_TYPE, "application/json")
        .header("x-requested-with", "typress")
        .header(auth::CSRF_TOKEN_HEADER_NAME, &csrf)
        .body(Body::from(json!({ "title": "Same Origin Post", "slug": "same-origin-post", "source_typ": "OK", "status": "published" }).to_string()))
        .unwrap();
    let (st, _, _) = send_req(&app, req_ok).await;
    assert_eq!(st, StatusCode::CREATED);

    // Logout without X-CSRF-Token -> 403
    let logout_bad = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/logout")
        .header(COOKIE, &cookie)
        .header("x-requested-with", "typress")
        .body(Body::empty())
        .unwrap();
    let (st, _, _) = send_req(&app, logout_bad).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Logout with valid token -> 200
    let (st, _, _) = send_req(
        &app,
        empty_req(Method::POST, "/api/auth/logout", Some(&cookie), true),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn test_rate_limit_blocks_forged_proxy_headers_and_xff_spoofing() {
    // Part A: trust_proxy_headers = false ignores forged CF-Connecting-IP and X-Forwarded-For.
    {
        let dir = tempfile::tempdir().expect("create temp DATA_DIR");
        let mut cfg = test_config(&dir);
        cfg.trust_proxy_headers = false;
        let state = bootstrap(&cfg).await.expect("bootstrap");
        let app = build_app(state);
        let peer: std::net::SocketAddr = "198.51.100.77:12345".parse().unwrap();

        for attempt in 1..=10 {
            let mut req = Request::builder()
                .method(Method::POST)
                .uri("/api/auth/login")
                .header(CONTENT_TYPE, "application/json")
                .header("cf-connecting-ip", format!("203.0.113.{attempt}"))
                .header("x-forwarded-for", format!("192.0.2.{attempt}"))
                .body(Body::from(
                    json!({ "username": TEST_ADMIN_USER, "password": "wrong-password" })
                        .to_string(),
                ))
                .unwrap();
            req.extensions_mut()
                .insert(axum::extract::ConnectInfo(peer));
            let (st, _, _) = send_req(&app, req).await;
            assert_eq!(st, StatusCode::UNAUTHORIZED, "attempt {attempt}");
        }

        let mut req_blocked = Request::builder()
            .method(Method::POST)
            .uri("/api/auth/login")
            .header(CONTENT_TYPE, "application/json")
            .header("cf-connecting-ip", "203.0.113.250")
            .header("x-forwarded-for", "192.0.2.250")
            .body(Body::from(
                json!({ "username": TEST_ADMIN_USER, "password": TEST_ADMIN_PASS }).to_string(),
            ))
            .unwrap();
        req_blocked
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(peer));
        let (st, _, _) = send_req(&app, req_blocked).await;
        assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
    }

    // Part B: trust_proxy_headers = true with trusted_proxy_hops = 1 walks XFF right-to-left.
    {
        let dir = tempfile::tempdir().expect("create temp DATA_DIR");
        let mut cfg = test_config(&dir);
        cfg.trust_proxy_headers = true;
        cfg.trusted_proxy_hops = 1;
        let state = bootstrap(&cfg).await.expect("bootstrap");
        let app = build_app(state);

        for attempt in 1..=10 {
            let req = Request::builder()
                .method(Method::POST)
                .uri("/api/auth/login")
                .header(CONTENT_TYPE, "application/json")
                .header(
                    "x-forwarded-for",
                    format!("192.0.2.{attempt}, 203.0.113.88"),
                )
                .body(Body::from(
                    json!({ "username": TEST_ADMIN_USER, "password": "wrong-password" })
                        .to_string(),
                ))
                .unwrap();
            let (st, _, _) = send_req(&app, req).await;
            assert_eq!(st, StatusCode::UNAUTHORIZED, "attempt {attempt}");
        }

        let req_blocked = Request::builder()
            .method(Method::POST)
            .uri("/api/auth/login")
            .header(CONTENT_TYPE, "application/json")
            .header("x-forwarded-for", "192.0.2.250, 203.0.113.88")
            .body(Body::from(
                json!({ "username": TEST_ADMIN_USER, "password": TEST_ADMIN_PASS }).to_string(),
            ))
            .unwrap();
        let (st, _, _) = send_req(&app, req_blocked).await;
        assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);

        // Distinct rightmost client IP still succeeds.
        let req_other = Request::builder()
            .method(Method::POST)
            .uri("/api/auth/login")
            .header(CONTENT_TYPE, "application/json")
            .header("x-forwarded-for", "192.0.2.250, 203.0.113.89")
            .body(Body::from(
                json!({ "username": TEST_ADMIN_USER, "password": TEST_ADMIN_PASS }).to_string(),
            ))
            .unwrap();
        let (st, _, _) = send_req(&app, req_other).await;
        assert_eq!(st, StatusCode::OK);
    }
}

#[tokio::test]
async fn test_compile_worker_defends_against_memory_bomb_and_cpu_timeout() {
    let dir = tempfile::tempdir().expect("create temp DATA_DIR");
    let mut cfg = test_config(&dir);
    cfg.compile_timeout_secs = 3;
    cfg.compile_memory_limit_mb = 256;
    cfg.compile_worker_exe = Some(std::path::PathBuf::from(env!("CARGO_BIN_EXE_typress")));

    let state = bootstrap(&cfg).await.expect("bootstrap with worker exe");
    let app = build_app(state);
    let cookie = login_admin(&app).await;

    // 1. Normal HTML preview succeeds via worker subprocess.
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/preview",
            Some(&cookie),
            true,
            json!({ "title": "Normal", "source_typ": "= Hello Worker\n\n$E = m c^2$" }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["ok"], true, "normal HTML preview failed: {v}");

    // 2. Normal PDF preview succeeds via worker subprocess.
    let (st, _, pdf_bytes) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/preview/pdf",
            Some(&cookie),
            true,
            json!({ "title": "Normal PDF", "source_typ": "= PDF Check\n\nOK." }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        pdf_bytes.starts_with(b"%PDF-"),
        "expected PDF header from worker"
    );

    // 3. Sandbox read error does not leak "searched at /etc/passwd".
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/preview",
            Some(&cookie),
            true,
            json!({ "title": "Sandbox", "source_typ": "#read(\"/etc/passwd\")" }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["ok"], false);
    let diag_text = v["diagnostics"].to_string();
    assert!(
        !diag_text.contains("searched at /etc/passwd"),
        "unexpected path leak in diagnostics: {diag_text}"
    );

    // 4. Memory bomb fails cleanly without killing the server.
    let start_mem = std::time::Instant::now();
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/preview",
            Some(&cookie),
            true,
            json!({ "title": "MemBomb", "source_typ": "#range(300000000).map(x => x*2).len()" }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let mem_elapsed = start_mem.elapsed();
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["ok"], false, "memory bomb must fail: {v}");
    assert!(
        mem_elapsed < std::time::Duration::from_secs(10),
        "memory bomb took too long: {mem_elapsed:?}"
    );
    let mem_diags = v["diagnostics"].to_string().to_ascii_lowercase();
    assert!(
        mem_diags.contains("memory")
            || mem_diags.contains("aborted")
            || mem_diags.contains("timed out"),
        "expected memory/abort/timeout diagnostic, got: {mem_diags}"
    );

    // 5. CPU loop bomb terminates around the 3s timeout.
    let start_cpu = std::time::Instant::now();
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/preview",
            Some(&cookie),
            true,
            json!({
                "title": "CpuBomb",
                "source_typ": "#let s = 0\n#for i in range(5000) { for j in range(5000) { s = calc.rem(s + i + j, 97) } }\n#s"
            }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cpu_elapsed = start_cpu.elapsed();
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["ok"], false, "CPU bomb must fail: {v}");
    assert!(
        cpu_elapsed < std::time::Duration::from_secs(10),
        "CPU bomb took too long: {cpu_elapsed:?}"
    );
    let cpu_diags = v["diagnostics"].to_string().to_ascii_lowercase();
    assert!(
        cpu_diags.contains("timed out"),
        "expected timeout diagnostic, got: {cpu_diags}"
    );

    // 6. Normal preview immediately recovers after bomb failures.
    let (st, _, body) = send_req(
        &app,
        json_req(
            Method::POST,
            "/api/admin/preview",
            Some(&cookie),
            true,
            json!({ "title": "Recovered", "source_typ": "Back online." }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["ok"], true, "worker pool did not recover: {v}");
}
