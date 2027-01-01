#![allow(dead_code)]

use std::time::Duration;

use axum::body::Body;
use axum::http::header::{
    CONTENT_TYPE, COOKIE, REFERRER_POLICY, SET_COOKIE, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

use typress::auth;
use typress::config::Config;
use typress::{AppState, bootstrap, build_app};

pub const TEST_ADMIN_USER: &str = "admin";
pub const TEST_ADMIN_PASS: &str = "integration-test-secret-pass";

pub fn test_config(temp_dir: &TempDir) -> Config {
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
        trusted_proxy_hops: 1,
        compile_timeout_secs: 15,
        compile_memory_limit_mb: 384,
        compile_worker_exe: None,
    }
}

pub async fn setup_app() -> (TempDir, Config, AppState, axum::Router) {
    let dir = tempfile::tempdir().expect("create temp DATA_DIR");
    let cfg = test_config(&dir);
    let state = bootstrap(&cfg).await.expect("bootstrap TyPress");
    let app = build_app(state.clone());
    (dir, cfg, state, app)
}

pub async fn send_req(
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

pub fn csrf_token_for_cookie(cookie: &str) -> Option<String> {
    let token = cookie
        .split(';')
        .find_map(|pair| pair.trim().strip_prefix("typress_session="))
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    Some(auth::derive_csrf_token(token))
}

pub fn json_req(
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
        if let Some(c) = cookie
            && let Some(csrf) = csrf_token_for_cookie(c)
        {
            builder = builder.header(auth::CSRF_TOKEN_HEADER_NAME, csrf);
        }
    }
    builder
        .body(Body::from(payload.to_string()))
        .expect("build json request")
}

pub fn empty_req(
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    with_csrf: bool,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        builder = builder.header(COOKIE, c);
    }
    if with_csrf {
        builder = builder.header("x-requested-with", "typress");
        if let Some(c) = cookie
            && let Some(csrf) = csrf_token_for_cookie(c)
        {
            builder = builder.header(auth::CSRF_TOKEN_HEADER_NAME, csrf);
        }
    }
    builder.body(Body::empty()).expect("build empty request")
}

pub fn extract_cookie_pair(headers: &axum::http::HeaderMap) -> Option<String> {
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

pub async fn login_admin(app: &axum::Router) -> String {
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
    assert_eq!(
        status,
        StatusCode::OK,
        "login failed: {:?}",
        String::from_utf8_lossy(&body)
    );

    let set_cookie = headers
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("Set-Cookie header present");
    assert!(set_cookie.contains("HttpOnly"), "cookie must be HttpOnly");
    assert!(
        set_cookie.contains("SameSite=Lax"),
        "cookie must be SameSite=Lax"
    );
    assert!(set_cookie.contains("Path=/"), "cookie must have Path=/");

    let json: Value = serde_json::from_slice(&body).expect("parse login json");
    assert_eq!(json["authenticated"], true);
    assert_eq!(json["username"], TEST_ADMIN_USER);

    let cookie = extract_cookie_pair(&headers).expect("typress_session cookie pair");
    assert_eq!(
        json["csrf_token"].as_str(),
        csrf_token_for_cookie(&cookie).as_deref(),
        "login must return per-session csrf_token matching session cookie"
    );
    cookie
}

pub async fn login_with_credentials(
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

pub fn extract_html_title(html: &str) -> &str {
    let start = html.find("<title>").expect("missing <title> tag") + "<title>".len();
    let rest = &html[start..];
    let end = rest.find("</title>").expect("missing </title> tag");
    &rest[..end]
}

pub fn assert_security_headers(headers: &axum::http::HeaderMap, context: &str) {
    assert_eq!(
        headers
            .get(X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff"),
        "missing X-Content-Type-Options on {context}"
    );
    assert_eq!(
        headers.get(REFERRER_POLICY).and_then(|v| v.to_str().ok()),
        Some("strict-origin-when-cross-origin"),
        "missing Referrer-Policy on {context}"
    );
    assert_eq!(
        headers.get(X_FRAME_OPTIONS).and_then(|v| v.to_str().ok()),
        Some("SAMEORIGIN"),
        "missing X-Frame-Options on {context}"
    );
}

pub async fn wait_for_recompile(app: &axum::Router, cookie: &str) -> Value {
    for _ in 0..80 {
        let (st, _, b) = send_req(
            app,
            empty_req(
                Method::GET,
                "/api/admin/recompile/status",
                Some(cookie),
                false,
            ),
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

pub fn multipart_upload_req(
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

    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/api/admin/upload-image")
        .header(COOKIE, cookie)
        .header("x-requested-with", "typress")
        .header(
            CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        );
    if let Some(csrf) = csrf_token_for_cookie(cookie) {
        builder = builder.header(auth::CSRF_TOKEN_HEADER_NAME, csrf);
    }
    builder
        .body(Body::from(body))
        .expect("build multipart upload request")
}
