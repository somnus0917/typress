use std::collections::BTreeMap;

use anyhow::{Context, Result, anyhow, bail};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Method, StatusCode, multipart};
use serde_json::Value;

use super::{
    DEFAULT_CUSTOM_FILE_FIELD, DEFAULT_CUSTOM_RESPONSE_PATH, TestUploaderResult, UploaderConfig,
    build_file_part, extract_json_path, resolve_url, truncate_body,
};

pub(super) fn build_custom_headers(map: &BTreeMap<String, String>) -> Result<HeaderMap> {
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

pub(super) async fn upload_custom_http(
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
        anyhow!("Could not extract URL at JSON path '{response_path}' from custom HTTP response")
    })?;

    Ok(resolve_url(&extracted, &config.custom_url_prefix))
}

pub(super) async fn test_custom_http(
    client: &Client,
    config: &UploaderConfig,
) -> TestUploaderResult {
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
            };
        }
    };

    let mut resp = match client
        .request(Method::HEAD, endpoint)
        .headers(headers.clone())
        .send()
        .await
    {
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
        resp = match client
            .request(Method::OPTIONS, endpoint)
            .headers(headers)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                return TestUploaderResult {
                    ok: false,
                    status: None,
                    message: format!("OPTIONS fallback failed: {e}"),
                };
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
