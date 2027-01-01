pub mod html_post;
pub mod remote_images;
pub mod worker;
pub mod world;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use typst::diag::{Severity, SourceDiagnostic};
use typst::utils::LazyHash;
use typst::{Feature, Library, LibraryExt, World, WorldExt};
use typst_html::{HtmlDocument, HtmlOptions};
use typst_kit::fonts::FontStore;
use typst_pdf::PdfOptions;

pub use self::html_post::TocItem;
use self::world::{BlogWorld, MAIN_HEADER_LINES, display_file_name};

/// A single compiler diagnostic (error or warning) with editor-aligned file/line/column info.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiagnosticItem {
    pub severity: String,
    pub file: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub message: String,
    pub hints: Vec<String>,
}

/// Article metadata mounted at `/_meta.json` and passed to `typress_doc(meta, doc)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocMeta {
    pub title: String,
    pub summary: String,
    pub author: String,
    pub published_at: String,
    pub updated_at: String,
    pub slug: String,
    pub tags: Vec<String>,
}

/// Output of an HTML compilation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HtmlCompileOutput {
    pub ok: bool,
    pub html: String,
    pub toc: Vec<TocItem>,
    pub diagnostics: Vec<DiagnosticItem>,
}

/// Output of a PDF compilation.
#[derive(Debug, Clone)]
pub struct PdfCompileOutput {
    pub ok: bool,
    pub pdf: Vec<u8>,
    pub diagnostics: Vec<DiagnosticItem>,
}

/// Maximum total size of the on-disk PDF cache before LRU eviction (200 MiB).
pub const PDF_CACHE_MAX_BYTES: u64 = 200 * 1024 * 1024;

/// Target total size after PDF cache LRU eviction (100 MiB).
pub const PDF_CACHE_TARGET_BYTES: u64 = 100 * 1024 * 1024;

/// Default compile execution timeout when using `TypstEngine::new`.
pub const DEFAULT_COMPILE_TIMEOUT: Duration = Duration::from_secs(15);

/// Default per-worker compile memory cap (MiB) when using `TypstEngine::new`.
pub const DEFAULT_COMPILE_MEMORY_LIMIT_MB: usize = 384;

#[derive(Clone)]
enum ExecutionMode {
    Worker(Arc<worker::WorkerPool>),
    InProcess {
        font_store: Arc<FontStore>,
        library: Arc<LazyHash<Library>>,
        compile_timeout: Duration,
    },
}

/// Embedded Typst 0.15.1 compilation engine shared across HTTP handlers.
#[derive(Clone)]
pub struct TypstEngine {
    execution: ExecutionMode,
    compile_semaphore: Arc<Semaphore>,
    pdf_cache_dir: PathBuf,
    img_cache_dir: PathBuf,
    packages_dir: PathBuf,
    pdf_inflight: Arc<parking_lot::Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>>,
}

/// Maximum wait time to acquire a Typst compilation worker permit before failing gracefully.
const COMPILE_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(30);

impl TypstEngine {
    /// Initialize the embedded Typst engine with default in-process execution limits.
    pub fn new(
        pdf_cache_dir: PathBuf,
        img_cache_dir: PathBuf,
        packages_dir: PathBuf,
        max_concurrent_compiles: usize,
    ) -> anyhow::Result<Self> {
        Self::new_with_options(
            pdf_cache_dir,
            img_cache_dir,
            packages_dir,
            max_concurrent_compiles,
            DEFAULT_COMPILE_TIMEOUT,
            DEFAULT_COMPILE_MEMORY_LIMIT_MB,
            None,
        )
    }

    /// Initialize the Typst engine with explicit compile timeout, memory limit, and optional
    /// subprocess worker executable. When `worker_exe` is `Some`, Typst runs exclusively inside
    /// isolated `--compile-worker` child processes so fonts/memory stay out of the HTTP server.
    pub fn new_with_options(
        pdf_cache_dir: PathBuf,
        img_cache_dir: PathBuf,
        packages_dir: PathBuf,
        max_concurrent_compiles: usize,
        compile_timeout: Duration,
        compile_memory_limit_mb: usize,
        worker_exe: Option<PathBuf>,
    ) -> anyhow::Result<Self> {
        fs::create_dir_all(&pdf_cache_dir).with_context(|| {
            format!("failed to create pdf cache dir {}", pdf_cache_dir.display())
        })?;
        fs::create_dir_all(&img_cache_dir).with_context(|| {
            format!("failed to create img cache dir {}", img_cache_dir.display())
        })?;
        fs::create_dir_all(&packages_dir)
            .with_context(|| format!("failed to create packages dir {}", packages_dir.display()))?;

        let max_concurrent = max_concurrent_compiles.max(1);
        let compile_timeout = compile_timeout.max(Duration::from_secs(1));

        let execution = match worker_exe {
            Some(exe) => ExecutionMode::Worker(Arc::new(worker::WorkerPool::new(
                exe,
                compile_timeout,
                compile_memory_limit_mb,
                max_concurrent,
            ))),
            None => {
                let mut store = FontStore::new();
                store.extend(typst_kit::fonts::embedded());
                store.extend(typst_kit::fonts::system());

                let library = Library::builder()
                    .with_features([Feature::Html].into_iter().collect())
                    .build();

                ExecutionMode::InProcess {
                    font_store: Arc::new(store),
                    library: Arc::new(LazyHash::new(library)),
                    compile_timeout,
                }
            }
        };

        Ok(Self {
            execution,
            compile_semaphore: Arc::new(Semaphore::new(max_concurrent)),
            pdf_cache_dir,
            img_cache_dir,
            packages_dir,
            pdf_inflight: Arc::new(parking_lot::Mutex::new(HashMap::new())),
        })
    }

    /// Compute the deterministic content hash used for PDF cache keys and HTTP ETags.
    pub fn compute_content_hash(source_typ: &str, template_version: i64) -> String {
        let mut hasher = Sha256::new();
        hasher.update(source_typ.as_bytes());
        hasher.update(b"\n---tpl---\n");
        hasher.update(template_version.to_string().as_bytes());
        hex::encode(hasher.finalize())
    }

    /// Compute the deterministic cache hash for a compiled PDF including article metadata.
    ///
    /// Updating title, summary, author, dates, slug, or tags changes this hash so stale
    /// cached PDFs are invalidated cleanly.
    pub fn compute_pdf_cache_hash(
        source_typ: &str,
        template_version: i64,
        meta: &DocMeta,
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(source_typ.as_bytes());
        hasher.update(b"\n---tpl---\n");
        hasher.update(template_version.to_string().as_bytes());
        hasher.update(b"\n---meta---\n");
        hasher.update(serialize_doc_meta(meta).as_bytes());
        hex::encode(hasher.finalize())
    }

    /// Compile Typst source + global template into post-processed HTML fragment + TOC.
    /// Never performs network access; `#pic(...)` renders directly as native `<img>`.
    pub async fn compile_html(&self, source_typ: &str, template_code: &str) -> HtmlCompileOutput {
        self.compile_html_with_meta(source_typ, template_code, &DocMeta::default())
            .await
    }

    /// Compile Typst source + global template + article metadata into HTML fragment + TOC.
    /// Never performs network access; `#pic(...)` renders directly as native `<img>`.
    pub async fn compile_html_with_meta(
        &self,
        source_typ: &str,
        template_code: &str,
        meta: &DocMeta,
    ) -> HtmlCompileOutput {
        let _permit =
            match tokio::time::timeout(COMPILE_ACQUIRE_TIMEOUT, self.compile_semaphore.acquire())
                .await
            {
                Ok(Ok(p)) => p,
                Ok(Err(_)) => {
                    return HtmlCompileOutput {
                        ok: false,
                        html: String::new(),
                        toc: Vec::new(),
                        diagnostics: vec![internal_error_diag("compile semaphore closed")],
                    };
                }
                Err(_) => {
                    return HtmlCompileOutput {
                        ok: false,
                        html: String::new(),
                        toc: Vec::new(),
                        diagnostics: vec![internal_error_diag(
                            "compile queue timed out waiting for available worker",
                        )],
                    };
                }
            };

        let packages_dir = Some(self.packages_dir.clone());
        let source_owned = source_typ.to_owned();
        let template_owned = template_code.to_owned();
        let meta_json = serialize_doc_meta(meta);

        match &self.execution {
            ExecutionMode::Worker(pool) => {
                pool.compile_html(&source_owned, &template_owned, meta_json, packages_dir)
                    .await
            }
            ExecutionMode::InProcess {
                font_store,
                library,
                compile_timeout,
            } => {
                let library = Arc::clone(library);
                let font_store = Arc::clone(font_store);
                let timeout = *compile_timeout;
                let deadline = Instant::now() + timeout;
                let handle = tokio::task::spawn_blocking(move || {
                    compile_html_blocking(
                        library,
                        font_store,
                        &source_owned,
                        &template_owned,
                        meta_json,
                        packages_dir,
                        Some(deadline),
                    )
                });
                match tokio::time::timeout(timeout, handle).await {
                    Ok(Ok(out)) => out,
                    Ok(Err(err)) => HtmlCompileOutput {
                        ok: false,
                        html: String::new(),
                        toc: Vec::new(),
                        diagnostics: vec![internal_error_diag(&format!(
                            "compilation task panicked: {err}"
                        ))],
                    },
                    Err(_) => HtmlCompileOutput {
                        ok: false,
                        html: String::new(),
                        toc: Vec::new(),
                        diagnostics: vec![internal_error_diag(&format!(
                            "compilation timed out after {}s",
                            timeout.as_secs()
                        ))],
                    },
                }
            }
        }
    }

    /// Compile Typst source + global template into a PDF document.
    ///
    /// Fetches allowed `https://` `#pic(...)` images with strict SSRF checks and disk caching;
    /// any blocked or unreachable image degrades gracefully to the template placeholder box.
    pub async fn compile_pdf(
        &self,
        source_typ: &str,
        template_code: &str,
        allowed_hosts: &[String],
    ) -> PdfCompileOutput {
        self.compile_pdf_with_meta(
            source_typ,
            template_code,
            allowed_hosts,
            &DocMeta::default(),
        )
        .await
    }

    /// Compile Typst source + global template + article metadata into a PDF document.
    ///
    /// Fetches allowed `https://` `#pic(...)` images with strict SSRF checks and disk caching;
    /// any blocked or unreachable image degrades gracefully to the template placeholder box.
    pub async fn compile_pdf_with_meta(
        &self,
        source_typ: &str,
        template_code: &str,
        allowed_hosts: &[String],
        meta: &DocMeta,
    ) -> PdfCompileOutput {
        let fetched =
            remote_images::fetch_remote_images(source_typ, allowed_hosts, &self.img_cache_dir)
                .await;

        let _permit =
            match tokio::time::timeout(COMPILE_ACQUIRE_TIMEOUT, self.compile_semaphore.acquire())
                .await
            {
                Ok(Ok(p)) => p,
                Ok(Err(_)) => {
                    return PdfCompileOutput {
                        ok: false,
                        pdf: Vec::new(),
                        diagnostics: vec![internal_error_diag("compile semaphore closed")],
                    };
                }
                Err(_) => {
                    return PdfCompileOutput {
                        ok: false,
                        pdf: Vec::new(),
                        diagnostics: vec![internal_error_diag(
                            "compile queue timed out waiting for available worker",
                        )],
                    };
                }
            };

        let packages_dir = Some(self.packages_dir.clone());
        let source_owned = source_typ.to_owned();
        let template_owned = template_code.to_owned();
        let meta_json = serialize_doc_meta(meta);

        match &self.execution {
            ExecutionMode::Worker(pool) => {
                pool.compile_pdf(
                    &source_owned,
                    &template_owned,
                    meta_json,
                    fetched.manifest_json,
                    fetched.files,
                    packages_dir,
                )
                .await
            }
            ExecutionMode::InProcess {
                font_store,
                library,
                compile_timeout,
            } => {
                let library = Arc::clone(library);
                let font_store = Arc::clone(font_store);
                let timeout = *compile_timeout;
                let deadline = Instant::now() + timeout;
                let handle = tokio::task::spawn_blocking(move || {
                    compile_pdf_blocking(
                        library,
                        font_store,
                        &source_owned,
                        &template_owned,
                        meta_json,
                        fetched.manifest_json,
                        fetched.files,
                        packages_dir,
                        Some(deadline),
                    )
                });
                match tokio::time::timeout(timeout, handle).await {
                    Ok(Ok(out)) => out,
                    Ok(Err(err)) => PdfCompileOutput {
                        ok: false,
                        pdf: Vec::new(),
                        diagnostics: vec![internal_error_diag(&format!(
                            "PDF compilation task panicked: {err}"
                        ))],
                    },
                    Err(_) => PdfCompileOutput {
                        ok: false,
                        pdf: Vec::new(),
                        diagnostics: vec![internal_error_diag(&format!(
                            "compilation timed out after {}s",
                            timeout.as_secs()
                        ))],
                    },
                }
            }
        }
    }

    fn acquire_pdf_inflight_lock(&self, cache_key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.pdf_inflight.lock();
        if map.len() > 64 {
            map.retain(|_, weak| weak.strong_count() > 0);
        }
        if let Some(existing) = map.get(cache_key).and_then(Weak::upgrade) {
            return existing;
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        map.insert(cache_key.to_string(), Arc::downgrade(&lock));
        lock
    }

    /// Return cached PDF bytes for `(slug, content_hash)` if present, otherwise compile
    /// (coalescing concurrent cold-cache requests for the same key via singleflight),
    /// atomically write to `pdf_cache_dir/{slug}-{content_hash}.pdf`, and return the PDF bytes.
    pub async fn get_or_compile_cached_pdf(
        &self,
        slug: &str,
        content_hash: &str,
        source_typ: &str,
        template_code: &str,
        allowed_hosts: &[String],
    ) -> anyhow::Result<Vec<u8>> {
        self.get_or_compile_cached_pdf_with_meta(
            slug,
            content_hash,
            source_typ,
            template_code,
            allowed_hosts,
            &DocMeta::default(),
        )
        .await
    }

    /// Return cached PDF bytes for `(slug, cache_hash)` if present, otherwise compile with
    /// article metadata (coalescing concurrent cold-cache requests via singleflight),
    /// atomically write to `pdf_cache_dir/{slug}-{cache_hash}.pdf`, and return the PDF bytes.
    pub async fn get_or_compile_cached_pdf_with_meta(
        &self,
        slug: &str,
        cache_hash: &str,
        source_typ: &str,
        template_code: &str,
        allowed_hosts: &[String],
        meta: &DocMeta,
    ) -> anyhow::Result<Vec<u8>> {
        let safe_slug = sanitize_cache_token(slug);
        let safe_hash = sanitize_cache_token(cache_hash);
        let cache_key = format!("{safe_slug}-{safe_hash}");
        let cache_path = self.pdf_cache_dir.join(format!("{cache_key}.pdf"));

        if let Some(bytes) = read_cached_pdf(&cache_path).await {
            return Ok(bytes);
        }

        let key_lock = self.acquire_pdf_inflight_lock(&cache_key);
        let _guard = key_lock.lock().await;

        // Re-check disk cache after acquiring the per-key lock in case the leader just finished.
        if let Some(bytes) = read_cached_pdf(&cache_path).await {
            return Ok(bytes);
        }

        let out = self
            .compile_pdf_with_meta(source_typ, template_code, allowed_hosts, meta)
            .await;

        if !out.ok {
            let summary = out
                .diagnostics
                .iter()
                .filter(|d| d.severity == "error")
                .map(|d| match d.line {
                    Some(l) => format!("{}:{}: {}", d.file, l, d.message),
                    None => format!("{}: {}", d.file, d.message),
                })
                .collect::<Vec<_>>()
                .join("; ");
            anyhow::bail!("PDF compilation failed: {summary}");
        }

        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_path = self
            .pdf_cache_dir
            .join(format!("{cache_key}.pdf.tmp.{nanos}"));

        if let Err(err) = tokio::fs::write(&tmp_path, &out.pdf).await {
            tracing::warn!(error = %err, "failed to write temp PDF cache file");
        } else if let Err(err) = tokio::fs::rename(&tmp_path, &cache_path).await {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            if !cache_path.exists() {
                tracing::warn!(error = %err, "failed to rename temp PDF cache file");
            }
        } else {
            let pdf_dir = self.pdf_cache_dir.clone();
            let _ = tokio::task::spawn_blocking(move || {
                remote_images::evict_cache_if_needed(
                    &pdf_dir,
                    PDF_CACHE_MAX_BYTES,
                    PDF_CACHE_TARGET_BYTES,
                );
            })
            .await;
        }

        Ok(out.pdf)
    }

    /// Delete all cached PDF files (e.g. after template update or global author metadata change).
    pub fn invalidate_all_pdf_cache(&self) {
        let Ok(entries) = fs::read_dir(&self.pdf_cache_dir) else {
            return;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if name.ends_with(".pdf")
                && !name.contains(".tmp.")
                && let Err(err) = fs::remove_file(&path)
            {
                tracing::warn!(
                    error = %err,
                    path = %path.display(),
                    "failed to remove stale PDF cache file"
                );
            }
        }
    }

    /// Delete all cached PDF files belonging to `slug` (e.g. after edit, delete, or slug rename).
    pub fn invalidate_pdf_cache_for_slug(&self, slug: &str) {
        let safe_slug = sanitize_cache_token(slug);
        if safe_slug.is_empty() {
            return;
        }
        let prefix = format!("{safe_slug}-");

        let Ok(entries) = fs::read_dir(&self.pdf_cache_dir) else {
            return;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if let Some(rest) = name.strip_prefix(&prefix)
                && let Some(hash_part) = rest.strip_suffix(".pdf")
                // Ensure we only remove `{slug}-{sha256}.pdf` and not `{slug}-other-{sha256}.pdf`.
                && hash_part.len() == 64
                && hash_part.bytes().all(|b| b.is_ascii_hexdigit())
                && let Err(err) = fs::remove_file(&path)
            {
                tracing::warn!(
                    error = %err,
                    path = %path.display(),
                    "failed to remove stale PDF cache file"
                );
            }
        }
    }

    /// Trial-compile a candidate global template against a probe post in both HTML and PDF modes.
    ///
    /// Returns `Ok(warnings)` if both targets succeed, or `Err(diagnostics)` if either target fails.
    pub async fn validate_template(
        &self,
        template_code: &str,
    ) -> Result<Vec<DiagnosticItem>, Vec<DiagnosticItem>> {
        // Keep `#include "/template.typ"` so legacy templates without `typress_doc`
        // (which define top-level `#set`/`#show` rules) are still validated in both targets.
        // Templates exporting `typress_doc` with only top-level `#let` bindings produce empty
        // content from `#include` while `MAIN_HEADER` invokes `typress_doc(json("/_meta.json"), doc)`.
        const PROBE_POST: &str = "#include \"/template.typ\"\n\n\
            = Template Check\n\n\
            Hello $E = m c^2$.\n\n\
            #callout(kind: \"note\")[Check]\n\n\
            #pic(\"https://blocked.invalid/check.png\", alt: \"Check\")\n";

        let probe_meta = DocMeta {
            title: "Template Validation".to_string(),
            summary: "Validating HTML and PDF targets.".to_string(),
            author: "TyPress".to_string(),
            published_at: "2026-01-01".to_string(),
            updated_at: "2026-01-01".to_string(),
            slug: "template-check".to_string(),
            tags: vec!["typst".to_string(), "preview".to_string()],
        };

        let html_out = self
            .compile_html_with_meta(PROBE_POST, template_code, &probe_meta)
            .await;
        if !html_out.ok {
            return Err(html_out.diagnostics);
        }

        let pdf_out = self
            .compile_pdf_with_meta(PROBE_POST, template_code, &[], &probe_meta)
            .await;
        if !pdf_out.ok {
            let mut diags = pdf_out.diagnostics;
            for w in html_out.diagnostics {
                if !diags.contains(&w) {
                    diags.push(w);
                }
            }
            return Err(diags);
        }

        let mut warnings = html_out.diagnostics;
        for w in pdf_out.diagnostics {
            if !warnings.contains(&w) {
                warnings.push(w);
            }
        }
        Ok(warnings)
    }
}

fn serialize_doc_meta(meta: &DocMeta) -> String {
    serde_json::to_string(meta).unwrap_or_else(|_| "{}".to_string())
}

async fn read_cached_pdf(cache_path: &Path) -> Option<Vec<u8>> {
    let bytes = tokio::fs::read(cache_path).await.ok()?;
    if bytes.starts_with(b"%PDF-") {
        let touch_path = cache_path.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || {
            remote_images::touch_file_mtime(&touch_path);
        })
        .await;
        Some(bytes)
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_html_blocking(
    library: Arc<LazyHash<Library>>,
    font_store: Arc<FontStore>,
    source_typ: &str,
    template_code: &str,
    meta_json: String,
    packages_dir: Option<PathBuf>,
    deadline: Option<Instant>,
) -> HtmlCompileOutput {
    let mut world = BlogWorld::new(
        library,
        font_store,
        source_typ,
        template_code,
        meta_json,
        "{}".to_string(),
        HashMap::new(),
        packages_dir,
    );
    if let Some(d) = deadline {
        world = world.with_deadline(d);
    }

    let warned = typst::compile::<HtmlDocument>(&world);
    let mut diagnostics = convert_diagnostics(&world, &warned.warnings, true);

    match warned.output {
        Ok(doc) => match typst_html::html(&doc, &HtmlOptions::default()) {
            Ok(raw_html) => {
                let (html, toc) = html_post::process_html(&raw_html);
                HtmlCompileOutput {
                    ok: true,
                    html,
                    toc,
                    diagnostics,
                }
            }
            Err(errs) => {
                diagnostics.extend(convert_diagnostics(&world, &errs, true));
                HtmlCompileOutput {
                    ok: false,
                    html: String::new(),
                    toc: Vec::new(),
                    diagnostics,
                }
            }
        },
        Err(errs) => {
            diagnostics.extend(convert_diagnostics(&world, &errs, true));
            HtmlCompileOutput {
                ok: false,
                html: String::new(),
                toc: Vec::new(),
                diagnostics,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_pdf_blocking(
    library: Arc<LazyHash<Library>>,
    font_store: Arc<FontStore>,
    source_typ: &str,
    template_code: &str,
    meta_json: String,
    manifest_json: String,
    remote_files: HashMap<String, typst::foundations::Bytes>,
    packages_dir: Option<PathBuf>,
    deadline: Option<Instant>,
) -> PdfCompileOutput {
    let mut world = BlogWorld::new(
        library,
        font_store,
        source_typ,
        template_code,
        meta_json,
        manifest_json,
        remote_files,
        packages_dir,
    );
    if let Some(d) = deadline {
        world = world.with_deadline(d);
    }

    // Note: `typst::compile`'s output type `T` is inferred as `typst_layout::PagedDocument`
    // directly from passing `&doc` to `typst_pdf::pdf`.
    let warned = typst::compile(&world);
    let mut diagnostics = convert_diagnostics(&world, &warned.warnings, false);

    match warned.output {
        Ok(doc) => match typst_pdf::pdf(&doc, &PdfOptions::default()) {
            Ok(pdf_bytes) => PdfCompileOutput {
                ok: true,
                pdf: pdf_bytes,
                diagnostics,
            },
            Err(errs) => {
                diagnostics.extend(convert_diagnostics(&world, &errs, false));
                PdfCompileOutput {
                    ok: false,
                    pdf: Vec::new(),
                    diagnostics,
                }
            }
        },
        Err(errs) => {
            diagnostics.extend(convert_diagnostics(&world, &errs, false));
            PdfCompileOutput {
                ok: false,
                pdf: Vec::new(),
                diagnostics,
            }
        }
    }
}

fn convert_diagnostics(
    world: &BlogWorld,
    diags: &[SourceDiagnostic],
    filter_experimental_html_banner: bool,
) -> Vec<DiagnosticItem> {
    let mut items = Vec::with_capacity(diags.len());

    for diag in diags {
        // Typst 0.15.1 always emits a detached experimental-feature banner warning
        // when compiling to HTML; suppress only that banner while keeping real warnings.
        if filter_experimental_html_banner
            && diag.severity == Severity::Warning
            && diag.span.is_detached()
            && diag
                .message
                .contains("html export is under active development")
        {
            continue;
        }

        let severity = match diag.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
        .to_string();

        let (file, line, column) = resolve_diagnostic_location(world, diag);

        let hints = diag
            .hints
            .iter()
            .map(|h| h.v.to_string())
            .collect::<Vec<_>>();

        items.push(DiagnosticItem {
            severity,
            file,
            line,
            column,
            message: diag.message.to_string(),
            hints,
        });
    }

    items
}

fn resolve_diagnostic_location(
    world: &BlogWorld,
    diag: &SourceDiagnostic,
) -> (String, Option<usize>, Option<usize>) {
    // Prefer the diagnostic's primary span; fall back to the first non-detached trace span.
    if let Some(loc) = resolve_diag_span(world, diag.span) {
        return loc;
    }

    for trace in &diag.trace {
        if let Some(loc) = resolve_diag_span(world, trace.span.into()) {
            return loc;
        }
    }

    ("post.typ".to_string(), None, None)
}

fn resolve_diag_span(
    world: &BlogWorld,
    span: typst::syntax::DiagSpan,
) -> Option<(String, Option<usize>, Option<usize>)> {
    let file_id = span.id()?;
    let file_name = display_file_name(world, file_id);

    let (line, column) =
        if let (Ok(source), Some(range)) = (world.source(file_id), world.range(span)) {
            if let Some((zero_line, zero_col)) = source.lines().byte_to_line_column(range.start) {
                let raw_line = zero_line + 1;
                let adjusted_line = if file_id == world.main_id() {
                    raw_line.saturating_sub(MAIN_HEADER_LINES).max(1)
                } else {
                    raw_line
                };
                (Some(adjusted_line), Some(zero_col + 1))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

    Some((file_name, line, column))
}

pub(crate) fn internal_error_diag(msg: &str) -> DiagnosticItem {
    DiagnosticItem {
        severity: "error".to_string(),
        file: "post.typ".to_string(),
        line: None,
        column: None,
        message: msg.to_string(),
        hints: Vec::new(),
    }
}

fn sanitize_cache_token(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    const DEFAULT_TEMPLATE: &str = include_str!("../../templates/default_global.typ");

    fn test_engine() -> TypstEngine {
        static ENGINE: OnceLock<(tempfile::TempDir, TypstEngine)> = OnceLock::new();
        let (_, engine) = ENGINE.get_or_init(|| {
            let dir = tempfile::tempdir().expect("tempdir");
            let engine = TypstEngine::new(
                dir.path().join("pdf-cache"),
                dir.path().join("img-cache"),
                dir.path().join("packages"),
                2,
            )
            .expect("init TypstEngine");
            (dir, engine)
        });
        engine.clone()
    }

    #[tokio::test]
    async fn test_compile_html_mathml_and_zero_template_warnings() {
        let engine = test_engine();
        let src = r#"= Quantum Mechanics

Einstein showed $E = m c^2$ and:

$ integral_0^infinity e^(-x^2) d x = sqrt(pi) / 2 $
"#;
        let out = engine.compile_html(src, DEFAULT_TEMPLATE).await;
        assert!(out.ok, "expected ok, diagnostics: {:?}", out.diagnostics);
        assert!(
            out.diagnostics.is_empty(),
            "expected zero warnings in HTML mode, got: {:?}",
            out.diagnostics
        );
        assert!(
            out.html.contains("<math"),
            "expected MathML output, got: {}",
            out.html
        );
        assert!(
            out.html.contains(r#"id="h-quantum-mechanics""#),
            "expected injected heading id, got: {}",
            out.html
        );
        assert_eq!(out.toc.len(), 1);
        assert_eq!(out.toc[0].id, "h-quantum-mechanics");
        assert_eq!(out.toc[0].text, "Quantum Mechanics");
    }

    #[tokio::test]
    async fn test_compile_html_pic_renders_img_without_base64() {
        let engine = test_engine();
        let src = r#"= Gallery

#pic("https://img.saulchen.com/file/demo.png", alt: "Demo image", caption: [Figure 1])
"#;
        let out = engine.compile_html(src, DEFAULT_TEMPLATE).await;
        assert!(out.ok, "diagnostics: {:?}", out.diagnostics);
        assert!(
            out.html
                .contains(r#"src="https://img.saulchen.com/file/demo.png""#),
            "expected external img src, got: {}",
            out.html
        );
        assert!(out.html.contains("<img"), "expected <img> tag");
        assert!(out.html.contains("typ-figure"), "expected typ-figure class");
        assert!(out.html.contains("<figcaption>"), "expected figcaption");
        assert!(
            !out.html.contains("data:image"),
            "HTML output must not contain Base64 data URIs"
        );
    }

    #[tokio::test]
    async fn test_compile_html_toc_and_heading_id_collisions() {
        let engine = test_engine();
        let src = r#"= Overview
== Setup
== Setup
=== Details
"#;
        let out = engine.compile_html(src, DEFAULT_TEMPLATE).await;
        assert!(out.ok, "diagnostics: {:?}", out.diagnostics);
        assert_eq!(out.toc.len(), 4);
        assert_eq!(out.toc[0].id, "h-overview");
        assert_eq!(out.toc[1].id, "h-setup");
        assert_eq!(out.toc[2].id, "h-setup-2");
        assert_eq!(out.toc[3].id, "h-details");
    }

    #[tokio::test]
    async fn test_diagnostic_line_offset_for_post_and_template() {
        assert_eq!(
            world::MAIN_HEADER.matches('\n').count(),
            world::MAIN_HEADER_LINES,
            "MAIN_HEADER must remain exactly MAIN_HEADER_LINES lines"
        );
        let engine = test_engine();

        // Error on line 3 of post.typ (line 4 of /main.typ due to 1-line MAIN_HEADER)
        let bad_post = "= Title\n\n#unknown_symbol_xyz\n";
        let out = engine.compile_html(bad_post, DEFAULT_TEMPLATE).await;
        assert!(!out.ok);
        let err = out
            .diagnostics
            .iter()
            .find(|d| d.severity == "error")
            .expect("expected error diagnostic");
        assert_eq!(err.file, "post.typ");
        assert_eq!(err.line, Some(3), "diagnostic: {err:?}");

        // Error on line 2 of template.typ (no offset)
        let bad_tpl = "// line 1\n#let broken = unknown_tpl_var\n";
        let out_tpl = engine.compile_html("Hello", bad_tpl).await;
        assert!(!out_tpl.ok);
        let err_tpl = out_tpl
            .diagnostics
            .iter()
            .find(|d| d.severity == "error")
            .expect("expected template error diagnostic");
        assert_eq!(err_tpl.file, "template.typ");
        assert_eq!(err_tpl.line, Some(2), "diagnostic: {err_tpl:?}");
    }

    #[tokio::test]
    async fn test_compile_pdf_header_and_placeholder_fallback() {
        let engine = test_engine();
        // Image from a disallowed host -> SSRF allowlist rejects it -> placeholder box fallback
        let src = r#"= PDF Export Test

Hello world with $a^2 + b^2 = c^2$.

#callout(kind: "tip")[Dual-target callout.]

#pic("https://blocked.invalid/image.png", alt: "Blocked preview")
"#;
        let allowed = vec!["img.saulchen.com".to_string()];
        let out = engine.compile_pdf(src, DEFAULT_TEMPLATE, &allowed).await;
        assert!(out.ok, "PDF compile failed: {:?}", out.diagnostics);
        assert!(
            out.pdf.starts_with(b"%PDF-"),
            "PDF must begin with %PDF- header"
        );
        assert!(out.pdf.len() > 500, "PDF output unexpectedly small");
    }

    #[tokio::test]
    async fn test_cached_pdf_and_invalidation() {
        let dir = tempfile::tempdir().unwrap();
        let engine = TypstEngine::new(
            dir.path().join("pdf"),
            dir.path().join("img"),
            dir.path().join("pkg"),
            2,
        )
        .unwrap();

        let src = "= Cached PDF\n\nContent.";
        let hash = TypstEngine::compute_content_hash(src, 1);
        assert_eq!(hash.len(), 64);

        let pdf1 = engine
            .get_or_compile_cached_pdf("hello-world", &hash, src, DEFAULT_TEMPLATE, &[])
            .await
            .expect("compile cached pdf");
        assert!(pdf1.starts_with(b"%PDF-"));

        let cached_file = dir
            .path()
            .join("pdf")
            .join(format!("hello-world-{hash}.pdf"));
        assert!(cached_file.is_file());

        // Also create an unrelated slug sharing prefix to verify safe invalidation.
        let other_file = dir
            .path()
            .join("pdf")
            .join(format!("hello-world-extra-{hash}.pdf"));
        fs::write(&other_file, b"%PDF-1.7").unwrap();

        engine.invalidate_pdf_cache_for_slug("hello-world");
        assert!(!cached_file.exists(), "target slug cache should be deleted");
        assert!(
            other_file.exists(),
            "prefix-sharing other slug cache must NOT be deleted"
        );
    }

    #[tokio::test]
    async fn test_validate_template_accepts_default_and_rejects_broken() {
        let engine = test_engine();
        let warnings = engine
            .validate_template(DEFAULT_TEMPLATE)
            .await
            .expect("default template failed validation");
        assert!(
            warnings.iter().all(|d| d.severity == "warning"),
            "expected only non-fatal warnings validating default template, got: {warnings:?}"
        );

        let err = engine.validate_template("#let x = nope").await;
        assert!(err.is_err());
        let diags = err.unwrap_err();
        assert_eq!(diags[0].file, "template.typ");
        assert_eq!(diags[0].line, Some(1));
    }

    #[tokio::test]
    async fn test_sandbox_blocks_host_filesystem_read() {
        let engine = test_engine();
        let src = r#"#read("/etc/passwd")"#;
        let out = engine.compile_html(src, DEFAULT_TEMPLATE).await;
        assert!(
            !out.ok,
            "reading host filesystem must fail inside BlogWorld sandbox"
        );
        for d in &out.diagnostics {
            assert!(
                !d.message.contains("searched at /etc/passwd"),
                "sandbox error must not leak searched filesystem path: {}",
                d.message
            );
        }
    }

    #[tokio::test]
    async fn test_validate_template_rejects_paged_only_error() {
        let engine = test_engine();

        // 1. Paged-only error inside exported `typress_doc(meta, body)`
        let bad_typress_doc_tpl = format!(
            "{DEFAULT_TEMPLATE}\n#let typress_doc(meta, body) = {{\n  show: doc => context if target() == \"paged\" {{\n    let bad = unknown_typress_doc_paged_ident\n    doc\n  }} else {{\n    doc\n  }}\n  body\n}}\n"
        );
        let html_doc_out = engine
            .compile_html("= Check\n\nHello.\n", &bad_typress_doc_tpl)
            .await;
        assert!(
            html_doc_out.ok,
            "HTML mode should pass when error is isolated to typress_doc paged branch: {:?}",
            html_doc_out.diagnostics
        );
        let doc_diags = engine
            .validate_template(&bad_typress_doc_tpl)
            .await
            .expect_err("validate_template must reject typress_doc paged-only errors");
        assert!(
            doc_diags
                .iter()
                .any(|d| d.severity == "error" && d.file == "template.typ"),
            "expected template.typ error diagnostic from typress_doc, got: {doc_diags:?}"
        );

        // 2. Paged-only error inside a legacy top-level `#show` rule (template WITHOUT `typress_doc`)
        let legacy_bad_paged_show_tpl = r#"
#let pic(url, alt: "", caption: none, width: auto) = []
#let callout(kind: "note", title: none, body) = body
#show: doc => context if target() == "paged" {
  let bad = unknown_legacy_paged_ident
  doc
} else {
  doc
}
"#;
        let html_legacy_out = engine
            .compile_html("= Check\n\nHello.\n", legacy_bad_paged_show_tpl)
            .await;
        assert!(
            html_legacy_out.ok,
            "HTML mode should pass for legacy template paged-only error: {:?}",
            html_legacy_out.diagnostics
        );
        let legacy_diags = engine
            .validate_template(legacy_bad_paged_show_tpl)
            .await
            .expect_err("validate_template must reject legacy top-level paged-only errors");
        assert!(
            legacy_diags
                .iter()
                .any(|d| d.severity == "error" && d.file == "template.typ"),
            "expected template.typ error diagnostic from legacy #show, got: {legacy_diags:?}"
        );

        // 3. Paged-only error inside a dual-target macro invoked by PROBE_POST (`#callout`)
        let bad_paged_macro_tpl = format!(
            "{DEFAULT_TEMPLATE}\n#let callout(kind: \"note\", title: none, body) = context {{\n  if target() == \"html\" {{\n    html.elem(\"aside\", body)\n  }} else {{\n    let bad = unknown_macro_paged_ident\n    body\n  }}\n}}\n"
        );
        let html_macro_out = engine
            .compile_html("#callout(kind: \"note\")[Check]\n", &bad_paged_macro_tpl)
            .await;
        assert!(
            html_macro_out.ok,
            "HTML mode should pass for macro paged-only error: {:?}",
            html_macro_out.diagnostics
        );
        let macro_diags = engine
            .validate_template(&bad_paged_macro_tpl)
            .await
            .expect_err("validate_template must reject macro paged-only errors");
        assert!(
            macro_diags
                .iter()
                .any(|d| d.severity == "error" && d.file == "template.typ"),
            "expected template.typ error diagnostic from macro, got: {macro_diags:?}"
        );
    }

    #[tokio::test]
    async fn test_compile_with_doc_meta_and_pdf_cache_hash() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = TypstEngine::new(
            dir.path().join("pdf"),
            dir.path().join("img"),
            dir.path().join("pkg"),
            2,
        )
        .expect("init TypstEngine");

        let meta = DocMeta {
            title: "Meta Header Only In PDF".to_string(),
            summary: "A concise publication subtitle.".to_string(),
            author: "Saul Chen".to_string(),
            published_at: "2026-12-30T08:00:00Z".to_string(),
            updated_at: "2026-12-30T09:00:00Z".to_string(),
            slug: "meta-demo".to_string(),
            tags: vec!["rust".to_string(), "typst".to_string()],
        };
        let src =
            "= Introduction\n\nBody paragraph with $E = m c^2$.\n\n```rust\nfn main() {}\n```\n";

        // HTML mode: 0 warnings and no duplicated PDF title header.
        let html_out = engine
            .compile_html_with_meta(src, DEFAULT_TEMPLATE, &meta)
            .await;
        assert!(
            html_out.ok,
            "HTML compile failed: {:?}",
            html_out.diagnostics
        );
        assert!(
            html_out.diagnostics.is_empty(),
            "expected zero warnings in HTML mode with DocMeta, got: {:?}",
            html_out.diagnostics
        );
        assert!(
            !html_out.html.contains("Meta Header Only In PDF"),
            "HTML output must not render PDF title header"
        );
        assert!(html_out.html.contains("Body paragraph"));

        // PDF mode: valid %PDF- bytes with publication header rendered.
        let pdf_with_meta = engine
            .compile_pdf_with_meta(src, DEFAULT_TEMPLATE, &[], &meta)
            .await;
        assert!(
            pdf_with_meta.ok,
            "PDF compile with DocMeta failed: {:?}",
            pdf_with_meta.diagnostics
        );
        assert!(pdf_with_meta.pdf.starts_with(b"%PDF-"));
        assert!(pdf_with_meta.pdf.len() > 500);

        let pdf_without_meta = engine
            .compile_pdf_with_meta(src, DEFAULT_TEMPLATE, &[], &DocMeta::default())
            .await;
        assert!(pdf_without_meta.ok);
        assert_ne!(
            pdf_with_meta.pdf, pdf_without_meta.pdf,
            "PDF with non-empty DocMeta title should differ from PDF without header"
        );

        // Cache hash must be 64 hex chars and invalidate when metadata changes.
        let hash1 = TypstEngine::compute_pdf_cache_hash(src, 1, &meta);
        assert_eq!(hash1.len(), 64);
        assert!(hash1.bytes().all(|b| b.is_ascii_hexdigit()));

        let mut updated_meta = meta.clone();
        updated_meta.tags.push("pdf".to_string());
        let hash2 = TypstEngine::compute_pdf_cache_hash(src, 1, &updated_meta);
        assert_ne!(
            hash1, hash2,
            "changing DocMeta tags must change PDF cache hash"
        );

        let cached_pdf = engine
            .get_or_compile_cached_pdf_with_meta(
                "meta-demo",
                &hash1,
                src,
                DEFAULT_TEMPLATE,
                &[],
                &meta,
            )
            .await
            .expect("cached PDF with meta should compile");
        assert!(cached_pdf.starts_with(b"%PDF-"));
        assert!(
            dir.path()
                .join("pdf")
                .join(format!("meta-demo-{hash1}.pdf"))
                .is_file()
        );
    }

    #[tokio::test]
    async fn test_legacy_template_without_typress_doc_backward_compat() {
        let engine = test_engine();
        let legacy_tpl = r#"
#let callout(kind: "note", title: none, body) = context {
  if target() == "html" {
    html.elem("aside", body)
  } else {
    block(inset: 8pt, stroke: 0.5pt + luma(180), body)
  }
}
#set text(lang: "zh")
"#;
        let meta = DocMeta {
            title: "Legacy Post".to_string(),
            author: "Author".to_string(),
            published_at: "2026-12-30".to_string(),
            tags: vec!["legacy".to_string()],
            ..DocMeta::default()
        };
        let src = "= Legacy Heading\n\n#callout[Still works!]\n";

        let html_out = engine.compile_html_with_meta(src, legacy_tpl, &meta).await;
        assert!(
            html_out.ok,
            "legacy template HTML compile failed: {:?}",
            html_out.diagnostics
        );
        assert!(
            html_out.diagnostics.is_empty(),
            "expected zero warnings for legacy template HTML, got: {:?}",
            html_out.diagnostics
        );
        assert!(html_out.html.contains("Still works!"));

        let pdf_out = engine
            .compile_pdf_with_meta(src, legacy_tpl, &[], &meta)
            .await;
        assert!(
            pdf_out.ok,
            "legacy template PDF compile failed: {:?}",
            pdf_out.diagnostics
        );
        assert!(pdf_out.pdf.starts_with(b"%PDF-"));
    }

    #[tokio::test]
    async fn test_concurrent_get_or_compile_cached_pdf_singleflight() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = TypstEngine::new(
            dir.path().join("pdf"),
            dir.path().join("img"),
            dir.path().join("pkg"),
            2,
        )
        .expect("init TypstEngine");

        let src = "= Concurrent PDF\n\nSingleflight test with $E = m c^2$.\n";
        let hash = TypstEngine::compute_content_hash(src, 1);

        let mut join_set = tokio::task::JoinSet::new();
        for _ in 0..6 {
            let eng = engine.clone();
            let h = hash.clone();
            join_set.spawn(async move {
                eng.get_or_compile_cached_pdf("singleflight-post", &h, src, DEFAULT_TEMPLATE, &[])
                    .await
            });
        }

        let mut results = Vec::new();
        while let Some(res) = join_set.join_next().await {
            let pdf = res
                .expect("task should not panic")
                .expect("PDF compilation should succeed");
            assert!(pdf.starts_with(b"%PDF-"), "expected valid %PDF- header");
            results.push(pdf);
        }

        assert_eq!(results.len(), 6);
        for pdf in &results[1..] {
            assert_eq!(
                pdf, &results[0],
                "all concurrent callers must receive identical cached PDF bytes"
            );
        }

        let cached_file = dir
            .path()
            .join("pdf")
            .join(format!("singleflight-post-{hash}.pdf"));
        assert!(
            cached_file.is_file(),
            "cached PDF file should exist on disk"
        );
    }

    #[test]
    fn test_invalidate_all_pdf_cache_and_evict_skips_tmp() {
        let dir = tempfile::tempdir().expect("tempdir");
        let pdf_dir = dir.path().join("pdf");
        let engine = TypstEngine::new(
            pdf_dir.clone(),
            dir.path().join("img"),
            dir.path().join("pkg"),
            2,
        )
        .expect("init TypstEngine");

        let p1 = pdf_dir.join("a.pdf");
        let p2 = pdf_dir.join("b.pdf");
        let tmp = pdf_dir.join("c.pdf.tmp.12345");
        fs::write(&p1, vec![b'1'; 20]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(15));
        fs::write(&p2, vec![b'2'; 20]).unwrap();
        fs::write(&tmp, vec![b'3'; 20]).unwrap();

        // Evicting down to 25 bytes drops oldest `a.pdf` but keeps `b.pdf` and in-flight `.tmp.`.
        remote_images::evict_cache_if_needed(&pdf_dir, 30, 25);
        assert!(!p1.exists(), "oldest pdf should be evicted");
        assert!(p2.exists(), "newest pdf should remain");
        assert!(tmp.exists(), "in-flight .tmp. file must not be evicted");

        // invalidate_all_pdf_cache removes remaining `.pdf` files while leaving `.tmp.` alone.
        engine.invalidate_all_pdf_cache();
        assert!(!p2.exists(), "invalidate_all_pdf_cache should remove b.pdf");
        assert!(
            tmp.exists(),
            "invalidate_all_pdf_cache must leave .tmp. files"
        );
    }
}
