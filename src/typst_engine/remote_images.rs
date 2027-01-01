use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use regex::Regex;
use sha2::{Digest, Sha256};
use typst::foundations::Bytes;
use url::Url;

/// Maximum number of unique remote images fetched for a single PDF compilation.
pub const MAX_REMOTE_IMAGES: usize = 30;

/// Maximum allowed size of a single remote image (10 MiB).
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;

/// Per-request HTTP timeout for fetching remote images (5 seconds).
pub const FETCH_TIMEOUT_SECS: u64 = 5;

/// Maximum total size of the on-disk remote image cache before LRU eviction (200 MiB).
pub const IMG_CACHE_MAX_BYTES: u64 = 200 * 1024 * 1024;

/// Target total size after LRU eviction (100 MiB).
pub const IMG_CACHE_TARGET_BYTES: u64 = 100 * 1024 * 1024;

/// Maximum redirect hops allowed (each target is re-validated against SSRF rules).
const MAX_REDIRECTS: usize = 3;

/// Maximum number of concurrent remote image downloads per PDF compilation.
const MAX_CONCURRENT_IMAGE_FETCHES: usize = 4;

const KNOWN_IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "svg"];

/// Result of fetching remote images for a PDF compilation.
#[derive(Debug, Clone)]
pub struct FetchedRemoteImages {
    /// Serialized JSON object mapping original `https://...` URL -> `"/_remote/<sha256>.<ext>"`.
    pub manifest_json: String,
    /// Map of `"/_remote/<sha256>.<ext>"` -> image bytes ready to mount into `BlogWorld`.
    pub files: HashMap<String, Bytes>,
}

impl FetchedRemoteImages {
    pub fn empty() -> Self {
        Self {
            manifest_json: "{}".to_string(),
            files: HashMap::new(),
        }
    }
}

/// Parse a comma/newline/semicolon-separated allowlist string into normalized host patterns.
pub fn parse_allowed_hosts(raw: &str) -> Vec<String> {
    raw.split([',', ';', '\n', '\r'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect()
}

/// Extract unique `https://` URLs referenced by `#pic("https://...", ...)` in `source_typ`,
/// preserving order of first appearance and capped at [`MAX_REMOTE_IMAGES`] (30).
#[expect(clippy::expect_used, reason = "compile-time constant regex literal")]
pub fn extract_pic_urls(source_typ: &str) -> Vec<String> {
    static PIC_RE: OnceLock<Regex> = OnceLock::new();
    let re = PIC_RE.get_or_init(|| {
        Regex::new(r#"(?s)#pic\s*\(\s*"(https://[^"\s\r\n]+)""#).expect("valid pic url regex")
    });

    let mut seen = HashSet::new();
    let mut urls = Vec::new();

    for caps in re.captures_iter(source_typ) {
        if urls.len() >= MAX_REMOTE_IMAGES {
            break;
        }
        let raw_url = &caps[1];
        if let Ok(parsed) = Url::parse(raw_url)
            && parsed.scheme().eq_ignore_ascii_case("https")
            && parsed.host_str().is_some()
        {
            let candidate = raw_url.to_string();
            if seen.insert(candidate.clone()) {
                urls.push(candidate);
            }
        }
    }

    urls
}

/// Check whether `host` matches at least one pattern in `allowed_hosts`.
///
/// Supported patterns:
/// - Exact domain & its subdomains: `"img.saulchen.com"` matches `"img.saulchen.com"` and
///   `"cdn.img.saulchen.com"`, but NOT `"evilimg.saulchen.com"`.
/// - Wildcard subdomain: `"*.saulchen.com"` matches `"img.saulchen.com"` and
///   `"a.b.saulchen.com"`, but NOT bare `"saulchen.com"` or `"evilsaulchen.com"`.
pub fn is_host_allowed(host: &str, allowed_hosts: &[String]) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }

    for raw_pattern in allowed_hosts {
        let pattern = raw_pattern
            .trim()
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if pattern.is_empty() || pattern == "*" || pattern == "*." {
            continue;
        }

        if let Some(suffix) = pattern.strip_prefix("*.") {
            if suffix.is_empty() {
                continue;
            }
            if host.len() > suffix.len() + 1
                && host.ends_with(suffix)
                && host.as_bytes()[host.len() - suffix.len() - 1] == b'.'
            {
                return true;
            }
        } else {
            if host == pattern {
                return true;
            }
            if host.len() > pattern.len() + 1
                && host.ends_with(&pattern)
                && host.as_bytes()[host.len() - pattern.len() - 1] == b'.'
            {
                return true;
            }
        }
    }

    false
}

/// Returns `true` if `ip` is private, loopback, link-local, CGNAT, multicast, unspecified,
/// ULA, reserved, documentation, or an IPv4-mapped/compatible/NAT64 IPv6 wrapping a blocked IP.
pub fn is_ip_blocked(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_ipv4_blocked(v4),
        IpAddr::V6(v6) => is_ipv6_blocked(v6),
    }
}

fn is_ipv4_blocked(ip: Ipv4Addr) -> bool {
    let [a, b, c, _d] = ip.octets();
    // 0.0.0.0/8 ("This" network / unspecified)
    if a == 0 {
        return true;
    }
    // 10.0.0.0/8 (RFC1918 private)
    if a == 10 {
        return true;
    }
    // 100.64.0.0/10 (RFC6598 CGNAT / Shared Address Space)
    if a == 100 && (64..=127).contains(&b) {
        return true;
    }
    // 127.0.0.0/8 (Loopback)
    if a == 127 {
        return true;
    }
    // 169.254.0.0/16 (Link-local / cloud metadata 169.254.169.254)
    if a == 169 && b == 254 {
        return true;
    }
    // 172.16.0.0/12 (RFC1918 private)
    if a == 172 && (16..=31).contains(&b) {
        return true;
    }
    // 192.0.0.0/24 (IETF Protocol Assignments)
    if a == 192 && b == 0 && c == 0 {
        return true;
    }
    // 192.0.2.0/24 (TEST-NET-1)
    if a == 192 && b == 0 && c == 2 {
        return true;
    }
    // 192.168.0.0/16 (RFC1918 private)
    if a == 192 && b == 168 {
        return true;
    }
    // 198.18.0.0/15 (Benchmarking)
    if a == 198 && (b == 18 || b == 19) {
        return true;
    }
    // 198.51.100.0/24 (TEST-NET-2)
    if a == 198 && b == 51 && c == 100 {
        return true;
    }
    // 203.0.113.0/24 (TEST-NET-3)
    if a == 203 && b == 0 && c == 113 {
        return true;
    }
    // 224.0.0.0/4 (Multicast) and 240.0.0.0/4 (Reserved + Broadcast 255.255.255.255)
    if a >= 224 {
        return true;
    }
    false
}

fn is_ipv6_blocked(ip: Ipv6Addr) -> bool {
    // IPv4-mapped IPv6 (::ffff:a.b.c.d)
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_ipv4_blocked(v4);
    }

    let segs = ip.segments();

    // Unspecified (::) and Loopback (::1)
    if ip.is_unspecified() || ip.is_loopback() {
        return true;
    }

    // Deprecated IPv4-compatible IPv6 (::a.b.c.d)
    if segs[0..6] == [0, 0, 0, 0, 0, 0] {
        let v4 = Ipv4Addr::new(
            (segs[6] >> 8) as u8,
            (segs[6] & 0xff) as u8,
            (segs[7] >> 8) as u8,
            (segs[7] & 0xff) as u8,
        );
        return is_ipv4_blocked(v4);
    }

    // NAT64 well-known prefix (64:ff9b::/96) and local-use (64:ff9b:1::/48)
    if segs[0] == 0x0064 && segs[1] == 0xff9b {
        return true;
    }

    // Discard-only (100::/64)
    if segs[0] == 0x0100 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0 {
        return true;
    }

    // Multicast (ff00::/8)
    if ip.is_multicast() {
        return true;
    }

    // Unique Local Addresses / ULA (fc00::/7)
    if (segs[0] & 0xfe00) == 0xfc00 {
        return true;
    }

    // Link-local (fe80::/10)
    if (segs[0] & 0xffc0) == 0xfe80 {
        return true;
    }

    // Deprecated site-local (fec0::/10)
    if (segs[0] & 0xffc0) == 0xfec0 {
        return true;
    }

    // Documentation (2001:db8::/32)
    if segs[0] == 0x2001 && segs[1] == 0x0db8 {
        return true;
    }

    // Teredo tunneling (2001:0000::/32)
    if segs[0] == 0x2001 && segs[1] == 0x0000 {
        return true;
    }

    // Benchmarking (2001:0002::/48)
    if segs[0] == 0x2001 && segs[1] == 0x0002 && segs[2] == 0x0000 {
        return true;
    }

    // ORCHID (2001:10::/28) and ORCHIDv2 (2001:20::/28)
    if segs[0] == 0x2001 && ((segs[1] & 0xfff0) == 0x0010 || (segs[1] & 0xfff0) == 0x0020) {
        return true;
    }

    // 6to4 (2002::/16) wrapping embedded IPv4
    if segs[0] == 0x2002 {
        let v4 = Ipv4Addr::new(
            (segs[1] >> 8) as u8,
            (segs[1] & 0xff) as u8,
            (segs[2] >> 8) as u8,
            (segs[2] & 0xff) as u8,
        );
        if is_ipv4_blocked(v4) {
            return true;
        }
    }

    false
}

/// Fetch and cache all allowed remote `#pic(...)` images referenced in `source_typ`.
///
/// Any blocked or failed URL is logged and skipped so PDF rendering gracefully degrades
/// to the placeholder box defined in `default_global.typ`.
pub async fn fetch_remote_images(
    source_typ: &str,
    allowed_hosts: &[String],
    img_cache_dir: &Path,
) -> FetchedRemoteImages {
    let urls = extract_pic_urls(source_typ);
    if urls.is_empty() {
        return FetchedRemoteImages::empty();
    }

    if let Err(err) = fs::create_dir_all(img_cache_dir) {
        tracing::warn!(error = %err, dir = %img_cache_dir.display(), "failed to create img cache dir");
        return FetchedRemoteImages::empty();
    }

    let semaphore = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_IMAGE_FETCHES));
    let allowed_hosts = Arc::new(allowed_hosts.to_vec());
    let cache_dir = Arc::new(img_cache_dir.to_path_buf());
    let mut join_set = tokio::task::JoinSet::new();

    for url in urls {
        let sem = Arc::clone(&semaphore);
        let allowed = Arc::clone(&allowed_hosts);
        let dir = Arc::clone(&cache_dir);
        join_set.spawn(async move {
            let _permit = match sem.acquire_owned().await {
                Ok(permit) => permit,
                Err(_) => return (url, Err("image fetch semaphore closed".to_string())),
            };
            let res = fetch_or_load_cached(&url, &allowed, &dir).await;
            (url, res)
        });
    }

    let mut manifest: HashMap<String, String> = HashMap::new();
    let mut files: HashMap<String, Bytes> = HashMap::new();

    while let Some(joined) = join_set.join_next().await {
        match joined {
            Ok((url, Ok((vpath, bytes)))) => {
                manifest.insert(url, vpath.clone());
                files.insert(vpath, bytes);
            }
            Ok((url, Err(reason))) => {
                if allowed_hosts.is_empty() {
                    tracing::debug!(url = %url, reason = %reason, "skipping remote image for PDF probe");
                } else {
                    tracing::warn!(url = %url, reason = %reason, "skipping remote image for PDF");
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, "remote image fetch task failed");
            }
        }
    }

    let manifest_json = serde_json::to_string(&manifest).unwrap_or_else(|_| "{}".to_string());
    FetchedRemoteImages {
        manifest_json,
        files,
    }
}

async fn fetch_or_load_cached(
    raw_url: &str,
    allowed_hosts: &[String],
    img_cache_dir: &Path,
) -> Result<(String, Bytes), String> {
    let parsed = validate_url_basic(raw_url, allowed_hosts)?;
    let hash = sha256_hex(raw_url);

    // 1. Check disk cache first (still after enforcing current host allowlist!).
    if let Some((ext, data)) = load_from_cache(img_cache_dir, &hash) {
        let vpath = format!("/_remote/{hash}.{ext}");
        return Ok((vpath, Bytes::new(data)));
    }

    // 2. Fetch over HTTPS with SSRF validation (DNS resolution + IP block + redirect validation).
    let (ext, data) = fetch_with_ssrf_guard(parsed, allowed_hosts).await?;

    // 3. Persist to disk cache and enforce LRU eviction.
    if let Err(err) = save_to_cache(img_cache_dir, &hash, &ext, &data) {
        tracing::warn!(error = %err, "failed to persist remote image to cache");
    } else {
        evict_cache_if_needed(img_cache_dir, IMG_CACHE_MAX_BYTES, IMG_CACHE_TARGET_BYTES);
    }

    let vpath = format!("/_remote/{hash}.{ext}");
    Ok((vpath, Bytes::new(data)))
}

fn validate_url_basic(raw_url: &str, allowed_hosts: &[String]) -> Result<Url, String> {
    let url = Url::parse(raw_url).map_err(|e| format!("invalid url: {e}"))?;
    if !url.scheme().eq_ignore_ascii_case("https") {
        return Err("only https:// URLs are allowed".to_string());
    }
    let host = url
        .host_str()
        .ok_or_else(|| "URL missing host".to_string())?;

    // Reject IP literals targeting blocked ranges immediately.
    if let Ok(ip) = host.trim_matches(&['[', ']'][..]).parse::<IpAddr>()
        && is_ip_blocked(ip)
    {
        return Err(format!("blocked IP literal: {ip}"));
    }

    if !is_host_allowed(host, allowed_hosts) {
        return Err(format!("host `{host}` is not in pdf_allowed_image_hosts"));
    }

    Ok(url)
}

async fn resolve_and_validate_addrs(host: &str) -> Result<Vec<SocketAddr>, std::io::Error> {
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, 0))
        .await
        .map_err(|e| {
            std::io::Error::new(e.kind(), format!("DNS resolution failed for `{host}`: {e}"))
        })?
        .collect();

    if addrs.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            format!("DNS returned no addresses for `{host}`"),
        ));
    }

    for addr in &addrs {
        if is_ip_blocked(addr.ip()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("DNS resolved `{host}` to blocked IP address {}", addr.ip()),
            ));
        }
    }

    Ok(addrs)
}

/// Custom DNS resolver for `reqwest` that validates every resolved IP against SSRF
/// blocklists at connection time, preventing DNS rebinding while reusing a single
/// `reqwest::Client` (and TLS root store) across all image fetches and redirect hops.
struct SsrfSafeResolver;

impl reqwest::dns::Resolve for SsrfSafeResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs = resolve_and_validate_addrs(&host)
                .await
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { Box::new(e) })?;
            let iter: reqwest::dns::Addrs = Box::new(addrs.into_iter());
            Ok(iter)
        })
    }
}

fn shared_ssrf_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(3))
                .timeout(Duration::from_secs(FETCH_TIMEOUT_SECS))
                .dns_resolver(Arc::new(SsrfSafeResolver))
                .user_agent(concat!("TyPress/", env!("CARGO_PKG_VERSION")))
                .build()
                .map_err(|e| format!("failed to build SSRF-safe HTTP client: {e}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

async fn fetch_with_ssrf_guard(
    mut current_url: Url,
    allowed_hosts: &[String],
) -> Result<(String, Vec<u8>), String> {
    let client = shared_ssrf_client()?;

    for hop in 0..=MAX_REDIRECTS {
        let mut resp = client
            .get(current_url.clone())
            .send()
            .await
            .map_err(|e| format!("HTTP request failed: {e}"))?;

        if resp.status().is_redirection() {
            if hop == MAX_REDIRECTS {
                return Err("too many redirects".to_string());
            }
            let loc = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| "redirect missing Location header".to_string())?;
            let next = current_url
                .join(loc)
                .map_err(|e| format!("invalid redirect URL: {e}"))?;
            current_url = validate_url_basic(next.as_str(), allowed_hosts)?;
            continue;
        }

        if !resp.status().is_success() {
            return Err(format!("HTTP status {}", resp.status()));
        }

        if let Some(len) = resp.content_length()
            && len > MAX_IMAGE_BYTES as u64
        {
            return Err(format!(
                "image exceeds max size ({len} > {MAX_IMAGE_BYTES})"
            ));
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_ascii_lowercase());

        if let Some(ref ct) = content_type {
            let mime = ct.split(';').next().unwrap_or("").trim();
            // Reject obvious non-image responses (e.g. Cloudflare Pages SPA HTML fallback)
            // before buffering the response body.
            if !mime.is_empty()
                && !mime.starts_with("image/")
                && mime != "application/octet-stream"
                && mime != "binary/octet-stream"
            {
                return Err(format!("non-image Content-Type `{mime}`"));
            }
        }

        let mut buf = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("error reading response body: {e}"))?
        {
            if buf.len().saturating_add(chunk.len()) > MAX_IMAGE_BYTES {
                return Err(format!("image exceeded {MAX_IMAGE_BYTES} byte limit"));
            }
            buf.extend_from_slice(&chunk);
        }

        if buf.is_empty() {
            return Err("empty image response".to_string());
        }

        let ext = detect_image_magic(&buf).ok_or_else(|| {
            "response bytes are not a valid supported image (PNG/JPEG/GIF/WebP/SVG)".to_string()
        })?;

        return Ok((ext.to_string(), buf));
    }

    Err("redirect limit exceeded".to_string())
}

/// Strictly detect a supported image format solely from the response's magic bytes.
///
/// Never trusts URL path extensions or `Content-Type` headers alone, so SPA HTML
/// fallbacks or error pages returned with `200 OK` on `.png`/`.jpg` URLs are rejected
/// and degrade gracefully to the PDF placeholder box.
pub fn detect_image_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("png");
    }
    if bytes.len() >= 3 && bytes[0] == 0xff && bytes[1] == 0xd8 && bytes[2] == 0xff {
        return Some("jpg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }

    // SVG: strip optional UTF-8 BOM and leading ASCII whitespace, inspect prefix.
    let stripped = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let trimmed: Vec<u8> = stripped
        .iter()
        .copied()
        .skip_while(|b| b.is_ascii_whitespace())
        .take(1024)
        .collect();
    if let Ok(head) = std::str::from_utf8(&trimmed) {
        let lower = head.to_ascii_lowercase();
        if lower.starts_with("<!doctype html") || lower.starts_with("<html") {
            return None;
        }
        if is_svg_tag_start(&lower)
            || ((lower.starts_with("<?xml")
                || lower.starts_with("<!--")
                || lower.starts_with("<!doctype svg"))
                && contains_svg_tag(&lower))
        {
            return Some("svg");
        }
    }

    None
}

fn is_svg_tag_start(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("<svg") else {
        return false;
    };
    rest.as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
}

fn contains_svg_tag(s: &str) -> bool {
    let mut rest = s;
    while let Some(idx) = rest.find("<svg") {
        let after = &rest[idx..];
        if is_svg_tag_start(after) {
            return true;
        }
        rest = &rest[idx + 4..];
    }
    false
}

fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

fn load_from_cache(dir: &Path, hash: &str) -> Option<(String, Vec<u8>)> {
    for ext in KNOWN_IMAGE_EXTS {
        let path = dir.join(format!("{hash}.{ext}"));
        if path.is_file()
            && let Ok(data) = fs::read(&path)
            && !data.is_empty()
            && data.len() <= MAX_IMAGE_BYTES
        {
            if let Some(detected_ext) = detect_image_magic(&data) {
                // Best-effort touch mtime so LRU retains recently used images.
                touch_file_mtime(&path);
                return Some((detected_ext.to_string(), data));
            } else {
                // Self-heal: remove corrupted or non-image cached entries (e.g. cached HTML).
                tracing::warn!(
                    path = %path.display(),
                    "removing invalid non-image file from img-cache"
                );
                let _ = fs::remove_file(&path);
            }
        }
    }
    None
}

pub(crate) fn touch_file_mtime(path: &Path) {
    if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

fn save_to_cache(dir: &Path, hash: &str, ext: &str, data: &[u8]) -> std::io::Result<()> {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let final_path = dir.join(format!("{hash}.{ext}"));
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!("{hash}.{ext}.tmp.{nanos}.{seq}"));
    fs::write(&tmp_path, data)?;
    if let Err(err) = fs::rename(&tmp_path, &final_path) {
        let _ = fs::remove_file(&tmp_path);
        // On Windows, rename fails if target already exists; overwrite fallback.
        if final_path.exists() {
            return Ok(());
        }
        return Err(err);
    }
    Ok(())
}

/// Evict least-recently-modified cached files when total cache size exceeds `max_bytes`,
/// reducing total size down to `target_bytes`. Skips in-flight `.tmp.` files.
pub fn evict_cache_if_needed(dir: &Path, max_bytes: u64, target_bytes: u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total: u64 = 0;

    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|name| name.contains(".tmp."))
        {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let len = meta.len();
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        total = total.saturating_add(len);
        files.push((path, len, modified));
    }

    if total <= max_bytes {
        return;
    }

    // Oldest modified first (LRU eviction).
    files.sort_by_key(|(_, _, mtime)| *mtime);

    for (path, len, _) in files {
        if total <= target_bytes {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_pic_urls_dedup_and_https_only() {
        let src = r#"
= Demo
#pic("https://img.saulchen.com/file/a.png", alt: "A")
#pic("http://img.saulchen.com/file/insecure.png")
#pic("https://img.saulchen.com/file/a.png", caption: [dup])
#pic(
  "https://img.saulchen.com/file/b.webp",
  width: 80%,
)
#pic("file:///etc/passwd")
"#;
        let urls = extract_pic_urls(src);
        assert_eq!(
            urls,
            vec![
                "https://img.saulchen.com/file/a.png".to_string(),
                "https://img.saulchen.com/file/b.webp".to_string(),
            ]
        );
    }

    #[test]
    fn test_extract_pic_urls_caps_at_max() {
        let mut src = String::new();
        for i in 0..45 {
            src.push_str(&format!(
                "#pic(\"https://img.saulchen.com/file/{i}.png\")\n"
            ));
        }
        let urls = extract_pic_urls(&src);
        assert_eq!(urls.len(), MAX_REMOTE_IMAGES);
        assert_eq!(urls[0], "https://img.saulchen.com/file/0.png");
        assert_eq!(urls[29], "https://img.saulchen.com/file/29.png");
    }

    #[test]
    fn test_host_allowlist_matching() {
        let allowed = parse_allowed_hosts("img.saulchen.com, *.example.org");
        // Exact match
        assert!(is_host_allowed("img.saulchen.com", &allowed));
        assert!(is_host_allowed("IMG.SAULCHEN.COM.", &allowed));
        // Subdomain match on exact entry
        assert!(is_host_allowed("cdn.img.saulchen.com", &allowed));
        // Prefix spoof must fail
        assert!(!is_host_allowed("evilimg.saulchen.com", &allowed));
        assert!(!is_host_allowed("saulchen.com", &allowed));
        // Wildcard entry
        assert!(is_host_allowed("assets.example.org", &allowed));
        assert!(is_host_allowed("a.b.example.org", &allowed));
        assert!(!is_host_allowed("example.org", &allowed));
        assert!(!is_host_allowed("badexample.org", &allowed));
        // Reject bare wildcard
        let bad_allowed = parse_allowed_hosts("*, *.");
        assert!(!is_host_allowed("img.saulchen.com", &bad_allowed));
    }

    #[test]
    fn test_ssrf_ip_blocking() {
        // Blocked IPv4 ranges
        let blocked_v4 = [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "10.255.255.254",
            "100.64.0.1",
            "100.127.255.254",
            "127.0.0.1",
            "127.0.1.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.254",
            "192.0.0.1",
            "192.0.2.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
        ];
        for s in blocked_v4 {
            let ip: IpAddr = s.parse().unwrap();
            assert!(is_ip_blocked(ip), "expected {s} to be blocked");
        }

        // Public IPv4 allowed
        let public_v4 = [
            "1.1.1.1",
            "8.8.8.8",
            "104.21.10.5",
            "172.32.0.1",
            "100.63.255.255",
        ];
        for s in public_v4 {
            let ip: IpAddr = s.parse().unwrap();
            assert!(!is_ip_blocked(ip), "expected {s} to be allowed");
        }

        // Blocked IPv6 ranges (including ULA, link-local, loopback, IPv4-mapped)
        let blocked_v6 = [
            "::",
            "::1",
            "fc00::1",
            "fd12:3456:789a::1",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:192.168.0.1",
            "::ffff:100.64.0.1",
            "64:ff9b::1.1.1.1",
            "2001:db8::1",
            "2001:0000::1",
            "2001:0002:0000::1",
            "2001:10::1",
            "2001:20::1",
        ];
        for s in blocked_v6 {
            let ip: IpAddr = s.parse().unwrap();
            assert!(is_ip_blocked(ip), "expected {s} to be blocked");
        }

        // Public IPv6 allowed (including IPv4-mapped public IP)
        let public_v6 = [
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
            "::ffff:1.1.1.1",
        ];
        for s in public_v6 {
            let ip: IpAddr = s.parse().unwrap();
            assert!(!is_ip_blocked(ip), "expected {s} to be allowed");
        }
    }

    #[test]
    fn test_lru_cache_eviction() {
        let dir = tempfile::tempdir().unwrap();
        let p1 = dir.path().join("a.png");
        let p2 = dir.path().join("b.png");
        let p3 = dir.path().join("c.png");

        fs::write(&p1, vec![1u8; 60]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(&p2, vec![2u8; 60]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(&p3, vec![3u8; 60]).unwrap();

        // Total = 180 > max 150 -> evict oldest until <= 100 (should remove p1 & p2, keep p3)
        evict_cache_if_needed(dir.path(), 150, 100);

        assert!(!p1.exists(), "oldest file should be evicted");
        assert!(!p2.exists(), "second oldest file should be evicted");
        assert!(p3.exists(), "newest file should remain");
    }

    #[test]
    fn test_detect_image_magic_rejects_html_and_accepts_real_images() {
        // Cloudflare Pages SPA HTML fallback must be rejected even if URL ended in .png
        assert_eq!(
            detect_image_magic(b"<!doctype html><html><body><svg></svg></body></html>"),
            None
        );
        assert_eq!(
            detect_image_magic(b"<html><body>Not Found</body></html>"),
            None
        );
        assert_eq!(detect_image_magic(b"{\"error\":\"not found\"}"), None);
        assert_eq!(detect_image_magic(b""), None);

        // Real image magic bytes
        assert_eq!(
            detect_image_magic(b"\x89PNG\r\n\x1a\n\x00\x00"),
            Some("png")
        );
        assert_eq!(detect_image_magic(b"\xff\xd8\xff\xe0JFIF"), Some("jpg"));
        assert_eq!(detect_image_magic(b"GIF89a..."), Some("gif"));
        assert_eq!(
            detect_image_magic(b"RIFF\x24\x00\x00\x00WEBPVP8 "),
            Some("webp")
        );
        assert_eq!(
            detect_image_magic(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"),
            Some("svg")
        );
        assert_eq!(
            detect_image_magic(b"<?xml version=\"1.0\"?>\n<svg viewBox=\"0 0 10 10\"></svg>"),
            Some("svg")
        );
    }

    #[test]
    fn test_load_from_cache_purges_invalid_cached_html() {
        let dir = tempfile::tempdir().unwrap();
        let hash = sha256_hex("https://img.saulchen.com/file/missing.png");
        let poisoned = dir.path().join(format!("{hash}.png"));
        fs::write(&poisoned, b"<!doctype html><html>SPA fallback</html>").unwrap();

        assert!(load_from_cache(dir.path(), &hash).is_none());
        assert!(
            !poisoned.exists(),
            "poisoned non-image cache entry must be purged on read"
        );
    }

    #[tokio::test]
    async fn test_ssrf_resolver_blocks_loopback_and_reuses_shared_client() {
        let err_v4 = resolve_and_validate_addrs("127.0.0.1")
            .await
            .expect_err("loopback IPv4 must be rejected");
        assert_eq!(err_v4.kind(), std::io::ErrorKind::PermissionDenied);

        let err_v6 = resolve_and_validate_addrs("::1")
            .await
            .expect_err("loopback IPv6 must be rejected");
        assert_eq!(err_v6.kind(), std::io::ErrorKind::PermissionDenied);

        let c1 = shared_ssrf_client().expect("shared client") as *const reqwest::Client;
        let c2 = shared_ssrf_client().expect("shared client") as *const reqwest::Client;
        assert_eq!(
            c1, c2,
            "shared SSRF HTTP client must be initialized once and reused"
        );
    }

    #[tokio::test]
    async fn test_fetch_remote_images_concurrent_cache_and_graceful_skip() {
        let dir = tempfile::tempdir().unwrap();
        let allowed = vec!["img.saulchen.com".to_string()];

        let mut src = String::new();
        for i in 0..6 {
            let url = format!("https://img.saulchen.com/file/{i}.png");
            let hash = sha256_hex(&url);
            let fake_png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
            fs::write(dir.path().join(format!("{hash}.png")), fake_png).unwrap();
            src.push_str(&format!("#pic(\"{url}\")\n"));
        }
        // Include a disallowed URL to verify graceful degradation alongside concurrent hits.
        src.push_str("#pic(\"https://blocked.invalid/nope.png\")\n");

        let fetched = fetch_remote_images(&src, &allowed, dir.path()).await;
        assert_eq!(fetched.files.len(), 6);
        let manifest: HashMap<String, String> =
            serde_json::from_str(&fetched.manifest_json).expect("valid manifest json");
        assert_eq!(manifest.len(), 6);
        assert!(!manifest.contains_key("https://blocked.invalid/nope.png"));
    }
}
