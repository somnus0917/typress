use std::path::Path;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use reqwest::Client;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use sha2::{Digest, Sha256};

use super::{R2_REGION, R2_SERVICE, TestUploaderResult, UploaderConfig, truncate_body};

type HmacSha256 = Hmac<Sha256>;

pub(super) fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

#[expect(clippy::expect_used, reason = "HMAC-SHA256 accepts keys of any length")]
fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts keys of any size");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// Percent-encode a string per AWS SigV4 rules (unreserved: A-Z a-z 0-9 - _ . ~).
fn aws_uri_encode(input: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        let is_unreserved =
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if is_unreserved || (!encode_slash && byte == b'/') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

#[derive(Debug, Clone)]
pub(crate) struct SigV4Request<'a> {
    pub method: &'a str,
    pub host: &'a str,
    pub canonical_uri: &'a str,
    pub canonical_query: &'a str,
    pub content_type: Option<&'a str>,
    pub payload_hash: &'a str,
    pub access_key_id: &'a str,
    pub secret_access_key: &'a str,
    pub region: &'a str,
    pub service: &'a str,
    pub now: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SigV4Output {
    pub amz_date: String,
    pub payload_hash: String,
    pub canonical_request: String,
    pub string_to_sign: String,
    pub authorization: String,
}

pub(crate) fn sign_s3_request(req: &SigV4Request<'_>) -> SigV4Output {
    let amz_date = req.now.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = req.now.format("%Y%m%d").to_string();

    // Headers must be sorted alphabetically by lowercase name.
    let mut header_entries: Vec<(&str, String)> = Vec::with_capacity(4);
    if let Some(ct) = req.content_type {
        header_entries.push(("content-type", ct.trim().to_string()));
    }
    header_entries.push(("host", req.host.trim().to_string()));
    header_entries.push(("x-amz-content-sha256", req.payload_hash.to_string()));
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
        "{}\n{}\n{}\n{}\n{}\n{}",
        req.method,
        req.canonical_uri,
        req.canonical_query,
        canonical_headers,
        signed_headers,
        req.payload_hash
    );
    let credential_scope = format!("{date_stamp}/{}/{}/aws4_request", req.region, req.service);
    let canonical_request_hash = sha256_hex(canonical_request.as_bytes());
    let string_to_sign =
        format!("AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{canonical_request_hash}");

    let k_secret = format!("AWS4{}", req.secret_access_key);
    let k_date = hmac_sha256(k_secret.as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, req.region.as_bytes());
    let k_service = hmac_sha256(&k_region, req.service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex::encode(hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}",
        req.access_key_id
    );

    SigV4Output {
        amz_date,
        payload_hash: req.payload_hash.to_string(),
        canonical_request,
        string_to_sign,
        authorization,
    }
}

pub(super) fn extension_from_filename_or_mime(filename: &str, content_type: &str) -> String {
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

    match content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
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

pub(super) fn build_r2_object_key(
    prefix: &str,
    now: DateTime<Utc>,
    sha256_hex_str: &str,
    ext: &str,
) -> String {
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

pub(super) async fn upload_cloudflare_r2(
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

    let sig = sign_s3_request(&SigV4Request {
        method: "PUT",
        host: &host,
        canonical_uri: &canonical_uri,
        canonical_query: "",
        content_type: Some(ct),
        payload_hash: &payload_hash,
        access_key_id: access_key,
        secret_access_key: secret_key,
        region: R2_REGION,
        service: R2_SERVICE,
        now,
    });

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

pub(super) async fn test_cloudflare_r2(
    client: &Client,
    config: &UploaderConfig,
) -> TestUploaderResult {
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

    let sig = sign_s3_request(&SigV4Request {
        method: "GET",
        host: &host,
        canonical_uri: &canonical_uri,
        canonical_query,
        content_type: None,
        payload_hash: &empty_hash,
        access_key_id: access_key,
        secret_access_key: secret_key,
        region: R2_REGION,
        service: R2_SERVICE,
        now,
    });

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
            };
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
