use axum::extract::State;
use axum::http::header::{HeaderMap, SET_COOKIE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::auth;
use crate::db::queries;
use crate::AppState;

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
}

async fn login(State(state): State<AppState>, Json(payload): Json<LoginRequest>) -> Response {
    let username_ok = payload.username.trim() == state.config.admin_username;
    let password_ok = auth::verify_password(&payload.password, &state.admin_password_hash);

    if !username_ok || !password_ok {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Invalid username or password" })),
        )
            .into_response();
    }

    match auth::create_session(&state.pool, state.config.session_ttl_hours).await {
        Ok((token, _session)) => {
            let max_age_secs = state.config.session_ttl_hours.saturating_mul(3600);
            let cookie = auth::build_session_cookie(&token, max_age_secs, state.config.cookie_secure);
            let mut resp = (
                StatusCode::OK,
                Json(json!({
                    "authenticated": true,
                    "username": state.config.admin_username,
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
    if let Some(token) = auth::extract_session_token_from_headers(&headers) {
        let token_hash = auth::hash_session_token(&token);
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
    let authenticated = match auth::extract_session_token_from_headers(&headers) {
        Some(token) => {
            let token_hash = auth::hash_session_token(&token);
            matches!(
                queries::get_valid_session(&state.pool, &token_hash).await,
                Ok(Some(_))
            )
        }
        None => false,
    };

    Json(AuthMeResponse {
        authenticated,
        username: if authenticated {
            Some(state.config.admin_username.clone())
        } else {
            None
        },
    })
}
