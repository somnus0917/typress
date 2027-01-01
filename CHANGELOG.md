# Changelog

All notable changes to TyPress are documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.0] - 2027-01-01

### Added
- Bounded in-memory `PageCache` for hot public pages and feeds (`/`, `/posts/{slug}`, `/p/{slug}`, `/{slug}`, `/archives`, `/tags`, `/tags/{slug}`, `/rss.xml`, `/sitemap.xml`) with automatic invalidation on edits and scheduled publish times.
- `Last-Modified` and `If-Modified-Since` conditional GET (304) support across public pages, PDFs, source exports, and feeds (`If-None-Match` takes precedence per RFC 9110 §13.1.3).
- Brotli (`br`) and Zstd (`zstd`) HTTP compression alongside gzip via `tower-http`.
- Long-term `Cache-Control: public, max-age=31536000, immutable` on fingerprinted static asset URLs (`?v=<asset_version>`).
- Per-session `X-CSRF-Token` verification and `Sec-Fetch-Site` / `Origin` / `Referer` vs `Host` (`X-Forwarded-Host`) same-origin enforcement on login, logout, and mutating admin endpoints.
- Lightweight synchronous `--healthcheck` CLI flag so container healthchecks do not require `curl`.
- Modular ES module frontend sources under `frontend/admin/` with `scripts/build-frontend.mjs` (esbuild bundler).
- GitHub Actions CI workflow (`.github/workflows/ci.yml`), `deny.toml`, and `clippy.toml` (`unwrap_used` / `expect_used` enforced on non-test code).
- Expanded `README.md` with architecture diagram, backup/restore workflow, migration policy, frontend build guide, and Caddy/Nginx HTTPS reverse-proxy examples.

### Changed
- Upgraded crate to Rust `edition = "2024"` (`rust-version = "1.92"`).
- Split monolithic modules into domain submodules:
  - `src/db/queries/{mod,posts,tags,search,revisions,templates,settings,sessions,tests}.rs`
  - `src/routes/public/{mod,templates,pages,media,feeds,search}.rs`
  - `src/routes/admin/{mod,posts,preview,templates,uploads,settings,backup}.rs`
  - `src/uploader/{mod,imgbed,custom,r2}.rs`
  - `tests/{auth_security,content_workflow,search_and_seo,templates_and_backup}.rs` + `tests/common/mod.rs`
- Extracted inline theme script from `static/admin/index.html` into `static/admin/theme-init.js` and tightened Admin CSP to `script-src 'self'` (removing `'unsafe-inline'`).
- Replaced `sign_s3_request` 11-parameter signature with `SigV4Request<'_>` struct.
- Replaced `Regex::new(r"(?i)</style").expect(...)` with a panic-free ASCII case-insensitive scanner.
- Pinned Docker builder image to `rust:1.100-slim-bookworm` and removed `curl` from the runtime image (retaining `sqlite3` for WAL-safe online backups).

### Security & Robustness
- Added 30s acquire timeout on Typst `compile_semaphore` to prevent unbounded request queueing under overload.
- Expanded IPv6 SSRF blocklist with Teredo (`2001:0000::/32`), Benchmarking (`2001:0002::/48`), ORCHID (`2001:10::/28`), and ORCHIDv2 (`2001:20::/28`).
- Made `shared_ssrf_client()` fallible with a 3s `connect_timeout` and `CARGO_PKG_VERSION` `User-Agent`.
- Fixed `content_length()` comparison to use `u64` directly without truncating cast.
- Kept default `panic = "unwind"` in release profile so Tokio `spawn_blocking` isolates Typst panics.

## [0.1.0] - 2027-01-01

### Added
- Initial self-hosted TyPress publishing service powered by Rust (Axum 0.8 + SQLite WAL) and embedded Typst 0.15.1.
- Dual-target `typress_doc` global template system (Web HTML + MathML and cached downloadable PDF) with version history and rollback.
- External image hosting adapters (Cloudflare ImgBed, Custom HTTP multipart, Cloudflare R2 SigV4) and SSRF-safe remote image fetching with magic-byte validation and disk LRU caching.
- FTS5 trigram full-text search with CJK short-query fallback, standalone pages, pinned & scheduled publishing, post revisions, private draft preview tokens, backup export/import, and Giscus comments.
- Offline-bundled CodeMirror 6 editor with Typst syntax highlighting and full mobile adaptation.
- Per-IP sliding-window rate limiting on login and password change, security headers (CSP, Permissions-Policy, X-Frame-Options, Referrer-Policy, X-Content-Type-Options), and WAL-safe backup script (`scripts/backup-db.sh`).
