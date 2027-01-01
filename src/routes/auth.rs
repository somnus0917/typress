use axum::extract::State;
use axum::http::header::{HeaderMap, RETRY_AFTER, SET_COOKIE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::AppState;
use crate::auth;
use crate::db::queries;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/auth/login", post(login))
        .route("/api/auth/logout", post(logout))
        .route("/api/auth/me", get(me))
}

#[derive(Debug, Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
}

#[derive(Debug, Serialize)]
struct AuthMeResponse {
    authenticated: bool,
    username: Option<String>,
    csrf_token: Option<String>,
}

async fn login(
    State(state): State<AppState>,
    extensions: axum::http::Extensions,
    headers: HeaderMap,
    Json(payload): Json<LoginRequest>,
) -> Response {
    if !auth::verify_same_origin(&headers, state.config.trust_proxy_headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Cross-origin request rejected" })),
        )
            .into_response();
    }

    let peer_ip = extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip());
    let client_key = auth::extract_client_key_with_peer(
        &headers,
        peer_ip,
        state.config.trust_proxy_headers,
        state.config.trusted_proxy_hops,
    );
    let rate_check = state.login_limiter.lock().check_allowed(&client_key);
    if let Err(retry_after) = rate_check {
        let mut resp = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "error": format!("Too many login attempts. Please retry in {retry_after} seconds."),
                "retry_after": retry_after,
            })),
        )
            .into_response();
        if let Ok(val) = HeaderValue::from_str(&retry_after.to_string()) {
            resp.headers_mut().insert(RETRY_AFTER, val);
        }
        return resp;
    }

    let username_ok = payload.username.trim() == state.config.admin_username;
    let current_hash = state.admin_password_hash.read().clone();
    let candidate_password = payload.password.clone();
    let password_ok = tokio::task::spawn_blocking(move || {
        auth::verify_password(&candidate_password, &current_hash)
    })
    .await
    .unwrap_or(false);

    if !username_ok || !password_ok {
        state.login_limiter.lock().record_failure(&client_key);
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Invalid username or password" })),
        )
            .into_response();
    }

    state.login_limiter.lock().record_success(&client_key);
    let _ = queries::purge_expired_sessions(&state.pool).await;

    match auth::create_session(&state.pool, state.config.session_ttl_hours).await {
        Ok((token, _session)) => {
            let max_age_secs = state.config.session_ttl_hours.saturating_mul(3600);
            let cookie =
                auth::build_session_cookie(&token, max_age_secs, state.config.cookie_secure);
            let csrf_token = auth::derive_csrf_token(&token);
            let mut resp = (
                StatusCode::OK,
                Json(json!({
                    "authenticated": true,
                    "username": state.config.admin_username,
                    "csrf_token": csrf_token,
                })),
            )
                .into_response();
            if let Ok(val) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().insert(SET_COOKIE, val);
            }
            resp
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to create session");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Failed to create session" })),
            )
                .into_response()
        }
    }
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !auth::verify_same_origin(&headers, state.config.trust_proxy_headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Cross-origin request rejected" })),
        )
            .into_response();
    }
    if !auth::verify_csrf_header(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Missing or invalid X-Requested-With header" })),
        )
            .into_response();
    }

    if let Some(token) = auth::extract_session_token_from_headers(&headers) {
        let token_hash = auth::hash_session_token(&token);
        let session_valid = matches!(
            queries::get_valid_session(&state.pool, &token_hash).await,
            Ok(Some(_))
        );
        if session_valid && !auth::verify_csrf_token(&headers, &token) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "Missing or invalid X-CSRF-Token header" })),
            )
                .into_response();
        }
        if let Err(err) = queries::delete_session(&state.pool, &token_hash).await {
            tracing::warn!(error = %err, "Failed to delete session during logout");
        }
    }

    let cookie = auth::build_clear_session_cookie(state.config.cookie_secure);
    let mut resp = (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
    if let Ok(val) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(SET_COOKIE, val);
    }
    resp
}

async fn me(State(state): State<AppState>, headers: HeaderMap) -> Json<AuthMeResponse> {
    let valid_token = match auth::extract_session_token_from_headers(&headers) {
        Some(token) => {
            let token_hash = auth::hash_session_token(&token);
            if matches!(
                queries::get_valid_session(&state.pool, &token_hash).await,
                Ok(Some(_))
            ) {
                Some(token)
            } else {
                None
            }
        }
        None => None,
    };

    let authenticated = valid_token.is_some();
    Json(AuthMeResponse {
        authenticated,
        username: if authenticated {
            Some(state.config.admin_username.clone())
        } else {
            None
        },
        csrf_token: valid_token.as_deref().map(auth::derive_csrf_token),
    })
}
