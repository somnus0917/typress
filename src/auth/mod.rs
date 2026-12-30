use argon2::password_hash::rand_core::{OsRng, RngCore};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::http::header::{COOKIE, HeaderMap};
use axum::http::Method;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{Duration, Utc};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::config::Config;
use crate::db::models::Session;
use crate::db::queries;

pub const SESSION_COOKIE_NAME: &str = "typress_session";
pub const CSRF_HEADER_NAME: &str = "x-requested-with";
pub const CSRF_HEADER_VALUE: &str = "typress";
pub const ADMIN_PASSWORD_HASH_SETTING: &str = "admin_password_hash";

pub fn hash_password(password: &str) -> anyhow::Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    let hash = argon2
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("failed to hash password: {e}"))?;
    Ok(hash.to_string())
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub fn generate_random_password(len: usize) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut bytes = vec![0u8; len];
    OsRng.fill_bytes(&mut bytes);
    bytes
        .into_iter()
        .map(|b| ALPHABET[(b as usize) % ALPHABET.len()] as char)
        .collect()
}

/// Resolves the active Argon2id admin password hash with precedence:
/// env `ADMIN_PASSWORD_HASH` > env `ADMIN_PASSWORD` > DB `admin_password_hash` > generated 16-char password.
pub async fn resolve_admin_password_hash(
    pool: &SqlitePool,
    config: &Config,
) -> anyhow::Result<String> {
    if let Some(ref hash) = config.admin_password_hash {
        PasswordHash::new(hash).map_err(|e| {
            anyhow::anyhow!("ADMIN_PASSWORD_HASH is not a valid PHC password hash: {e}")
        })?;
        return Ok(hash.clone());
    }

    if let Some(ref plain) = config.admin_password {
        let hash = hash_password(plain)?;
        return Ok(hash);
    }

    if let Some(stored) = queries::get_setting(pool, ADMIN_PASSWORD_HASH_SETTING).await? {
        if !stored.trim().is_empty() {
            return Ok(stored);
        }
    }

    let generated = generate_random_password(16);
    let hash = hash_password(&generated)?;
    queries::set_setting(pool, ADMIN_PASSWORD_HASH_SETTING, &hash).await?;

    tracing::warn!(
        username = %config.admin_username,
        password = %generated,
        "No ADMIN_PASSWORD or ADMIN_PASSWORD_HASH configured; generated one-time admin password (save it now, it will not be logged again)"
    );

    Ok(hash)
}

pub fn generate_session_token() -> String {
    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    URL_SAFE_NO_PAD.encode(raw)
}

pub fn hash_session_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

pub async fn create_session(pool: &SqlitePool, ttl_hours: i64) -> anyhow::Result<(String, Session)> {
    let token = generate_session_token();
    let token_hash = hash_session_token(&token);
    let expires_at = (Utc::now() + Duration::hours(ttl_hours.max(1))).to_rfc3339();
    let session = queries::create_session(pool, &token_hash, &expires_at).await?;
    Ok((token, session))
}

pub fn build_session_cookie(token: &str, max_age_secs: i64, secure: bool) -> String {
    let max_age = max_age_secs.max(0);
    if secure {
        format!(
            "{SESSION_COOKIE_NAME}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}; Secure"
        )
    } else {
        format!("{SESSION_COOKIE_NAME}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}")
    }
}

pub fn build_clear_session_cookie(secure: bool) -> String {
    if secure {
        format!("{SESSION_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0; Secure")
    } else {
        format!("{SESSION_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0")
    }
}

pub fn extract_session_token_from_headers(headers: &HeaderMap) -> Option<String> {
    for header_val in headers.get_all(COOKIE).iter() {
        let Ok(cookie_str) = header_val.to_str() else {
            continue;
        };
        for pair in cookie_str.split(';') {
            let trimmed = pair.trim();
            if let Some((name, value)) = trimmed.split_once('=') {
                if name.trim() == SESSION_COOKIE_NAME {
                    let val = value.trim();
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }
    None
}

pub fn verify_csrf_header(headers: &HeaderMap) -> bool {
    headers
        .get(CSRF_HEADER_NAME)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().eq_ignore_ascii_case(CSRF_HEADER_VALUE))
        .unwrap_or(false)
}

pub fn is_safe_method(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn password_hash_and_verify() {
        let hash = hash_password("s3cr3t-pass").unwrap();
        assert!(verify_password("s3cr3t-pass", &hash));
        assert!(!verify_password("wrong-pass", &hash));
        assert!(!verify_password("s3cr3t-pass", "invalid-hash"));
    }

    #[test]
    fn session_token_and_hash() {
        let t1 = generate_session_token();
        let t2 = generate_session_token();
        assert_ne!(t1, t2);
        assert!(t1.len() >= 40);
        let h1 = hash_session_token(&t1);
        assert_eq!(h1.len(), 64);
        assert_eq!(h1, hash_session_token(&t1));
    }

    #[test]
    fn cookie_formatting_and_extraction() {
        let c = build_session_cookie("abc123", 3600, false);
        assert!(c.contains("typress_session=abc123"));
        assert!(c.contains("HttpOnly"));
        assert!(c.contains("SameSite=Lax"));
        assert!(!c.contains("Secure"));

        let cs = build_session_cookie("abc123", 3600, true);
        assert!(cs.contains("Secure"));

        let mut headers = HeaderMap::new();
        headers.insert(
            COOKIE,
            HeaderValue::from_static("other=1; typress_session=tok_xyz; foo=bar"),
        );
        assert_eq!(
            extract_session_token_from_headers(&headers).as_deref(),
            Some("tok_xyz")
        );
    }

    #[test]
    fn csrf_header_check() {
        let mut headers = HeaderMap::new();
        assert!(!verify_csrf_header(&headers));
        headers.insert(CSRF_HEADER_NAME, HeaderValue::from_static("other"));
        assert!(!verify_csrf_header(&headers));
        headers.insert(CSRF_HEADER_NAME, HeaderValue::from_static("typress"));
        assert!(verify_csrf_header(&headers));
    }
}
