use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use reqwest::{multipart, Client, Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

pub const MASKED_SECRET: &str = "••••••••";
const MASK_MARKER: &str = "••••";
const MAX_ERROR_BODY_LEN: usize = 300;
const R2_REGION: &str = "auto";
const R2_SERVICE: &str = "s3";

pub const DEFAULT_IMGBED_BASE_URL: &str = "https://img.saulchen.com";
pub const DEFAULT_IMGBED_UPLOAD_PATH: &str = "/upload";
pub const DEFAULT_IMGBED_UPLOAD_FOLDER: &str = "blog";
pub const DEFAULT_CUSTOM_FILE_FIELD: &str = "file";
pub const DEFAULT_CUSTOM_RESPONSE_PATH: &str = "0.src";
pub const DEFAULT_R2_PREFIX: &str = "blog";

type HmacSha256 = Hmac<Sha256>;

/// Image uploader adapter mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UploaderMode {
    #[default]
    CloudflareImgbed,
    CustomHttp,
    CloudflareR2,
    Disabled,
}

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
}

/// Persistent image uploader configuration stored in SQLite settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UploaderConfig {
    #[serde(deserialize_with = "deserialize_null_default")]
    pub mode: UploaderMode,

    // Cloudflare ImgBed (cloudflare-imgbed on Cloudflare Pages)
    #[serde(deserialize_with = "deserialize_null_default")]
    pub base_url: String,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub upload_path: String,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub auth_code: String,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub api_token: String,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub upload_channel: String,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub upload_folder: String,

    // Custom HTTP multipart uploader
    #[serde(deserialize_with = "deserialize_null_default")]
    pub custom_endpoint: String,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub custom_file_field: String,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub custom_headers: BTreeMap<String, String>,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub custom_response_path: String,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub custom_url_prefix: String,

    // Cloudflare R2 (S3-compatible API with AWS SigV4)
    #[serde(deserialize_with = "deserialize_null_default")]
    pub r2_account_id: String,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub r2_bucket: String,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub r2_access_key_id: String,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub r2_secret_access_key: String,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub r2_public_base_url: String,
    #[serde(deserialize_with = "deserialize_null_default")]
    pub r2_prefix: String,
}

impl Default for UploaderConfig {
    fn default() -> Self {
        Self {
            mode: UploaderMode::CloudflareImgbed,
            base_url: DEFAULT_IMGBED_BASE_URL.to_string(),
            upload_path: DEFAULT_IMGBED_UPLOAD_PATH.to_string(),
            auth_code: String::new(),
            api_token: String::new(),
            upload_channel: String::new(),
            upload_folder: DEFAULT_IMGBED_UPLOAD_FOLDER.to_string(),
            custom_endpoint: String::new(),
            custom_file_field: DEFAULT_CUSTOM_FILE_FIELD.to_string(),
            custom_headers: BTreeMap::new(),
            custom_response_path: DEFAULT_CUSTOM_RESPONSE_PATH.to_string(),
            custom_url_prefix: String::new(),
            r2_account_id: String::new(),
            r2_bucket: String::new(),
            r2_access_key_id: String::new(),
            r2_secret_access_key: String::new(),
            r2_public_base_url: String::new(),
            r2_prefix: DEFAULT_R2_PREFIX.to_string(),
        }
    }
}

impl UploaderConfig {
    /// Build a default configuration populated with optional environment overrides.
    pub fn default_with_env(
        base_url: &str,
        auth_code: Option<&str>,
        api_token: Option<&str>,
    ) -> Self {
        let mut cfg = Self::default();
        let trimmed_base = base_url.trim();
        if !trimmed_base.is_empty() {
            cfg.base_url = trimmed_base.trim_end_matches('/').to_string();
        }
        if let Some(code) = auth_code {
            let trimmed = code.trim();
            if !trimmed.is_empty() {
                cfg.auth_code = trimmed.to_string();
            }
        }
        if let Some(token) = api_token {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                cfg.api_token = trimmed.to_string();
            }
        }
        cfg
    }

    /// Return a copy with all sensitive secret fields masked for API responses.
    pub fn masked(&self) -> Self {
        let mut copy = self.clone();
        if !copy.auth_code.is_empty() {
            copy.auth_code = MASKED_SECRET.to_string();
        }
        if !copy.api_token.is_empty() {
            copy.api_token = MASKED_SECRET.to_string();
        }
        if !copy.r2_secret_access_key.is_empty() {
            copy.r2_secret_access_key = MASKED_SECRET.to_string();
        }
        for value in copy.custom_headers.values_mut() {
            if !value.is_empty() {
                *value = MASKED_SECRET.to_string();
            }
        }
        copy
    }

    /// Preserve existing secrets when incoming fields are empty or contain the mask placeholder.
    pub fn merge_secrets(&mut self, existing: &Self) {
        if is_empty_or_masked(&self.auth_code) {
            self.auth_code = existing.auth_code.clone();
        }
        if is_empty_or_masked(&self.api_token) {
            self.api_token = existing.api_token.clone();
        }
        if is_empty_or_masked(&self.r2_secret_access_key) {
            self.r2_secret_access_key = existing.r2_secret_access_key.clone();
        }
        for (key, value) in self.custom_headers.iter_mut() {
            if is_empty_or_masked(value) {
                if let Some(old_value) = existing.custom_headers.get(key) {
                    *value = old_value.clone();
                }
            }
        }
    }
}

/// Successful upload payload returned to the admin editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadResult {
    pub url: String,
    pub snippet: String,
}

/// Non-destructive uploader connectivity test result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestUploaderResult {
    pub ok: bool,
    pub status: Option<u16>,
    pub message: String,
}

/// Upload an image using the configured adapter mode.
pub async fn upload_image(
    client: &Client,
    config: &UploaderConfig,
    filename: &str,
    content_type: &str,
    bytes: Vec<u8>,
) -> Result<UploadResult> {
    let url = match config.mode {
        UploaderMode::CloudflareImgbed => {
            upload_cloudflare_imgbed(client, config, filename, content_type, bytes).await?
        }
        UploaderMode::CustomHttp => {
            upload_custom_http(client, config, filename, content_type, bytes).await?
        }
        UploaderMode::CloudflareR2 => {
            upload_cloudflare_r2(client, config, filename, content_type, bytes).await?
        }
        UploaderMode::Disabled => {
            bail!("Image uploading is disabled; switch uploader mode in settings or paste external image URLs directly.");
        }
    };

    let alt = alt_from_filename(filename);
    let snippet = format_pic_snippet(&url, &alt);
    Ok(UploadResult { url, snippet })
}

/// Perform a non-destructive connectivity check for the configured uploader mode.
pub async fn test_uploader(client: &Client, config: &UploaderConfig) -> TestUploaderResult {
    match config.mode {
        UploaderMode::Disabled => TestUploaderResult {
            ok: false,
            status: None,
            message: "Uploader is disabled (external URL mode only).".to_string(),
        },
        UploaderMode::CloudflareImgbed => test_cloudflare_imgbed(client, config).await,
        UploaderMode::CustomHttp => test_custom_http(client, config).await,
        UploaderMode::CloudflareR2 => test_cloudflare_r2(client, config).await,
    }
}

fn is_empty_or_masked(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.is_empty() || trimmed.contains(MASK_MARKER)
}

fn escape_typst_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\r' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

fn alt_from_filename(filename: &str) -> String {
    let trimmed = filename.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    Path::new(trimmed)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(trimmed)
        .trim()
        .to_string()
}

pub fn format_pic_snippet(url: &str, alt: &str) -> String {
    format!(
        "#pic(\"{}\", alt: \"{}\")",
        escape_typst_string(url),
        escape_typst_string(alt)
    )
}

fn truncate_body(body: &str) -> String {
    let compact = body.trim().replace('\n', " ");
    if compact.chars().count() <= MAX_ERROR_BODY_LEN {
        compact
    } else {
        let mut s: String = compact.chars().take(MAX_ERROR_BODY_LEN).collect();
        s.push('…');
        s
    }
}

fn build_file_part(filename: &str, content_type: &str, bytes: Vec<u8>) -> Result<multipart::Part> {
    let safe_name = if filename.trim().is_empty() {
        "upload.bin".to_string()
    } else {
        filename.trim().to_string()
    };
    let mime = if content_type.trim().is_empty() {
        "application/octet-stream"
    } else {
        content_type.trim()
    };
    let fallback_bytes = bytes.clone();
    let fallback_name = safe_name.clone();
    match multipart::Part::bytes(bytes)
        .file_name(safe_name)
        .mime_str(mime)
    {
        Ok(p) => Ok(p),
        Err(_) => multipart::Part::bytes(fallback_bytes)
            .file_name(fallback_name)
            .mime_str("application/octet-stream")
            .context("failed to build fallback MIME part"),
    }
}

fn build_imgbed_upload_url(config: &UploaderConfig) -> Result<Url> {
    let base = config.base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        bail!("Cloudflare ImgBed base_url is not configured.");
    }
    let path = config.upload_path.trim();
    let normalized_path = if path.is_empty() {
        DEFAULT_IMGBED_UPLOAD_PATH.to_string()
    } else if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };

    let mut url = Url::parse(&format!("{base}{normalized_path}"))
        .with_context(|| format!("invalid Cloudflare ImgBed upload URL: {base}{normalized_path}"))?;

    {
        let mut qp = url.query_pairs_mut();
        if !config.auth_code.trim().is_empty() {
            qp.append_pair("authCode", config.auth_code.trim());
        }
        if !config.upload_channel.trim().is_empty() {
            qp.append_pair("uploadChannel", config.upload_channel.trim());
        }
        if !config.upload_folder.trim().is_empty() {
            qp.append_pair("uploadFolder", config.upload_folder.trim());
        }
    }

    Ok(url)
}

async fn upload_cloudflare_imgbed(
    client: &Client,
    config: &UploaderConfig,
    filename: &str,
    content_type: &str,
    bytes: Vec<u8>,
) -> Result<String> {
    let url = build_imgbed_upload_url(config)?;
    let part = build_file_part(filename, content_type, bytes)?;
    let form = multipart::Form::new().part("file", part);

    let mut req = client.post(url).multipart(form);
    if !config.api_token.trim().is_empty() {
        let token = config.api_token.trim();
        req = req.header(AUTHORIZATION, format!("Bearer {token}"));
    }

    let resp = req
        .send()
        .await
        .context("failed to send upload request to Cloudflare ImgBed")?;
    let status = resp.status();
    let body = resp
        .text()
        .await
        .context("failed to read response from Cloudflare ImgBed")?;

    if !status.is_success() {
        bail!(
            "Cloudflare ImgBed upload failed with HTTP {}: {}",
            status.as_u16(),
            truncate_body(&body)
        );
    }

    let value: Value = serde_json::from_str(&body).with_context(|| {
        format!(
            "Cloudflare ImgBed returned non-JSON response: {}",
            truncate_body(&body)
        )
    })?;

    parse_imgbed_response(&value, &config.base_url)
}

/// Parse Cloudflare ImgBed response (`[{"src":"..."}]`, `{"src":"..."}`, or `{"url":"..."}`)
/// and resolve relative URLs against `base_url`.
pub fn parse_imgbed_response(value: &Value, base_url: &str) -> Result<String> {
    let raw = match value {
        Value::Array(items) => {
            let first = items
                .first()
                .ok_or_else(|| anyhow!("Cloudflare ImgBed returned an empty JSON array"))?;
            extract_src_or_url(first)
                .ok_or_else(|| anyhow!("Cloudflare ImgBed array item missing 'src' or 'url' field"))?
        }
        Value::Object(_) => extract_src_or_url(value)
            .ok_or_else(|| anyhow!("Cloudflare ImgBed response object missing 'src' or 'url' field"))?,
        _ => bail!("Cloudflare ImgBed response must be a JSON array or object"),
    };

    Ok(resolve_url(raw, base_url))
}

fn extract_src_or_url(obj: &Value) -> Option<&str> {
    obj.get("src")
        .or_else(|| obj.get("url"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Resolve a possibly-relative URL against `base_url`.
pub fn resolve_url(raw: &str, base_url: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_string();
    }
    if trimmed.starts_with("//") {
        return format!("https:{trimmed}");
    }
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return trimmed.to_string();
    }
    if trimmed.starts_with('/') {
        format!("{base}{trimmed}")
    } else {
        format!("{base}/{trimmed}")
    }
}

/// Extract a string value from JSON using a dot-separated path supporting
/// object keys and numeric array indices (e.g. `0.src`, `data.url`, `items.1.href`).
pub fn extract_json_path(value: &Value, path: &str) -> Option<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut current = value;
    for segment in trimmed.split('.') {
        let seg = segment.trim();
        if seg.is_empty() {
            return None;
        }
        match current {
            Value::Array(items) => {
                let idx: usize = seg.parse().ok()?;
                current = items.get(idx)?;
            }
            Value::Object(map) => {
                current = map.get(seg)?;
            }
            _ => return None,
        }
    }

    match current {
        Value::String(s) => {
            let v = s.trim();
            if v.is_empty() {
                None
            } else {
                Some(v.to_string())
            }
        }
        _ => None,
    }
}

fn build_custom_headers(map: &BTreeMap<String, String>) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    for (k, v) in map {
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        let header_name = HeaderName::from_bytes(key.as_bytes())
            .with_context(|| format!("invalid custom header name: {key}"))?;
        let header_value = HeaderValue::from_str(v.trim())
            .with_context(|| format!("invalid value for custom header '{key}'"))?;
        headers.insert(header_name, header_value);
    }
    Ok(headers)
}

async fn upload_custom_http(
    client: &Client,
    config: &UploaderConfig,
    filename: &str,
    content_type: &str,
    bytes: Vec<u8>,
) -> Result<String> {
    let endpoint = config.custom_endpoint.trim();
    if endpoint.is_empty() {
        bail!("Custom HTTP endpoint is not configured.");
    }
    let field_name = if config.custom_file_field.trim().is_empty() {
        DEFAULT_CUSTOM_FILE_FIELD
    } else {
        config.custom_file_field.trim()
    };
    let response_path = if config.custom_response_path.trim().is_empty() {
        DEFAULT_CUSTOM_RESPONSE_PATH
    } else {
        config.custom_response_path.trim()
    };

    let headers = build_custom_headers(&config.custom_headers)?;
    let part = build_file_part(filename, content_type, bytes)?;
    let form = multipart::Form::new().part(field_name.to_string(), part);

    let resp = client
        .post(endpoint)
        .headers(headers)
        .multipart(form)
        .send()
        .await
        .context("failed to send upload request to custom HTTP endpoint")?;

    let status = resp.status();
    let body = resp
        .text()
        .await
        .context("failed to read response from custom HTTP endpoint")?;

    if !status.is_success() {
        bail!(
            "Custom HTTP upload failed with HTTP {}: {}",
            status.as_u16(),
            truncate_body(&body)
        );
    }

    let value: Value = serde_json::from_str(&body).with_context(|| {
        format!(
            "Custom HTTP endpoint returned non-JSON response: {}",
            truncate_body(&body)
        )
    })?;

    let extracted = extract_json_path(&value, response_path).ok_or_else(|| {
        anyhow!(
            "Could not extract URL at JSON path '{response_path}' from custom HTTP response"
        )
    })?;

    Ok(resolve_url(&extracted, &config.custom_url_prefix))
}

fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts keys of any size");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// Percent-encode a string per AWS SigV4 rules (unreserved: A-Z a-z 0-9 - _ . ~).
fn aws_uri_encode(input: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        let is_unreserved = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if is_unreserved || (!encode_slash && byte == b'/') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SigV4Output {
    pub amz_date: String,
    pub payload_hash: String,
    pub canonical_request: String,
    pub string_to_sign: String,
    pub authorization: String,
}

pub(crate) fn sign_s3_request(
    method: &str,
    host: &str,
    canonical_uri: &str,
    canonical_query: &str,
    content_type: Option<&str>,
    payload_hash: &str,
    access_key_id: &str,
    secret_access_key: &str,
    region: &str,
    service: &str,
    now: DateTime<Utc>,
) -> SigV4Output {
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = now.format("%Y%m%d").to_string();

    // Headers must be sorted alphabetically by lowercase name.
    let mut header_entries: Vec<(&str, String)> = Vec::with_capacity(4);
    if let Some(ct) = content_type {
        header_entries.push(("content-type", ct.trim().to_string()));
    }
    header_entries.push(("host", host.trim().to_string()));
    header_entries.push(("x-amz-content-sha256", payload_hash.to_string()));
    header_entries.push(("x-amz-date", amz_date.clone()));
    header_entries.sort_by(|a, b| a.0.cmp(b.0));

    let canonical_headers = header_entries
        .iter()
        .map(|(k, v)| format!("{k}:{v}\n"))
        .collect::<String>();
    let signed_headers = header_entries
        .iter()
        .map(|(k, _)| *k)
        .collect::<Vec<_>>()
        .join(";");

    let canonical_request = format!(
        "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let credential_scope = format!("{date_stamp}/{region}/{service}/aws4_request");
    let canonical_request_hash = sha256_hex(canonical_request.as_bytes());
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{canonical_request_hash}"
    );

    let k_secret = format!("AWS4{secret_access_key}");
    let k_date = hmac_sha256(k_secret.as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex::encode(hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );

    SigV4Output {
        amz_date,
        payload_hash: payload_hash.to_string(),
        canonical_request,
        string_to_sign,
        authorization,
    }
}

fn extension_from_filename_or_mime(filename: &str, content_type: &str) -> String {
    if let Some(ext) = Path::new(filename.trim())
        .extension()
        .and_then(|e| e.to_str())
    {
        let clean: String = ext
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if !clean.is_empty() && clean.len() <= 10 {
            return clean;
        }
    }

    match content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        "image/avif" => "avif",
        "image/bmp" => "bmp",
        "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
        _ => "bin",
    }
    .to_string()
}

fn build_r2_object_key(prefix: &str, now: DateTime<Utc>, sha256_hex_str: &str, ext: &str) -> String {
    let hash16: String = sha256_hex_str.chars().take(16).collect();
    let yyyy = now.format("%Y");
    let mm = now.format("%m");
    let clean_prefix = prefix.trim().trim_matches('/');
    if clean_prefix.is_empty() {
        format!("{yyyy}/{mm}/{hash16}.{ext}")
    } else {
        format!("{clean_prefix}/{yyyy}/{mm}/{hash16}.{ext}")
    }
}

fn validate_r2_config(config: &UploaderConfig) -> Result<()> {
    if config.r2_account_id.trim().is_empty() {
        bail!("Cloudflare R2 account ID is required.");
    }
    if config.r2_bucket.trim().is_empty() {
        bail!("Cloudflare R2 bucket name is required.");
    }
    if config.r2_access_key_id.trim().is_empty() {
        bail!("Cloudflare R2 access key ID is required.");
    }
    if config.r2_secret_access_key.trim().is_empty() {
        bail!("Cloudflare R2 secret access key is required.");
    }
    Ok(())
}

async fn upload_cloudflare_r2(
    client: &Client,
    config: &UploaderConfig,
    filename: &str,
    content_type: &str,
    bytes: Vec<u8>,
) -> Result<String> {
    validate_r2_config(config)?;
    let public_base = config.r2_public_base_url.trim().trim_end_matches('/');
    if public_base.is_empty() {
        bail!("Cloudflare R2 public base URL is required.");
    }

    let account_id = config.r2_account_id.trim();
    let bucket = config.r2_bucket.trim();
    let access_key = config.r2_access_key_id.trim();
    let secret_key = config.r2_secret_access_key.trim();

    let payload_hash = sha256_hex(&bytes);
    let ext = extension_from_filename_or_mime(filename, content_type);
    let now = Utc::now();
    let key = build_r2_object_key(&config.r2_prefix, now, &payload_hash, &ext);

    let host = format!("{account_id}.r2.cloudflarestorage.com");
    let canonical_uri = format!(
        "/{}/{}",
        aws_uri_encode(bucket, true),
        aws_uri_encode(&key, false)
    );
    let ct = if content_type.trim().is_empty() {
        "application/octet-stream"
    } else {
        content_type.trim()
    };

    let sig = sign_s3_request(
        "PUT",
        &host,
        &canonical_uri,
        "",
        Some(ct),
        &payload_hash,
        access_key,
        secret_key,
        R2_REGION,
        R2_SERVICE,
        now,
    );

    let url = format!("https://{host}{canonical_uri}");
    let resp = client
        .put(&url)
        .header(CONTENT_TYPE, ct)
        .header("x-amz-date", sig.amz_date)
        .header("x-amz-content-sha256", sig.payload_hash)
        .header(AUTHORIZATION, sig.authorization)
        .body(bytes)
        .send()
        .await
        .context("failed to upload object to Cloudflare R2")?;

    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        bail!(
            "Cloudflare R2 upload failed with HTTP {}: {}",
            status.as_u16(),
            truncate_body(&body)
        );
    }

    Ok(format!("{public_base}/{key}"))
}

async fn test_cloudflare_imgbed(client: &Client, config: &UploaderConfig) -> TestUploaderResult {
    let base = config.base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return TestUploaderResult {
            ok: false,
            status: None,
            message: "base_url is empty.".to_string(),
        };
    }

    let mut req = client.request(Method::HEAD, base);
    if !config.api_token.trim().is_empty() {
        req = req.header(AUTHORIZATION, format!("Bearer {}", config.api_token.trim()));
    }

    let mut resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            return TestUploaderResult {
                ok: false,
                status: None,
                message: format!("Connection failed: {e}"),
            }
        }
    };

    if resp.status() == StatusCode::METHOD_NOT_ALLOWED {
        let mut get_req = client.get(base);
        if !config.api_token.trim().is_empty() {
            get_req = get_req.header(AUTHORIZATION, format!("Bearer {}", config.api_token.trim()));
        }
        resp = match get_req.send().await {
            Ok(r) => r,
            Err(e) => {
                return TestUploaderResult {
                    ok: false,
                    status: None,
                    message: format!("GET fallback failed: {e}"),
                }
            }
        };
    }

    let code = resp.status().as_u16();
    let ok = resp.status().is_success() || resp.status().is_redirection();
    let message = if ok {
        format!("Cloudflare ImgBed reachable (HTTP {code}).")
    } else if matches!(resp.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        format!("Endpoint reached but returned HTTP {code} (check auth_code / api_token).")
    } else {
        format!("Unexpected HTTP status {code} from {base}.")
    };

    TestUploaderResult {
        ok,
        status: Some(code),
        message,
    }
}

async fn test_custom_http(client: &Client, config: &UploaderConfig) -> TestUploaderResult {
    let endpoint = config.custom_endpoint.trim();
    if endpoint.is_empty() {
        return TestUploaderResult {
            ok: false,
            status: None,
            message: "custom_endpoint is empty.".to_string(),
        };
    }

    let headers = match build_custom_headers(&config.custom_headers) {
        Ok(h) => h,
        Err(e) => {
            return TestUploaderResult {
                ok: false,
                status: None,
                message: format!("Invalid custom headers: {e}"),
            }
        }
    };

    let mut resp = match client.request(Method::HEAD, endpoint).headers(headers.clone()).send().await {
        Ok(r) => r,
        Err(e) => {
            return TestUploaderResult {
                ok: false,
                status: None,
                message: format!("Connection failed: {e}"),
            }
        }
    };

    if resp.status() == StatusCode::METHOD_NOT_ALLOWED {
        resp = match client.request(Method::OPTIONS, endpoint).headers(headers).send().await {
            Ok(r) => r,
            Err(e) => {
                return TestUploaderResult {
                    ok: false,
                    status: None,
                    message: format!("OPTIONS fallback failed: {e}"),
                }
            }
        };
    }

    let code = resp.status().as_u16();
    let ok = resp.status().is_success() || resp.status().is_redirection();
    let message = if ok {
        format!("Custom HTTP endpoint reachable (HTTP {code}).")
    } else {
        format!("Custom HTTP endpoint returned HTTP {code}.")
    };

    TestUploaderResult {
        ok,
        status: Some(code),
        message,
    }
}

async fn test_cloudflare_r2(client: &Client, config: &UploaderConfig) -> TestUploaderResult {
    if let Err(e) = validate_r2_config(config) {
        return TestUploaderResult {
            ok: false,
            status: None,
            message: e.to_string(),
        };
    }

    let account_id = config.r2_account_id.trim();
    let bucket = config.r2_bucket.trim();
    let access_key = config.r2_access_key_id.trim();
    let secret_key = config.r2_secret_access_key.trim();

    let host = format!("{account_id}.r2.cloudflarestorage.com");
    let canonical_uri = format!("/{}", aws_uri_encode(bucket, true));
    let canonical_query = "list-type=2&max-keys=1";
    let empty_hash = sha256_hex(b"");
    let now = Utc::now();

    let sig = sign_s3_request(
        "GET",
        &host,
        &canonical_uri,
        canonical_query,
        None,
        &empty_hash,
        access_key,
        secret_key,
        R2_REGION,
        R2_SERVICE,
        now,
    );

    let url = format!("https://{host}{canonical_uri}?{canonical_query}");
    let resp = match client
        .get(&url)
        .header("x-amz-date", sig.amz_date)
        .header("x-amz-content-sha256", sig.payload_hash)
        .header(AUTHORIZATION, sig.authorization)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return TestUploaderResult {
                ok: false,
                status: None,
                message: format!("R2 request failed: {e}"),
            }
        }
    };

    let code = resp.status().as_u16();
    if resp.status().is_success() {
        TestUploaderResult {
            ok: true,
            status: Some(code),
            message: format!("R2 bucket '{bucket}' reachable and credentials valid (HTTP {code})."),
        }
    } else {
        let body = resp.text().await.unwrap_or_default();
        TestUploaderResult {
            ok: false,
            status: Some(code),
            message: format!("R2 returned HTTP {code}: {}", truncate_body(&body)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    #[test]
    fn test_parse_imgbed_array_relative_url() {
        let val = json!([{ "src": "/file/abc123.png" }]);
        let url = parse_imgbed_response(&val, "https://img.saulchen.com").unwrap();
        assert_eq!(url, "https://img.saulchen.com/file/abc123.png");
    }

    #[test]
    fn test_parse_imgbed_array_trailing_slash_base() {
        let val = json!([{ "src": "/file/abc123.webp" }]);
        let url = parse_imgbed_response(&val, "https://img.saulchen.com/").unwrap();
        assert_eq!(url, "https://img.saulchen.com/file/abc123.webp");
    }

    #[test]
    fn test_parse_imgbed_object_src_and_url() {
        let obj_src = json!({ "src": "https://cdn.example.com/a.jpg" });
        assert_eq!(
            parse_imgbed_response(&obj_src, "https://img.saulchen.com").unwrap(),
            "https://cdn.example.com/a.jpg"
        );

        let obj_url = json!({ "url": "/file/b.png" });
        assert_eq!(
            parse_imgbed_response(&obj_url, "https://img.saulchen.com").unwrap(),
            "https://img.saulchen.com/file/b.png"
        );
    }

    #[test]
    fn test_parse_imgbed_empty_array_errors() {
        let val = json!([]);
        assert!(parse_imgbed_response(&val, "https://img.saulchen.com").is_err());
    }

    #[test]
    fn test_extract_json_path_variants() {
        let data = json!({
            "data": {
                "url": "https://example.com/img.png",
                "items": [
                    { "src": "/first.png" },
                    { "src": "/second.png" }
                ]
            }
        });
        assert_eq!(
            extract_json_path(&data, "data.url"),
            Some("https://example.com/img.png".to_string())
        );
        assert_eq!(
            extract_json_path(&data, "data.items.0.src"),
            Some("/first.png".to_string())
        );
        assert_eq!(
            extract_json_path(&data, "data.items.1.src"),
            Some("/second.png".to_string())
        );
        assert_eq!(extract_json_path(&data, "data.items.5.src"), None);
        assert_eq!(extract_json_path(&data, "data.missing"), None);

        let arr = json!([{ "src": "/from-array.webp" }]);
        assert_eq!(
            extract_json_path(&arr, "0.src"),
            Some("/from-array.webp".to_string())
        );
    }

    #[test]
    fn test_secret_masking_and_merge_secrets() {
        let mut existing = UploaderConfig::default_with_env(
            "https://img.saulchen.com",
            Some("secret-auth-code"),
            Some("secret-api-token"),
        );
        existing.r2_secret_access_key = "secret-r2-key".to_string();
        existing
            .custom_headers
            .insert("X-API-Key".to_string(), "header-secret".to_string());

        let masked = existing.masked();
        assert_eq!(masked.auth_code, MASKED_SECRET);
        assert_eq!(masked.api_token, MASKED_SECRET);
        assert_eq!(masked.r2_secret_access_key, MASKED_SECRET);
        assert_eq!(
            masked.custom_headers.get("X-API-Key").map(String::as_str),
            Some(MASKED_SECRET)
        );

        // Saving masked values preserves originals
        let mut incoming = masked.clone();
        incoming.upload_folder = "photos".to_string();
        incoming.merge_secrets(&existing);
        assert_eq!(incoming.auth_code, "secret-auth-code");
        assert_eq!(incoming.api_token, "secret-api-token");
        assert_eq!(incoming.r2_secret_access_key, "secret-r2-key");
        assert_eq!(
            incoming.custom_headers.get("X-API-Key").map(String::as_str),
            Some("header-secret")
        );
        assert_eq!(incoming.upload_folder, "photos");

        // Saving empty string also preserves existing secret, while explicit new value replaces it
        let mut incoming_update = UploaderConfig::default();
        incoming_update.auth_code = String::new();
        incoming_update.api_token = "new-token".to_string();
        incoming_update
            .custom_headers
            .insert("X-API-Key".to_string(), String::new());
        incoming_update.merge_secrets(&existing);
        assert_eq!(incoming_update.auth_code, "secret-auth-code");
        assert_eq!(incoming_update.api_token, "new-token");
        assert_eq!(incoming_update.r2_secret_access_key, "secret-r2-key");
        assert_eq!(
            incoming_update
                .custom_headers
                .get("X-API-Key")
                .map(String::as_str),
            Some("header-secret")
        );
    }

    #[test]
    fn test_format_pic_snippet_escaping() {
        let snippet = format_pic_snippet(
            "https://img.saulchen.com/file/a\"b.png",
            "hello \"world\" \\ test\nline2",
        );
        assert_eq!(
            snippet,
            "#pic(\"https://img.saulchen.com/file/a\\\"b.png\", alt: \"hello \\\"world\\\" \\\\ test line2\")"
        );
    }

    #[test]
    fn test_uploader_mode_serde_snake_case() {
        assert_eq!(
            serde_json::to_string(&UploaderMode::CloudflareImgbed).unwrap(),
            "\"cloudflare_imgbed\""
        );
        assert_eq!(
            serde_json::to_string(&UploaderMode::CustomHttp).unwrap(),
            "\"custom_http\""
        );
        assert_eq!(
            serde_json::to_string(&UploaderMode::CloudflareR2).unwrap(),
            "\"cloudflare_r2\""
        );
        assert_eq!(
            serde_json::to_string(&UploaderMode::Disabled).unwrap(),
            "\"disabled\""
        );
    }

    #[test]
    fn test_sigv4_canonical_signing_sanity() {
        let now = Utc.with_ymd_and_hms(2026, 5, 1, 12, 34, 56).unwrap();
        let payload_hash = sha256_hex(b"hello-world");
        let sig = sign_s3_request(
            "PUT",
            "acct123.r2.cloudflarestorage.com",
            "/my-bucket/blog/2026/05/abc.png",
            "",
            Some("image/png"),
            &payload_hash,
            "AKIAEXAMPLE",
            "SECRETEXAMPLE",
            "auto",
            "s3",
            now,
        );

        assert_eq!(sig.amz_date, "20260501T123456Z");
        assert!(sig.canonical_request.starts_with(
            "PUT\n/my-bucket/blog/2026/05/abc.png\n\n\
             content-type:image/png\n\
             host:acct123.r2.cloudflarestorage.com\n\
             x-amz-content-sha256:"
        ));
        assert!(sig.canonical_request.contains(
            "\ncontent-type;host;x-amz-content-sha256;x-amz-date\n"
        ));
        assert!(sig
            .string_to_sign
            .starts_with("AWS4-HMAC-SHA256\n20260501T123456Z\n20260501/auto/s3/aws4_request\n"));
        assert!(sig.authorization.starts_with(
            "AWS4-HMAC-SHA256 Credential=AKIAEXAMPLE/20260501/auto/s3/aws4_request, SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date, Signature="
        ));

        // Deterministic check
        let sig2 = sign_s3_request(
            "PUT",
            "acct123.r2.cloudflarestorage.com",
            "/my-bucket/blog/2026/05/abc.png",
            "",
            Some("image/png"),
            &payload_hash,
            "AKIAEXAMPLE",
            "SECRETEXAMPLE",
            "auto",
            "s3",
            now,
        );
        assert_eq!(sig.authorization, sig2.authorization);
    }

    #[test]
    fn test_r2_object_key_and_extension() {
        let now = Utc.with_ymd_and_hms(2026, 5, 1, 0, 0, 0).unwrap();
        let hash = "0123456789abcdef9999999999999999";
        assert_eq!(
            build_r2_object_key("/blog/", now, hash, "webp"),
            "blog/2026/05/0123456789abcdef.webp"
        );
        assert_eq!(
            build_r2_object_key("", now, hash, "png"),
            "2026/05/0123456789abcdef.png"
        );
        assert_eq!(extension_from_filename_or_mime("shot.PNG", "image/png"), "png");
        assert_eq!(extension_from_filename_or_mime("noext", "image/jpeg"), "jpg");
    }

    #[test]
    fn test_uploader_config_deserializes_nulls_to_defaults() {
        let raw = json!({
            "mode": null,
            "base_url": "https://img.example.com",
            "upload_channel": null,
            "auth_code": null,
            "api_token": null,
            "r2_secret_access_key": null,
            "custom_headers": null
        });
        let cfg: UploaderConfig = serde_json::from_value(raw).expect("null fields must deserialize");
        assert_eq!(cfg.mode, UploaderMode::CloudflareImgbed);
        assert_eq!(cfg.base_url, "https://img.example.com");
        assert_eq!(cfg.upload_path, DEFAULT_IMGBED_UPLOAD_PATH);
        assert_eq!(cfg.upload_folder, DEFAULT_IMGBED_UPLOAD_FOLDER);
        assert_eq!(cfg.upload_channel, "");
        assert_eq!(cfg.auth_code, "");
        assert_eq!(cfg.api_token, "");
        assert_eq!(cfg.r2_secret_access_key, "");
        assert!(cfg.custom_headers.is_empty());

        // Empty JSON object still preserves UploaderConfig::default() non-empty defaults.
        let from_empty: UploaderConfig = serde_json::from_str("{}").expect("empty object");
        assert_eq!(from_empty, UploaderConfig::default());
    }
}
