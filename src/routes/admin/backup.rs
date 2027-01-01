use axum::Json;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::db::models::{NewPost, SiteSettings, UpdatePost};
use crate::db::queries;
use crate::typst_engine::html_post::extract_plain_text_from_html;
use crate::typst_engine::{DocMeta, TypstEngine};
use crate::uploader::UploaderConfig;

use super::posts::{
    default_kind, default_status, is_reserved_page_slug, normalize_kind, normalize_published_at,
    normalize_status, sanitize_slug,
};
use super::uploads::parse_uploader_config_value;

pub(super) async fn export_all(State(state): State<AppState>) -> Response {
    let settings = match queries::get_site_settings(&state.pool).await {
        Ok(s) => s,
        Err(err) => {
            tracing::error!(error = %err, "Failed to load site settings for export");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };
    let templates = match queries::list_all_templates(&state.pool).await {
        Ok(t) => t,
        Err(err) => {
            tracing::error!(error = %err, "Failed to load templates for export");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };
    let posts = match queries::list_all_posts_with_tags(&state.pool).await {
        Ok(p) => p,
        Err(err) => {
            tracing::error!(error = %err, "Failed to load posts for export");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
    };

    let uploader_cfg: UploaderConfig =
        serde_json::from_str(&settings.uploader_config).unwrap_or_default();
    let masked_uploader = uploader_cfg.masked();
    let now = Utc::now();

    let export_payload = json!({
        "format_version": 1,
        "exported_at": now.to_rfc3339(),
        "settings": {
            "site_title": settings.site_title,
            "site_subtitle": settings.site_subtitle,
            "site_url": settings.site_url,
            "author_name": settings.author_name,
            "pdf_allowed_image_hosts": settings.pdf_allowed_image_hosts,
            "giscus_repo": settings.giscus_repo,
            "giscus_repo_id": settings.giscus_repo_id,
            "giscus_category": settings.giscus_category,
            "giscus_category_id": settings.giscus_category_id,
            "uploader_config": masked_uploader,
        },
        "templates": templates,
        "posts": posts,
    });

    let body = match serde_json::to_vec_pretty(&export_payload) {
        Ok(b) => b,
        Err(err) => {
            tracing::error!(error = %err, "Failed to serialize export JSON");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Serialization error: {err}") })),
            )
                .into_response();
        }
    };

    let filename = format!("typress-export-{}.json", now.format("%Y%m%d"));
    let mut resp = (StatusCode::OK, body).into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    if let Ok(cd) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        resp.headers_mut().insert(CONTENT_DISPOSITION, cd);
    }
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

#[derive(Debug, Deserialize)]
struct ImportBackupWrapper {
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    import_settings: bool,
    #[serde(default)]
    import_templates: bool,
    backup: ExportBundle,
}

#[derive(Debug, Deserialize)]
struct ExportBundle {
    format_version: i64,
    #[serde(default)]
    settings: Option<ImportSettingsPayload>,
    #[serde(default)]
    templates: Vec<ImportTemplatePayload>,
    #[serde(default)]
    posts: Vec<ImportPostPayload>,
}

#[derive(Debug, Deserialize)]
struct ImportSettingsPayload {
    #[serde(default)]
    site_title: Option<String>,
    #[serde(default)]
    site_subtitle: Option<String>,
    #[serde(default)]
    site_url: Option<String>,
    #[serde(default)]
    author_name: Option<String>,
    #[serde(default)]
    pdf_allowed_image_hosts: Option<String>,
    #[serde(default)]
    uploader_config: Option<Value>,
    #[serde(default)]
    giscus_repo: Option<String>,
    #[serde(default)]
    giscus_repo_id: Option<String>,
    #[serde(default)]
    giscus_category: Option<String>,
    #[serde(default)]
    giscus_category_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ImportTemplatePayload {
    typst_code: String,
    #[serde(default)]
    custom_css: String,
    #[serde(default)]
    is_active: i64,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ImportTag {
    Name(String),
    Obj { name: String },
}

impl ImportTag {
    fn into_name(self) -> String {
        match self {
            ImportTag::Name(s) => s,
            ImportTag::Obj { name } => name,
        }
    }
}

#[derive(Debug, Deserialize)]
struct ImportPostPayload {
    title: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    source_typ: String,
    #[serde(default = "default_status")]
    status: String,
    #[serde(default = "default_kind")]
    kind: String,
    #[serde(default)]
    pinned: Value,
    #[serde(default)]
    allow_pdf: Option<Value>,
    #[serde(default)]
    allow_source: Value,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    tags: Vec<ImportTag>,
}

fn json_value_to_bool(val: &Value, default: bool) -> bool {
    match val {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64().map(|v| v != 0).unwrap_or(default),
        Value::String(s) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Value::Null => default,
        _ => default,
    }
}

pub(super) async fn import_backup(
    State(state): State<AppState>,
    Json(raw): Json<Value>,
) -> Response {
    let (mode, import_settings, import_templates, bundle): (String, bool, bool, ExportBundle) =
        if raw.get("backup").is_some() {
            match serde_json::from_value::<ImportBackupWrapper>(raw) {
                Ok(w) => {
                    let m = match w.mode.as_deref().map(str::trim) {
                        Some("overwrite") => "overwrite".to_string(),
                        Some("skip_existing") | Some("") | None => "skip_existing".to_string(),
                        Some(other) => {
                            return (
                                StatusCode::BAD_REQUEST,
                                Json(json!({ "error": format!("Invalid import mode: {other}") })),
                            )
                                .into_response();
                        }
                    };
                    (m, w.import_settings, w.import_templates, w.backup)
                }
                Err(err) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": format!("Invalid backup wrapper: {err}") })),
                    )
                        .into_response();
                }
            }
        } else {
            match serde_json::from_value::<ExportBundle>(raw) {
                Ok(b) => ("skip_existing".to_string(), false, false, b),
                Err(err) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": format!("Invalid backup JSON: {err}") })),
                    )
                        .into_response();
                }
            }
        };

    if bundle.format_version != 1 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("Unsupported backup format_version: {} (expected 1)", bundle.format_version)
            })),
        )
            .into_response();
    }

    if bundle.posts.len() > 5000 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("Too many posts in backup ({} > 5000 limit)", bundle.posts.len())
            })),
        )
            .into_response();
    }

    let mut warnings: Vec<String> = Vec::new();
    let mut template_imported = false;
    let mut settings_imported = false;
    let mut created_posts: usize = 0;
    let mut updated_posts: usize = 0;
    let mut skipped_posts: usize = 0;

    if import_templates && !bundle.templates.is_empty() {
        let candidate = bundle
            .templates
            .iter()
            .rev()
            .find(|t| t.is_active != 0)
            .or_else(|| bundle.templates.last());
        if let Some(tpl) = candidate {
            if let Err(diags) = state.engine.validate_template(&tpl.typst_code).await {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "ok": false,
                        "error": "Imported template failed trial compilation",
                        "diagnostics": diags,
                    })),
                )
                    .into_response();
            }
            if let Err(err) = queries::create_template_version(
                &state.pool,
                &tpl.typst_code,
                &tpl.custom_css,
                "Imported from backup",
            )
            .await
            {
                tracing::error!(error = %err, "Failed to save imported template");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Database error: {err}") })),
                )
                    .into_response();
            }
            template_imported = true;
        }
    }

    if import_settings && let Some(incoming_settings) = bundle.settings {
        let existing = match queries::get_site_settings(&state.pool).await {
            Ok(s) => s,
            Err(err) => {
                tracing::error!(error = %err, "Failed to load existing settings during import");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Database error: {err}") })),
                )
                    .into_response();
            }
        };
        let existing_uploader: UploaderConfig =
            serde_json::from_str(&existing.uploader_config).unwrap_or_default();

        let uploader_json = if let Some(val) = incoming_settings.uploader_config {
            match parse_uploader_config_value(&val) {
                Ok(mut cfg) => {
                    cfg.merge_secrets(&existing_uploader);
                    match serde_json::to_string(&cfg) {
                        Ok(s) => s,
                        Err(err) => {
                            tracing::error!(error = %err, "Failed to serialize imported uploader_config");
                            return (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                Json(json!({ "error": format!("Serialization error: {err}") })),
                            )
                                .into_response();
                        }
                    }
                }
                Err(err) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(
                            json!({ "error": format!("Invalid imported uploader_config: {err}") }),
                        ),
                    )
                        .into_response();
                }
            }
        } else {
            existing.uploader_config.clone()
        };

        let updated_settings = SiteSettings {
            site_title: incoming_settings
                .site_title
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| existing.site_title.clone()),
            site_subtitle: incoming_settings
                .site_subtitle
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| existing.site_subtitle.clone()),
            site_url: incoming_settings
                .site_url
                .map(|s| s.trim().trim_end_matches('/').to_string())
                .unwrap_or_else(|| existing.site_url.clone()),
            author_name: incoming_settings
                .author_name
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| existing.author_name.clone()),
            pdf_allowed_image_hosts: incoming_settings
                .pdf_allowed_image_hosts
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| existing.pdf_allowed_image_hosts.clone()),
            uploader_config: uploader_json,
            giscus_repo: incoming_settings
                .giscus_repo
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| existing.giscus_repo.clone()),
            giscus_repo_id: incoming_settings
                .giscus_repo_id
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| existing.giscus_repo_id.clone()),
            giscus_category: incoming_settings
                .giscus_category
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| existing.giscus_category.clone()),
            giscus_category_id: incoming_settings
                .giscus_category_id
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| existing.giscus_category_id.clone()),
        };

        if let Err(err) = queries::save_site_settings(&state.pool, &updated_settings).await {
            tracing::error!(error = %err, "Failed to save imported site settings");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Database error: {err}") })),
            )
                .into_response();
        }
        settings_imported = true;
    }

    let active_tpl = match queries::get_active_template(&state.pool).await {
        Ok(Some(t)) => t,
        Ok(None) => {
            tracing::error!("Active template not found during backup import");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Active template not found" })),
            )
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to load active template during backup import");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Active template not found" })),
            )
                .into_response();
        }
    };
    let settings = queries::get_site_settings(&state.pool)
        .await
        .unwrap_or_default();
    let now_date = Utc::now().format("%Y-%m-%d").to_string();

    for p in bundle.posts {
        let title = p.title.trim().to_string();
        if title.is_empty() {
            warnings.push("跳过一篇标题为空的文章记录".to_string());
            skipped_posts += 1;
            continue;
        }
        let slug = sanitize_slug(&p.slug, &title);
        let kind = normalize_kind(&p.kind).to_string();
        if kind == "page" && (is_reserved_page_slug(&slug) || is_reserved_page_slug(&p.slug)) {
            warnings.push(format!(
                "独立页面《{title}》使用了保留 slug「{slug}」，已跳过"
            ));
            skipped_posts += 1;
            continue;
        }

        let existing = match queries::get_post_by_slug(&state.pool, &slug).await {
            Ok(e) => e,
            Err(err) => {
                tracing::error!(error = %err, slug = %slug, "Failed to check existing post during import");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Database error: {err}") })),
                )
                    .into_response();
            }
        };

        if existing.is_some() && mode == "skip_existing" {
            skipped_posts += 1;
            continue;
        }

        let mut status = normalize_status(&p.status).to_string();
        let published_at = match normalize_published_at(p.published_at) {
            Ok(v) => v,
            Err(_) => {
                warnings.push(format!(
                    "《{title}》({slug}) 的发布时间格式无效，已忽略该时间字段"
                ));
                None
            }
        };
        let pinned = json_value_to_bool(&p.pinned, false);
        let allow_pdf = p
            .allow_pdf
            .as_ref()
            .map(|v| json_value_to_bool(v, true))
            .unwrap_or(true);
        let allow_source = json_value_to_bool(&p.allow_source, false);
        let tags: Vec<String> = p
            .tags
            .into_iter()
            .map(ImportTag::into_name)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let pub_date = published_at
            .as_deref()
            .map(crate::routes::public::format_date_display)
            .unwrap_or_else(|| now_date.clone());
        let meta = DocMeta {
            title: title.clone(),
            summary: p.summary.clone(),
            author: settings.author_name.clone(),
            published_at: pub_date,
            updated_at: now_date.clone(),
            slug: slug.clone(),
            tags: tags.clone(),
        };

        let compiled = state
            .engine
            .compile_html_with_meta(&p.source_typ, &active_tpl.typst_code, &meta)
            .await;
        if !compiled.ok && status == "published" {
            status = "draft".to_string();
            warnings.push(format!(
                "《{title}》({slug}) 编译失败，已自动降级保存为草稿"
            ));
        }

        let toc_json = serde_json::to_string(&compiled.toc).unwrap_or_else(|_| "[]".to_string());
        let plain_text = extract_plain_text_from_html(&compiled.html);
        let content_hash = TypstEngine::compute_content_hash(&p.source_typ, active_tpl.version);

        if let Some(ex) = existing {
            let input = UpdatePost {
                slug: slug.clone(),
                title,
                summary: p.summary,
                source_typ: p.source_typ,
                rendered_html: compiled.html,
                toc_json,
                status,
                kind,
                pinned,
                allow_pdf,
                allow_source,
                plain_text,
                template_version: active_tpl.version,
                content_hash,
                published_at,
                tags,
            };
            if let Err(err) = queries::update_post(&state.pool, ex.post.id, &input).await {
                tracing::error!(error = %err, slug = %slug, "Failed to overwrite post during import");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Database error: {err}") })),
                )
                    .into_response();
            }
            updated_posts += 1;
        } else {
            let input = NewPost {
                slug: slug.clone(),
                title,
                summary: p.summary,
                source_typ: p.source_typ,
                rendered_html: compiled.html,
                toc_json,
                status,
                kind,
                pinned,
                allow_pdf,
                allow_source,
                plain_text,
                template_version: active_tpl.version,
                content_hash,
                published_at,
                tags,
            };
            if let Err(err) = queries::create_post(&state.pool, &input).await {
                tracing::error!(error = %err, slug = %slug, "Failed to create post during import");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Database error: {err}") })),
                )
                    .into_response();
            }
            created_posts += 1;
        }
    }

    state.invalidate_site_cache();
    state.engine.invalidate_all_pdf_cache();

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "created_posts": created_posts,
            "updated_posts": updated_posts,
            "skipped_posts": skipped_posts,
            "template_imported": template_imported,
            "settings_imported": settings_imported,
            "warnings": warnings,
        })),
    )
        .into_response()
}
