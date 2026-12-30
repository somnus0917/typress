pub mod auth;
pub mod config;
pub mod db;
pub mod routes;
pub mod typst_engine;
pub mod uploader;

use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use axum::extract::Request;
use axum::http::header::{REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS};
use axum::http::HeaderValue;
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::Router;
use chrono::Utc;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tower_http::compression::CompressionLayer;
use tower_http::trace::TraceLayer;

use crate::config::Config;
use crate::db::models::{NavPage, NewPost, SiteSettings};
use crate::db::queries;
use crate::typst_engine::{DocMeta, TypstEngine};
use crate::uploader::UploaderConfig;

pub const DEFAULT_GLOBAL_TEMPLATE: &str = include_str!("../templates/default_global.typ");
pub const DEFAULT_CUSTOM_CSS: &str = include_str!("../templates/default_custom.css");

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RecompileFailure {
    pub post_id: i64,
    pub slug: String,
    pub title: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RecompileStatus {
    pub running: bool,
    pub total: usize,
    pub done: usize,
    pub failed: Vec<RecompileFailure>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SiteChromeCache {
    pub settings: SiteSettings,
    pub custom_css: String,
    pub template_version: i64,
    pub nav_pages: Vec<NavPage>,
}

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub config: Arc<Config>,
    pub engine: TypstEngine,
    pub upload_http_client: reqwest::Client,
    pub admin_password_hash: Arc<RwLock<String>>,
    pub recompile_status: Arc<RwLock<RecompileStatus>>,
    pub site_cache: Arc<RwLock<Option<SiteChromeCache>>>,
    pub login_limiter: Arc<Mutex<auth::LoginRateLimiter>>,
    pub recompile_generation: Arc<AtomicU64>,
    pub asset_version: Arc<String>,
}

impl AppState {
    pub fn invalidate_site_cache(&self) {
        *self.site_cache.write() = None;
    }
}

async fn security_headers(req: Request, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers
        .entry(X_CONTENT_TYPE_OPTIONS)
        .or_insert(HeaderValue::from_static("nosniff"));
    headers
        .entry(REFERRER_POLICY)
        .or_insert(HeaderValue::from_static("strict-origin-when-cross-origin"));
    headers
        .entry(X_FRAME_OPTIONS)
        .or_insert(HeaderValue::from_static("SAMEORIGIN"));
    resp
}

pub fn build_app(state: AppState) -> Router {
    Router::new()
        .merge(routes::public::router())
        .merge(routes::auth::router())
        .merge(routes::admin::router(state.clone()))
        .merge(routes::static_assets::router())
        .fallback(routes::public::not_found_handler)
        .layer(middleware::from_fn(security_headers))
        .layer(CompressionLayer::new())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

pub async fn bootstrap(config: &Config) -> anyhow::Result<AppState> {
    config.ensure_dirs()?;

    let pool = db::init_pool(&config.db_path()).await?;
    let _ = queries::purge_expired_sessions(&pool).await;
    let _ = queries::purge_expired_preview_tokens(&pool).await;
    let admin_password_hash = auth::resolve_admin_password_hash(&pool, config).await?;

    let engine = TypstEngine::new(
        config.pdf_cache_dir(),
        config.img_cache_dir(),
        config.packages_dir(),
        config.max_concurrent_compiles,
    )?;

    let upload_http_client = reqwest::Client::builder()
        .timeout(Duration::from_secs(45))
        .redirect(reqwest::redirect::Policy::limited(5))
        .user_agent("TyPress/0.1")
        .build()
        .context("failed to build upload HTTP client")?;

    // Idempotent seed: default template
    let active_tpl =
        queries::ensure_default_template(&pool, DEFAULT_GLOBAL_TEMPLATE, DEFAULT_CUSTOM_CSS)
            .await?;

    // Idempotent seed: default site settings + uploader config
    let default_uploader = UploaderConfig::default_with_env(
        &config.cf_imgbed_base_url,
        config.cf_imgbed_auth_code.as_deref(),
        config.cf_imgbed_api_token.as_deref(),
    );
    let uploader_json = serde_json::to_string(&default_uploader)?;
    let default_host = url::Url::parse(&config.cf_imgbed_base_url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_string()))
        .unwrap_or_else(|| "img.saulchen.com".to_string());

    let default_settings = SiteSettings {
        pdf_allowed_image_hosts: default_host,
        uploader_config: uploader_json,
        ..SiteSettings::default()
    };
    queries::ensure_default_settings(&pool, &default_settings).await?;

    // Idempotent seed: welcome sample post if database has no posts yet
    if queries::count_posts(&pool).await? == 0 {
        let settings = queries::get_site_settings(&pool)
            .await
            .unwrap_or(default_settings);
        let source_typ = sample_welcome_post_source();
        let now_dt = Utc::now();
        let now = now_dt.to_rfc3339();
        let now_date = now_dt.format("%Y-%m-%d").to_string();
        let welcome_slug = "welcome-to-typress".to_string();
        let welcome_title = "Welcome to TyPress".to_string();
        let welcome_summary = "A quick tour of TyPress: native Typst HTML + MathML on the web, cached PDF exports, callouts, code blocks, and responsive images."
            .to_string();
        let welcome_tags = vec!["welcome".to_string(), "typst".to_string()];
        let meta = DocMeta {
            title: welcome_title.clone(),
            summary: welcome_summary.clone(),
            author: settings.author_name.clone(),
            published_at: now_date.clone(),
            updated_at: now_date,
            slug: welcome_slug.clone(),
            tags: welcome_tags.clone(),
        };
        let compiled = engine
            .compile_html_with_meta(source_typ, &active_tpl.typst_code, &meta)
            .await;
        if !compiled.ok {
            tracing::warn!(
                diagnostics = ?compiled.diagnostics,
                "Welcome sample post compiled with diagnostics"
            );
        }
        let toc_json = serde_json::to_string(&compiled.toc).unwrap_or_else(|_| "[]".to_string());
        let plain_text = typst_engine::html_post::extract_plain_text_from_html(&compiled.html);
        let content_hash = TypstEngine::compute_content_hash(source_typ, active_tpl.version);

        let welcome = NewPost {
            slug: welcome_slug,
            title: welcome_title,
            summary: welcome_summary,
            source_typ: source_typ.to_string(),
            rendered_html: compiled.html,
            toc_json,
            status: "published".to_string(),
            kind: "post".to_string(),
            pinned: false,
            allow_pdf: true,
            allow_source: true,
            plain_text,
            template_version: active_tpl.version,
            content_hash,
            published_at: Some(now),
            tags: welcome_tags,
        };
        queries::create_post(&pool, &welcome).await?;
    }

    let _ = queries::backfill_search_index(
        &pool,
        typst_engine::html_post::extract_plain_text_from_html,
    )
    .await;

    let asset_version = Arc::new(routes::static_assets::assets_fingerprint());

    Ok(AppState {
        pool,
        config: Arc::new(config.clone()),
        engine,
        upload_http_client,
        admin_password_hash: Arc::new(RwLock::new(admin_password_hash)),
        recompile_status: Arc::new(RwLock::new(RecompileStatus::default())),
        site_cache: Arc::new(RwLock::new(None)),
        login_limiter: Arc::new(Mutex::new(auth::LoginRateLimiter::new())),
        recompile_generation: Arc::new(AtomicU64::new(0)),
        asset_version,
    })
}

fn sample_welcome_post_source() -> &'static str {
    r#"= Welcome to TyPress

*TyPress* is a self-hosted publishing engine powered by Rust and embedded Typst. Every article compiles from a single `.typ` source into semantic HTML (with native MathML) for the web and a print-ready PDF for download.

== Mathematics with Native MathML

Inline expressions like $E = m c^2$ render directly via MathML—no client-side JavaScript required. Display equations work just as cleanly:

$ integral_0^infinity e^(-x^2) dif x = sqrt(pi) / 2 $

== Code Blocks

```rust
fn main() {
    println!("Hello from TyPress!");
}
```

== Callouts & Components

#callout(title: "Single Source of Truth", kind: "note")[
  Edit your global template in `/admin` to restyle both the HTML output and the exported PDF.
]

== External Images

Images are referenced via HTTPS URLs rather than embedded as base64 in HTML:

#pic("https://img.saulchen.com/placeholder.png", alt: "TyPress sample image", caption: "Sample #pic directive (replace with your uploaded image URL).")

== What to Try Next

- Sign in at `/admin` to create, preview, and publish posts.
- Upload images directly from the editor with drag-and-drop or paste.
- Append `/pdf` to this post URL to inspect the cached PDF export.
"#
}
