use axum::Json;
use axum::extract::State;
use axum::http::header::RETRY_AFTER;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth;
use crate::db::models::SiteSettings;
use crate::db::queries;
use crate::uploader::UploaderConfig;

use super::uploads::parse_uploader_config_value;

pub(super) async fn get_settings(State(state): State<AppState>) -> Response {
    let settings = match queries::get_site_settings(&state.pool).await {
        Ok(s) => s,
        Err(err) => {
            tracing::error!(error = %err, "Failed to load site settings");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };

    let uploader_cfg: UploaderConfig =
        serde_json::from_str(&settings.uploader_config).unwrap_or_default();
    let masked = uploader_cfg.masked();

    (
        StatusCode::OK,
        Json(json!({
            "site_title": settings.site_title,
            "site_subtitle": settings.site_subtitle,
            "site_url": settings.site_url,
            "author_name": settings.author_name,
            "pdf_allowed_image_hosts": settings.pdf_allowed_image_hosts,
            "giscus_repo": settings.giscus_repo,
            "giscus_repo_id": settings.giscus_repo_id,
            "giscus_category": settings.giscus_category,
            "giscus_category_id": settings.giscus_category_id,
            "uploader_config": masked,
        })),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
pub(super) struct UpdateSettingsRequest {
    pub site_title: String,
    pub site_subtitle: String,
    pub site_url: String,
    pub author_name: String,
    pub pdf_allowed_image_hosts: String,
    pub uploader_config: Value,
    #[serde(default)]
    pub giscus_repo: Option<String>,
    #[serde(default)]
    pub giscus_repo_id: Option<String>,
    #[serde(default)]
    pub giscus_category: Option<String>,
    #[serde(default)]
    pub giscus_category_id: Option<String>,
}

pub(super) async fn update_settings(
    State(state): State<AppState>,
    Json(payload): Json<UpdateSettingsRequest>,
) -> Response {
    let existing = queries::get_site_settings(&state.pool)
        .await
        .unwrap_or_default();
    let existing_uploader: UploaderConfig =
        serde_json::from_str(&existing.uploader_config).unwrap_or_default();

    let mut incoming_uploader = match parse_uploader_config_value(&payload.uploader_config) {
        Ok(cfg) => cfg,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("Invalid uploader_config: {err}") })),
            )
                .into_response();
        }
    };
    incoming_uploader.merge_secrets(&existing_uploader);

    let uploader_json = match serde_json::to_string(&incoming_uploader) {
        Ok(s) => s,
        Err(err) => {
            tracing::error!(error = %err, "Failed to serialize uploader_config");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Serialization error: {err}") })),
            )
                .into_response();
        }
    };

    let updated = SiteSettings {
        site_title: payload.site_title.trim().to_string(),
        site_subtitle: payload.site_subtitle.trim().to_string(),
        site_url: payload.site_url.trim().trim_end_matches('/').to_string(),
        author_name: payload.author_name.trim().to_string(),
        pdf_allowed_image_hosts: payload.pdf_allowed_image_hosts.trim().to_string(),
        uploader_config: uploader_json,
        giscus_repo: payload
            .giscus_repo
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| existing.giscus_repo.clone()),
        giscus_repo_id: payload
            .giscus_repo_id
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| existing.giscus_repo_id.clone()),
        giscus_category: payload
            .giscus_category
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| existing.giscus_category.clone()),
        giscus_category_id: payload
            .giscus_category_id
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| existing.giscus_category_id.clone()),
    };

    if let Err(err) = queries::save_site_settings(&state.pool, &updated).await {
        tracing::error!(error = %err, "Failed to save site settings");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Database error: {err}") })),
        )
            .into_response();
    }

    state.invalidate_site_cache();
    if existing.author_name != updated.author_name
        || existing.pdf_allowed_image_hosts != updated.pdf_allowed_image_hosts
    {
        state.engine.invalidate_all_pdf_cache();
    }

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "site_title": updated.site_title,
            "site_subtitle": updated.site_subtitle,
            "site_url": updated.site_url,
            "author_name": updated.author_name,
            "pdf_allowed_image_hosts": updated.pdf_allowed_image_hosts,
            "giscus_repo": updated.giscus_repo,
            "giscus_repo_id": updated.giscus_repo_id,
            "giscus_category": updated.giscus_category,
            "giscus_category_id": updated.giscus_category_id,
            "uploader_config": incoming_uploader.masked(),
        })),
    )
        .into_response()
}

pub(super) async fn list_sessions(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let current_hash =
        auth::extract_session_token_from_headers(&headers).map(|t| auth::hash_session_token(&t));
    let password_managed_by_env =
        state.config.admin_password.is_some() || state.config.admin_password_hash.is_some();

    match queries::list_valid_sessions(&state.pool).await {
        Ok(sessions) => {
            let items: Vec<Value> = sessions
                .into_iter()
                .map(|s| {
                    let id_prefix: String = s.token_hash.chars().take(12).collect();
                    let is_current = current_hash.as_deref() == Some(s.token_hash.as_str());
                    json!({
                        "id_prefix": id_prefix,
                        "created_at": s.created_at,
                        "expires_at": s.expires_at,
                        "is_current": is_current,
                    })
                })
                .collect();
            (
                StatusCode::OK,
                Json(json!({
                    "password_managed_by_env": password_managed_by_env,
                    "sessions": items,
                })),
            )
                .into_response()
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to list active sessions");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response()
        }
    }
}

pub(super) async fn revoke_other_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let Some(token) = auth::extract_session_token_from_headers(&headers) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Authentication required" })),
        )
            .into_response();
    };
    let current_hash = auth::hash_session_token(&token);

    match queries::delete_other_sessions(&state.pool, &current_hash).await {
        Ok(revoked) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "revoked": revoked })),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(error = %err, "Failed to revoke other sessions");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response()
        }
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
    #[serde(default)]
    pub revoke_other_sessions: bool,
}

pub(super) async fn change_password(
    State(state): State<AppState>,
    extensions: axum::http::Extensions,
    headers: HeaderMap,
    Json(payload): Json<ChangePasswordRequest>,
) -> Response {
    if state.config.admin_password.is_some() || state.config.admin_password_hash.is_some() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "Admin password is managed via environment variables (ADMIN_PASSWORD / ADMIN_PASSWORD_HASH)"
            })),
        )
            .into_response();
    }

    if payload.new_password.len() < 8 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "New password must be at least 8 characters long" })),
        )
            .into_response();
    }
    if payload.new_password.len() > 256 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "New password must be at most 256 characters long" })),
        )
            .into_response();
    }

    let peer_ip = extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip());
    let pw_key = format!(
        "pwchange:{}",
        auth::extract_client_key_with_peer(
            &headers,
            peer_ip,
            state.config.trust_proxy_headers,
            state.config.trusted_proxy_hops,
        )
    );
    if let Err(retry_after) = state.login_limiter.lock().check_allowed(&pw_key) {
        let mut resp = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "error": format!("Too many password attempts. Please retry in {retry_after} seconds."),
                "retry_after": retry_after,
            })),
        )
            .into_response();
        if let Ok(val) = HeaderValue::from_str(&retry_after.to_string()) {
            resp.headers_mut().insert(RETRY_AFTER, val);
        }
        return resp;
    }

    let current_hash = state.admin_password_hash.read().clone();
    let candidate_current = payload.current_password.clone();
    let current_ok = tokio::task::spawn_blocking(move || {
        auth::verify_password(&candidate_current, &current_hash)
    })
    .await
    .unwrap_or(false);

    if !current_ok {
        state.login_limiter.lock().record_failure(&pw_key);
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Current password is incorrect" })),
        )
            .into_response();
    }
    state.login_limiter.lock().record_success(&pw_key);

    let candidate_new = payload.new_password.clone();
    let new_hash =
        match tokio::task::spawn_blocking(move || auth::hash_password(&candidate_new)).await {
            Ok(Ok(h)) => h,
            Ok(Err(err)) => {
                tracing::error!(error = %err, "Failed to hash new admin password");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Failed to hash password: {err}") })),
                )
                    .into_response();
            }
            Err(err) => {
                tracing::error!(error = %err, "Password hashing task panicked");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Failed to hash password: {err}") })),
                )
                    .into_response();
            }
        };

    if let Err(err) =
        queries::set_setting(&state.pool, auth::ADMIN_PASSWORD_HASH_SETTING, &new_hash).await
    {
        tracing::error!(error = %err, "Failed to save new admin password hash");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Failed to save password: {err}") })),
        )
            .into_response();
    }

    *state.admin_password_hash.write() = new_hash;

    let mut revoked: u64 = 0;
    if payload.revoke_other_sessions
        && let Some(token) = auth::extract_session_token_from_headers(&headers)
    {
        let current_token_hash = auth::hash_session_token(&token);
        if let Ok(count) = queries::delete_other_sessions(&state.pool, &current_token_hash).await {
            revoked = count;
        }
    }

    (
        StatusCode::OK,
        Json(json!({ "ok": true, "revoked": revoked })),
    )
        .into_response()
}
