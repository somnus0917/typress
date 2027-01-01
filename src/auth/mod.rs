use std::collections::HashMap;
use std::time::{Duration as StdDuration, Instant};

use argon2::Argon2;
use argon2::password_hash::rand_core::{OsRng, RngCore};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use axum::http::Method;
use axum::http::header::{COOKIE, HeaderMap};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{Duration, Utc};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::config::Config;
use crate::db::models::Session;
use crate::db::queries;

pub const SESSION_COOKIE_NAME: &str = "typress_session";
pub const CSRF_HEADER_NAME: &str = "x-requested-with";
pub const CSRF_HEADER_VALUE: &str = "typress";
pub const CSRF_TOKEN_HEADER_NAME: &str = "x-csrf-token";
pub const ADMIN_PASSWORD_HASH_SETTING: &str = "admin_password_hash";

const LOGIN_RATE_LIMIT_WINDOW: StdDuration = StdDuration::from_secs(300);
const LOGIN_RATE_LIMIT_MAX_FAILURES: usize = 10;
const LOGIN_RATE_LIMIT_MAX_KEYS: usize = 4096;

/// Sliding-window login rate limiter keyed by client identifier.
#[derive(Debug)]
pub struct LoginRateLimiter {
    attempts: HashMap<String, Vec<Instant>>,
    window: StdDuration,
    max_failures: usize,
    max_keys: usize,
}

impl Default for LoginRateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl LoginRateLimiter {
    pub fn new() -> Self {
        Self {
            attempts: HashMap::new(),
            window: LOGIN_RATE_LIMIT_WINDOW,
            max_failures: LOGIN_RATE_LIMIT_MAX_FAILURES,
            max_keys: LOGIN_RATE_LIMIT_MAX_KEYS,
        }
    }

    #[cfg(test)]
    fn with_limits(window: StdDuration, max_failures: usize) -> Self {
        Self {
            attempts: HashMap::new(),
            window,
            max_failures,
            max_keys: LOGIN_RATE_LIMIT_MAX_KEYS,
        }
    }

    #[cfg(test)]
    fn with_limits_and_capacity(window: StdDuration, max_failures: usize, max_keys: usize) -> Self {
        Self {
            attempts: HashMap::new(),
            window,
            max_failures,
            max_keys: max_keys.max(1),
        }
    }

    pub fn check_allowed(&mut self, key: &str) -> Result<(), u64> {
        let now = Instant::now();
        if let Some(list) = self.attempts.get_mut(key) {
            list.retain(|ts| now.saturating_duration_since(*ts) < self.window);
            if list.len() >= self.max_failures {
                let blocking_idx = list.len() - self.max_failures;
                let blocking_ts = list[blocking_idx];
                let elapsed = now.saturating_duration_since(blocking_ts);
                let remaining = self.window.saturating_sub(elapsed);
                let retry_after =
                    (remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0)).max(1);
                return Err(retry_after);
            }
            if list.is_empty() {
                self.attempts.remove(key);
            }
        }
        Ok(())
    }

    pub fn record_failure(&mut self, key: &str) {
        let now = Instant::now();
        let window = self.window;
        self.attempts.retain(|_, list| {
            list.retain(|ts| now.saturating_duration_since(*ts) < window);
            !list.is_empty()
        });
        if !self.attempts.contains_key(key)
            && self.attempts.len() >= self.max_keys
            && let Some(oldest_key) = self
                .attempts
                .iter()
                .min_by_key(|(_, list)| list.last().copied().unwrap_or(now))
                .map(|(k, _)| k.clone())
        {
            self.attempts.remove(&oldest_key);
        }
        self.attempts.entry(key.to_string()).or_default().push(now);
    }

    pub fn record_success(&mut self, key: &str) {
        self.attempts.remove(key);
    }
}

static WARNED_MISSING_PEER_IP: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn parse_valid_ip(raw: &str) -> Option<String> {
    raw.trim()
        .parse::<std::net::IpAddr>()
        .ok()
        .map(|ip| ip.to_string())
}

pub fn extract_client_key_with_peer(
    headers: &HeaderMap,
    peer_ip: Option<std::net::IpAddr>,
    trust_proxy_headers: bool,
    trusted_proxy_hops: usize,
) -> String {
    if trust_proxy_headers {
        if let Some(ip) = headers
            .get("cf-connecting-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(parse_valid_ip)
        {
            return ip;
        }
        let tokens: Vec<&str> = headers
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !tokens.is_empty() {
            // Walk right-to-left skipping `trusted_proxy_hops` hops without pre-filtering
            // non-IP entries, so attacker-prepended garbage cannot shift the hop index.
            let hops = trusted_proxy_hops.max(1);
            let idx = tokens.len().saturating_sub(hops);
            if let Some(ip) = parse_valid_ip(tokens[idx]) {
                return ip;
            }
        }
    }
    if let Some(ip) = peer_ip {
        return ip.to_string();
    }
    if !WARNED_MISSING_PEER_IP.swap(true, std::sync::atomic::Ordering::Relaxed) {
        tracing::warn!(
            "ConnectInfo<SocketAddr> is missing and no valid proxy IP header was found; falling back to shared \"global\" login rate-limit bucket"
        );
    }
    "global".to_string()
}

#[cfg(test)]
pub fn extract_client_key(headers: &HeaderMap) -> String {
    extract_client_key_with_peer(headers, None, true, 1)
}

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

    if let Some(stored) = queries::get_setting(pool, ADMIN_PASSWORD_HASH_SETTING).await?
        && !stored.trim().is_empty()
    {
        return Ok(stored);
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

/// Derive a deterministic per-session CSRF token from the session token.
pub fn derive_csrf_token(session_token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"typress-csrf-v1\0");
    hasher.update(session_token.as_bytes());
    hex::encode(hasher.finalize())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn verify_csrf_token(headers: &HeaderMap, session_token: &str) -> bool {
    let Some(provided) = headers
        .get(CSRF_TOKEN_HEADER_NAME)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    let expected = derive_csrf_token(session_token);
    constant_time_eq(provided.as_bytes(), expected.as_bytes())
}

fn normalize_host_header(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if let Some(stripped) = lower.strip_suffix(":80")
        && !stripped.contains(':')
    {
        return stripped.to_string();
    }
    if let Some(stripped) = lower.strip_suffix(":443")
        && !stripped.contains(':')
    {
        return stripped.to_string();
    }
    if let Some(stripped) = lower.strip_suffix(":80")
        && stripped.starts_with('[')
        && stripped.ends_with(']')
    {
        return stripped.to_string();
    }
    if let Some(stripped) = lower.strip_suffix(":443")
        && stripped.starts_with('[')
        && stripped.ends_with(']')
    {
        return stripped.to_string();
    }
    lower
}

fn url_authority_normalized(url: &url::Url) -> Option<String> {
    let host = url.host_str()?.to_ascii_lowercase();
    match url.port() {
        Some(port) => Some(format!("{host}:{port}")),
        None => Some(host),
    }
}

/// Verify that browser `Sec-Fetch-Site`, `Origin`, or `Referer` headers match the request host.
/// Non-browser requests without any of those headers are permitted (and still protected by
/// `X-Requested-With` + per-session `X-CSRF-Token`).
pub fn verify_same_origin(headers: &HeaderMap, trust_proxy_headers: bool) -> bool {
    if let Some(sfs) = headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        && sfs.eq_ignore_ascii_case("cross-site")
    {
        return false;
    }

    let target_host = if trust_proxy_headers {
        headers
            .get("x-forwarded-host")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                headers
                    .get(axum::http::header::HOST)
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
    } else {
        headers
            .get(axum::http::header::HOST)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
    .map(normalize_host_header);

    if let Some(origin_raw) = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    {
        if origin_raw.eq_ignore_ascii_case("null") {
            return false;
        }
        let Ok(parsed) = url::Url::parse(origin_raw) else {
            return false;
        };
        let Some(origin_auth) = url_authority_normalized(&parsed) else {
            return false;
        };
        if let Some(target) = target_host {
            return normalize_host_header(&origin_auth) == target;
        }
        return true;
    }

    if let Some(referer_raw) = headers
        .get(axum::http::header::REFERER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    {
        let Ok(parsed) = url::Url::parse(referer_raw) else {
            return false;
        };
        let Some(ref_auth) = url_authority_normalized(&parsed) else {
            return false;
        };
        if let Some(target) = target_host {
            return normalize_host_header(&ref_auth) == target;
        }
        return true;
    }

    true
}

pub async fn create_session(
    pool: &SqlitePool,
    ttl_hours: i64,
) -> anyhow::Result<(String, Session)> {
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
            if let Some((name, value)) = trimmed.split_once('=')
                && name.trim() == SESSION_COOKIE_NAME
            {
                let val = value.trim();
                if !val.is_empty() {
                    return Some(val.to_string());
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

    #[test]
    fn login_rate_limiter_blocks_and_resets_on_success() {
        let mut limiter = LoginRateLimiter::new();
        for _ in 0..9 {
            limiter.record_failure("203.0.113.10");
            assert!(limiter.check_allowed("203.0.113.10").is_ok());
        }

        limiter.record_failure("203.0.113.10");
        let err = limiter.check_allowed("203.0.113.10").unwrap_err();
        assert!((1..=300).contains(&err));

        // Unrelated client key remains unaffected.
        assert!(limiter.check_allowed("198.51.100.7").is_ok());

        // Successful login clears prior failures.
        limiter.record_success("203.0.113.10");
        assert!(limiter.check_allowed("203.0.113.10").is_ok());
    }

    #[test]
    fn login_rate_limiter_expires_and_prunes_stale_entries() {
        let mut limiter = LoginRateLimiter::with_limits(StdDuration::from_millis(40), 2);
        limiter.record_failure("stale-ip");
        limiter.record_failure("stale-ip");
        assert!(limiter.check_allowed("stale-ip").is_err());

        std::thread::sleep(StdDuration::from_millis(60));

        limiter.record_failure("fresh-ip");
        assert!(!limiter.attempts.contains_key("stale-ip"));
        assert!(limiter.check_allowed("stale-ip").is_ok());
    }

    #[test]
    fn extract_client_key_priority() {
        let mut headers = HeaderMap::new();
        assert_eq!(extract_client_key(&headers), "global");

        // With default trusted_proxy_hops=1, the rightmost entry is selected.
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("198.51.100.2, 10.0.0.1"),
        );
        assert_eq!(extract_client_key(&headers), "10.0.0.1");

        // Valid CF-Connecting-IP takes precedence over X-Forwarded-For.
        headers.insert("cf-connecting-ip", HeaderValue::from_static("203.0.113.5"));
        assert_eq!(extract_client_key(&headers), "203.0.113.5");
    }

    #[test]
    fn login_rate_limiter_evicts_oldest_key_at_capacity() {
        let mut limiter =
            LoginRateLimiter::with_limits_and_capacity(StdDuration::from_secs(60), 2, 2);
        limiter.record_failure("ip-1");
        std::thread::sleep(StdDuration::from_millis(10));
        limiter.record_failure("ip-2");
        std::thread::sleep(StdDuration::from_millis(10));
        limiter.record_failure("ip-3");

        assert_eq!(limiter.attempts.len(), 2);
        assert!(!limiter.attempts.contains_key("ip-1"));
        assert!(limiter.attempts.contains_key("ip-2"));
        assert!(limiter.attempts.contains_key("ip-3"));
    }

    #[test]
    fn extract_client_key_respects_trust_proxy_flag_and_hops() {
        let peer: std::net::IpAddr = "192.0.2.10".parse().unwrap();

        let mut headers = HeaderMap::new();
        headers.insert("cf-connecting-ip", HeaderValue::from_static("203.0.113.99"));
        headers.insert("x-forwarded-for", HeaderValue::from_static("198.51.100.42"));

        assert_eq!(
            extract_client_key_with_peer(&headers, Some(peer), true, 1),
            "203.0.113.99"
        );
        assert_eq!(
            extract_client_key_with_peer(&headers, Some(peer), false, 1),
            "192.0.2.10"
        );
        assert_eq!(
            extract_client_key_with_peer(&headers, None, false, 1),
            "global"
        );

        // Right-to-left XFF selection for 1 hop and 2 hops.
        let mut xff = HeaderMap::new();
        xff.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.1.1.1, 203.0.113.50"),
        );
        assert_eq!(
            extract_client_key_with_peer(&xff, Some(peer), true, 1),
            "203.0.113.50"
        );

        let mut xff2 = HeaderMap::new();
        xff2.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.1.1.1, 203.0.113.50, 172.70.1.5"),
        );
        assert_eq!(
            extract_client_key_with_peer(&xff2, Some(peer), true, 2),
            "203.0.113.50"
        );

        // Multiple X-Forwarded-For headers are concatenated in order.
        let mut multi = HeaderMap::new();
        multi.append("x-forwarded-for", HeaderValue::from_static("1.1.1.1"));
        multi.append(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.50, 172.70.1.5"),
        );
        assert_eq!(
            extract_client_key_with_peer(&multi, Some(peer), true, 2),
            "203.0.113.50"
        );

        // Prepended non-IP garbage does not shift the hop index.
        let mut garbage = HeaderMap::new();
        garbage.insert(
            "x-forwarded-for",
            HeaderValue::from_static("garbage, 203.0.113.50"),
        );
        assert_eq!(
            extract_client_key_with_peer(&garbage, Some(peer), true, 1),
            "203.0.113.50"
        );

        // Invalid rightmost token falls back to peer_ip.
        let mut bad_right = HeaderMap::new();
        bad_right.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.50, not-an-ip"),
        );
        assert_eq!(
            extract_client_key_with_peer(&bad_right, Some(peer), true, 1),
            "192.0.2.10"
        );

        // IPv6 canonicalization.
        let mut v6 = HeaderMap::new();
        v6.insert(
            "cf-connecting-ip",
            HeaderValue::from_static("2001:0db8::0001"),
        );
        assert_eq!(
            extract_client_key_with_peer(&v6, Some(peer), true, 1),
            "2001:db8::1"
        );
    }

    #[test]
    fn csrf_token_derive_and_verify() {
        let tok1 = "session-token-alpha";
        let tok2 = "session-token-beta";
        let csrf1 = derive_csrf_token(tok1);
        let csrf2 = derive_csrf_token(tok2);
        assert_eq!(csrf1.len(), 64);
        assert_ne!(csrf1, csrf2);
        assert_eq!(csrf1, derive_csrf_token(tok1));

        let mut headers = HeaderMap::new();
        assert!(!verify_csrf_token(&headers, tok1));

        headers.insert(
            CSRF_TOKEN_HEADER_NAME,
            HeaderValue::from_str(&csrf2).unwrap(),
        );
        assert!(!verify_csrf_token(&headers, tok1));

        headers.insert(
            CSRF_TOKEN_HEADER_NAME,
            HeaderValue::from_str(&csrf1).unwrap(),
        );
        assert!(verify_csrf_token(&headers, tok1));
    }

    #[test]
    fn same_origin_checks_sec_fetch_origin_referer_and_proxy_host() {
        let mut h = HeaderMap::new();
        h.insert(
            axum::http::header::HOST,
            HeaderValue::from_static("blog.example.com"),
        );
        // Non-browser client without Origin/Referer/Sec-Fetch-Site passes.
        assert!(verify_same_origin(&h, true));

        // Cross-site Sec-Fetch-Site rejected immediately.
        h.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert!(!verify_same_origin(&h, true));
        h.remove("sec-fetch-site");

        // Matching Origin (including default :443 normalization) passes.
        h.insert(
            axum::http::header::ORIGIN,
            HeaderValue::from_static("https://blog.example.com"),
        );
        assert!(verify_same_origin(&h, true));

        h.insert(
            axum::http::header::HOST,
            HeaderValue::from_static("blog.example.com:443"),
        );
        assert!(verify_same_origin(&h, true));

        // Origin mismatch and null Origin rejected.
        h.insert(
            axum::http::header::ORIGIN,
            HeaderValue::from_static("https://evil.example.net"),
        );
        assert!(!verify_same_origin(&h, true));

        h.insert(axum::http::header::ORIGIN, HeaderValue::from_static("null"));
        assert!(!verify_same_origin(&h, true));

        // X-Forwarded-Host honoured only when trust_proxy_headers is true.
        h.insert(
            axum::http::header::HOST,
            HeaderValue::from_static("127.0.0.1:3000"),
        );
        h.insert(
            "x-forwarded-host",
            HeaderValue::from_static("public.example.com, internal.proxy"),
        );
        h.insert(
            axum::http::header::ORIGIN,
            HeaderValue::from_static("https://public.example.com"),
        );
        assert!(verify_same_origin(&h, true));
        assert!(!verify_same_origin(&h, false));

        // Referer fallback when Origin is absent.
        h.remove(axum::http::header::ORIGIN);
        h.insert(
            axum::http::header::REFERER,
            HeaderValue::from_static("https://public.example.com/admin"),
        );
        assert!(verify_same_origin(&h, true));
        h.insert(
            axum::http::header::REFERER,
            HeaderValue::from_static("https://evil.example.net/attack"),
        );
        assert!(!verify_same_origin(&h, true));
    }
}
