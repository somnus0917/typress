pub mod html_post;
pub mod remote_images;
pub mod world;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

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

/// Embedded Typst 0.15.1 compilation engine shared across HTTP handlers.
#[derive(Clone)]
pub struct TypstEngine {
    font_store: Arc<FontStore>,
    library: Arc<LazyHash<Library>>,
    compile_semaphore: Arc<Semaphore>,
    pdf_cache_dir: PathBuf,
    img_cache_dir: PathBuf,
    packages_dir: PathBuf,
    http_client: reqwest::Client,
}

impl TypstEngine {
    /// Initialize the embedded Typst engine once at startup.
    ///
    /// Loads embedded fonts + system fonts (including CJK fonts if installed) and builds
    /// the Typst standard library with `Feature::Html` enabled.
    pub fn new(
        pdf_cache_dir: PathBuf,
        img_cache_dir: PathBuf,
        packages_dir: PathBuf,
        max_concurrent_compiles: usize,
    ) -> anyhow::Result<Self> {
        fs::create_dir_all(&pdf_cache_dir)
            .with_context(|| format!("failed to create pdf cache dir {}", pdf_cache_dir.display()))?;
        fs::create_dir_all(&img_cache_dir)
            .with_context(|| format!("failed to create img cache dir {}", img_cache_dir.display()))?;
        fs::create_dir_all(&packages_dir)
            .with_context(|| format!("failed to create packages dir {}", packages_dir.display()))?;

        let mut store = FontStore::new();
        store.extend(typst_kit::fonts::embedded());
        store.extend(typst_kit::fonts::system());

        let library = Library::builder()
            .with_features([Feature::Html].into_iter().collect())
            .build();

        let http_client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(remote_images::FETCH_TIMEOUT_SECS))
            .user_agent("TyPress/0.1")
            .build()
            .context("failed to build HTTP client for TypstEngine")?;

        Ok(Self {
            font_store: Arc::new(store),
            library: Arc::new(LazyHash::new(library)),
            compile_semaphore: Arc::new(Semaphore::new(max_concurrent_compiles.max(1))),
            pdf_cache_dir,
            img_cache_dir,
            packages_dir,
            http_client,
        })
    }

    /// Access the shared HTTP client.
    pub fn http_client(&self) -> &reqwest::Client {
        &self.http_client
    }

    /// Compute the deterministic content hash used for PDF cache keys and HTTP ETags.
    pub fn compute_content_hash(source_typ: &str, template_version: i64) -> String {
        let mut hasher = Sha256::new();
        hasher.update(source_typ.as_bytes());
        hasher.update(b"\n---tpl---\n");
        hasher.update(template_version.to_string().as_bytes());
        hex::encode(hasher.finalize())
    }

    /// Compile Typst source + global template into post-processed HTML fragment + TOC.
    /// Never performs network access; `#pic(...)` renders directly as native `<img>`.
    pub async fn compile_html(
        &self,
        source_typ: &str,
        template_code: &str,
    ) -> HtmlCompileOutput {
        let _permit = match self.compile_semaphore.acquire().await {
            Ok(p) => p,
            Err(_) => {
                return HtmlCompileOutput {
                    ok: false,
                    html: String::new(),
                    toc: Vec::new(),
                    diagnostics: vec![internal_error_diag("compile semaphore closed")],
                };
            }
        };

        let library = Arc::clone(&self.library);
        let font_store = Arc::clone(&self.font_store);
        let packages_dir = Some(self.packages_dir.clone());
        let source_owned = source_typ.to_owned();
        let template_owned = template_code.to_owned();

        match tokio::task::spawn_blocking(move || {
            compile_html_blocking(
                library,
                font_store,
                &source_owned,
                &template_owned,
                packages_dir,
            )
        })
        .await
        {
            Ok(out) => out,
            Err(err) => HtmlCompileOutput {
                ok: false,
                html: String::new(),
                toc: Vec::new(),
                diagnostics: vec![internal_error_diag(&format!(
                    "compilation task panicked: {err}"
                ))],
            },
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
        let fetched =
            remote_images::fetch_remote_images(source_typ, allowed_hosts, &self.img_cache_dir)
                .await;

        let _permit = match self.compile_semaphore.acquire().await {
            Ok(p) => p,
            Err(_) => {
                return PdfCompileOutput {
                    ok: false,
                    pdf: Vec::new(),
                    diagnostics: vec![internal_error_diag("compile semaphore closed")],
                };
            }
        };

        let library = Arc::clone(&self.library);
        let font_store = Arc::clone(&self.font_store);
        let packages_dir = Some(self.packages_dir.clone());
        let source_owned = source_typ.to_owned();
        let template_owned = template_code.to_owned();

        match tokio::task::spawn_blocking(move || {
            compile_pdf_blocking(
                library,
                font_store,
                &source_owned,
                &template_owned,
                fetched.manifest_json,
                fetched.files,
                packages_dir,
            )
        })
        .await
        {
            Ok(out) => out,
            Err(err) => PdfCompileOutput {
                ok: false,
                pdf: Vec::new(),
                diagnostics: vec![internal_error_diag(&format!(
                    "PDF compilation task panicked: {err}"
                ))],
            },
        }
    }

    /// Return cached PDF bytes for `(slug, content_hash)` if present, otherwise compile,
    /// atomically write to `pdf_cache_dir/{slug}-{content_hash}.pdf`, and return the PDF bytes.
    pub async fn get_or_compile_cached_pdf(
        &self,
        slug: &str,
        content_hash: &str,
        source_typ: &str,
        template_code: &str,
        allowed_hosts: &[String],
    ) -> anyhow::Result<Vec<u8>> {
        let safe_slug = sanitize_cache_token(slug);
        let safe_hash = sanitize_cache_token(content_hash);
        let cache_path = self
            .pdf_cache_dir
            .join(format!("{safe_slug}-{safe_hash}.pdf"));

        if cache_path.is_file() {
            if let Ok(bytes) = tokio::fs::read(&cache_path).await {
                if bytes.starts_with(b"%PDF-") {
                    return Ok(bytes);
                }
            }
        }

        let out = self
            .compile_pdf(source_typ, template_code, allowed_hosts)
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
            .join(format!("{safe_slug}-{safe_hash}.pdf.tmp.{nanos}"));

        if let Err(err) = tokio::fs::write(&tmp_path, &out.pdf).await {
            tracing::warn!(error = %err, "failed to write temp PDF cache file");
        } else if let Err(err) = tokio::fs::rename(&tmp_path, &cache_path).await {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            if !cache_path.exists() {
                tracing::warn!(error = %err, "failed to rename temp PDF cache file");
            }
        }

        Ok(out.pdf)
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
            if let Some(rest) = name.strip_prefix(&prefix) {
                if let Some(hash_part) = rest.strip_suffix(".pdf") {
                    // Ensure we only remove `{slug}-{sha256}.pdf` and not `{slug}-other-{sha256}.pdf`.
                    if hash_part.len() == 64 && hash_part.bytes().all(|b| b.is_ascii_hexdigit()) {
                        if let Err(err) = fs::remove_file(&path) {
                            tracing::warn!(
                                error = %err,
                                path = %path.display(),
                                "failed to remove stale PDF cache file"
                            );
                        }
                    }
                }
            }
        }
    }

    /// Trial-compile a candidate global template against a minimal probe post.
    ///
    /// Returns `Ok(warnings)` if compilation succeeds, or `Err(diagnostics)` if any error occurs.
    pub async fn validate_template(
        &self,
        template_code: &str,
    ) -> Result<Vec<DiagnosticItem>, Vec<DiagnosticItem>> {
        const PROBE_POST: &str = "= Template Check\n\nHello $E = m c^2$.\n";
        let out = self.compile_html(PROBE_POST, template_code).await;
        if out.ok {
            Ok(out.diagnostics)
        } else {
            Err(out.diagnostics)
        }
    }
}

fn compile_html_blocking(
    library: Arc<LazyHash<Library>>,
    font_store: Arc<FontStore>,
    source_typ: &str,
    template_code: &str,
    packages_dir: Option<PathBuf>,
) -> HtmlCompileOutput {
    let world = BlogWorld::new(
        library,
        font_store,
        source_typ,
        template_code,
        "{}".to_string(),
        HashMap::new(),
        packages_dir,
    );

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

fn compile_pdf_blocking(
    library: Arc<LazyHash<Library>>,
    font_store: Arc<FontStore>,
    source_typ: &str,
    template_code: &str,
    manifest_json: String,
    remote_files: HashMap<String, typst::foundations::Bytes>,
    packages_dir: Option<PathBuf>,
) -> PdfCompileOutput {
    let world = BlogWorld::new(
        library,
        font_store,
        source_typ,
        template_code,
        manifest_json,
        remote_files,
        packages_dir,
    );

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

    let (line, column) = if let (Ok(source), Some(range)) = (world.source(file_id), world.range(span))
    {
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

fn internal_error_diag(msg: &str) -> DiagnosticItem {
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

        let cached_file = dir.path().join("pdf").join(format!("hello-world-{hash}.pdf"));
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
        let ok = engine.validate_template(DEFAULT_TEMPLATE).await;
        assert!(ok.is_ok(), "default template failed validation: {ok:?}");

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
        assert!(!out.ok, "reading host filesystem must fail inside BlogWorld sandbox");
    }
}
