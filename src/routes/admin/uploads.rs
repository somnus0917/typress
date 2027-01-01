use axum::Json;
use axum::body::Bytes;
use axum::extract::{Multipart, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::db::queries;
use crate::typst_engine::remote_images;
use crate::uploader::{self, UploaderConfig};

pub(super) fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if let Some(ext) = remote_images::detect_image_magic(bytes) {
        return match ext {
            "png" => Some("image/png"),
            "jpg" => Some("image/jpeg"),
            "gif" => Some("image/gif"),
            "webp" => Some("image/webp"),
            "svg" => Some("image/svg+xml"),
            _ => None,
        };
    }
    if bytes.len() >= 12
        && &bytes[4..8] == b"ftyp"
        && (&bytes[8..12] == b"avif" || &bytes[8..12] == b"avis")
    {
        return Some("image/avif");
    }
    None
}

pub(super) fn parse_uploader_config_value(val: &Value) -> Result<UploaderConfig, String> {
    match val {
        Value::String(s) => serde_json::from_str::<UploaderConfig>(s).map_err(|e| e.to_string()),
        other => serde_json::from_value::<UploaderConfig>(other.clone()).map_err(|e| e.to_string()),
    }
}

pub(super) async fn upload_image_handler(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Response {
    let max_bytes = state.config.max_upload_bytes();
    let mut file_name = "image.png".to_string();
    let mut file_bytes: Option<Vec<u8>> = None;

    while let Ok(Some(field)) = multipart.next_field().await {
        if field.name() != Some("file") {
            continue;
        }
        if let Some(name) = field.file_name() {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                file_name = trimmed.to_string();
            }
        }
        match field.bytes().await {
            Ok(data) => {
                if data.len() > max_bytes {
                    return (
                        StatusCode::PAYLOAD_TOO_LARGE,
                        Json(json!({
                            "error": format!("File exceeds maximum size of {} MB", state.config.max_upload_mb)
                        })),
                    )
                        .into_response();
                }
                file_bytes = Some(data.to_vec());
            }
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": format!("Failed to read uploaded file: {err}") })),
                )
                    .into_response();
            }
        }
        break;
    }

    let Some(bytes) = file_bytes else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Missing multipart field 'file'" })),
        )
            .into_response();
    };

    if bytes.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Uploaded file is empty" })),
        )
            .into_response();
    }

    let Some(effective_mime) = sniff_image_mime(&bytes) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Unsupported or invalid image format" })),
        )
            .into_response();
    };

    let settings = queries::get_site_settings(&state.pool)
        .await
        .unwrap_or_default();
    let uploader_cfg: UploaderConfig =
        serde_json::from_str(&settings.uploader_config).unwrap_or_default();

    match uploader::upload_image(
        &state.upload_http_client,
        &uploader_cfg,
        &file_name,
        effective_mime,
        bytes,
    )
    .await
    {
        Ok(res) => (StatusCode::OK, Json(res)).into_response(),
        Err(err) => {
            tracing::error!(error = %err, "Image upload failed");
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": format!("Upload failed: {err}") })),
            )
                .into_response()
        }
    }
}

#[derive(Debug, Deserialize, Default)]
struct TestUploaderRequest {
    uploader_config: Option<Value>,
}

pub(super) async fn test_uploader(State(state): State<AppState>, body: Bytes) -> Response {
    let existing = queries::get_site_settings(&state.pool)
        .await
        .unwrap_or_default();
    let existing_uploader: UploaderConfig =
        serde_json::from_str(&existing.uploader_config).unwrap_or_default();

    let payload: TestUploaderRequest = if body.is_empty() {
        TestUploaderRequest::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };

    let cfg = match payload.uploader_config {
        Some(val) => match parse_uploader_config_value(&val) {
            Ok(mut c) => {
                c.merge_secrets(&existing_uploader);
                c
            }
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "ok": false,
                        "status": Value::Null,
                        "message": format!("Invalid uploader_config: {err}"),
                    })),
                )
                    .into_response();
            }
        },
        None => existing_uploader,
    };

    let res = uploader::test_uploader(&state.upload_http_client, &cfg).await;
    (StatusCode::OK, Json(res)).into_response()
}
