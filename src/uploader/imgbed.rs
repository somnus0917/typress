use anyhow::{Context, Result, anyhow, bail};
use reqwest::header::AUTHORIZATION;
use reqwest::{Client, Method, StatusCode, multipart};
use serde_json::Value;
use url::Url;

use super::{
    DEFAULT_IMGBED_UPLOAD_PATH, TestUploaderResult, UploaderConfig, build_file_part, resolve_url,
    truncate_body,
};

pub(super) fn build_imgbed_upload_url(config: &UploaderConfig) -> Result<Url> {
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

    let mut url = Url::parse(&format!("{base}{normalized_path}")).with_context(|| {
        format!("invalid Cloudflare ImgBed upload URL: {base}{normalized_path}")
    })?;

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

pub(super) async fn upload_cloudflare_imgbed(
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
            extract_src_or_url(first).ok_or_else(|| {
                anyhow!("Cloudflare ImgBed array item missing 'src' or 'url' field")
            })?
        }
        Value::Object(_) => extract_src_or_url(value).ok_or_else(|| {
            anyhow!("Cloudflare ImgBed response object missing 'src' or 'url' field")
        })?,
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

pub(super) async fn test_cloudflare_imgbed(
    client: &Client,
    config: &UploaderConfig,
) -> TestUploaderResult {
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
            };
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
                };
            }
        };
    }

    let code = resp.status().as_u16();
    let ok = resp.status().is_success() || resp.status().is_redirection();
    let message = if ok {
        format!("Cloudflare ImgBed reachable (HTTP {code}).")
    } else if matches!(
        resp.status(),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
    ) {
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
