# TyPress

**TyPress** (*Typst + Press*) is a self-hosted dynamic blog and personal publishing service built with **Rust (Axum 0.8 + SQLite WAL)** and **embedded Typst 0.15.1**.

For detailed architectural rationale, template specs, and security design, see [`DESIGN.md`](./DESIGN.md). Release history is tracked in [`CHANGELOG.md`](./CHANGELOG.md).

## Features

- **Compile on write, serve from cache**: Posts compile once on save/publish into semantic HTML with native MathML and extracted TOC, served via a bounded in-memory `PageCache`, `ETag` / `Last-Modified` (304), and `gzip` / `br` / `zstd` compression.
- **One source, two targets**: Every `.typ` post renders to both clean Web HTML and cached downloadable PDF (with singleflight coalescing and LRU disk eviction).
- **External image hosting**: Proxied uploads to Cloudflare ImgBed (default `https://img.saulchen.com`), Custom HTTP, or Cloudflare R2 (SigV4), outputting zero-bandwidth `<img>` tags in HTML.
- **Live Admin SPA**: Offline-bundled CodeMirror 6 + Typst editor with split-screen live preview, line-accurate diagnostics, template versioning & rollback, revisions/diff, private preview tokens, and mobile adaptation.
- **Hardened security**: Argon2id password hashing, per-IP sliding-window login/password-change rate limiting, per-session `X-CSRF-Token` + `Origin`/`Sec-Fetch-Site` + `X-Requested-With` CSRF protection, strict CSP (`script-src 'self'` in `/admin`), and SSRF-guarded remote image fetching.
- **Single binary + single data directory**: Static assets embedded via `rust-embed` with `?v=` immutable long-term caching; all state stored under `DATA_DIR`.

## Architecture

```mermaid
flowchart LR
    Reader["Reader / Browser"] --> Proxy["Reverse Proxy (Caddy / Nginx HTTPS)"]
    Admin["Admin Browser"] --> Proxy
    Proxy --> Axum["Axum 0.8 Server (br/zstd/gzip + CSP + CSRF)"]

    subgraph TyPress["TyPress Single Binary"]
        Axum --> Public["Public Routes (cache.rs PageCache + ETag/304)"]
        Axum --> Auth["Auth & Rate Limiter (Argon2id + X-CSRF-Token)"]
        Axum --> AdminAPI["Admin API (Posts, Templates, Uploads, Backup)"]
        Axum --> Assets["Embedded Assets (rust-embed + immutable ?v=)"]
        AdminAPI --> Engine["TypstEngine 0.15.1 (Semaphore + spawn_blocking)"]
        Public --> Engine
        Engine --> SSRF["SSRF-Safe Remote Image Fetcher"]
    end

    Public --> DB[("SQLite WAL (blog.db + FTS5)")]
    Auth --> DB
    AdminAPI --> DB
    Engine --> Cache[("DATA_DIR: pdf-cache / img-cache / typst-packages")]
    AdminAPI --> ImgBed["External Image Host (ImgBed / HTTP / R2)"]
```

## Quick Start

### Local Development

```bash
cp .env.example .env
# Edit .env to set ADMIN_PASSWORD and optional CF_IMGBED_AUTH_CODE
cargo run
```

Open:
- Blog: `http://localhost:3000`
- Admin: `http://localhost:3000/admin`
- RSS: `http://localhost:3000/rss.xml`
- Sitemap: `http://localhost:3000/sitemap.xml`
- Health: `http://localhost:3000/healthz`

### Docker Compose

```bash
cp .env.example .env
docker compose up -d --build
```

All runtime data (SQLite DB, PDF cache, image cache, Typst packages cache) is stored in `./data` mounted to `/data`. The Docker `HEALTHCHECK` runs `/usr/local/bin/typress --healthcheck` directly (no `curl` required in the runtime image).

### Prebuilt GHCR Image & Fast Deploy

Pushing to `main` (or a `v*` tag) triggers [`.github/workflows/docker.yml`](.github/workflows/docker.yml), which builds a `linux/amd64` image and publishes it to `ghcr.io/somnus0917/typress` (`latest`, `sha-<short>`, and semver tags).

On low-RAM VPS hosts (e.g., `volc-cloud`), install `scripts/deploy-volc.sh` as `/root/typress/deploy.sh` and deploy in seconds via the NJU GHCR mirror (`ghcr.nju.edu.cn`, falling back to `ghcr.io`):

```bash
# Deploy latest (or pass a specific tag such as sha-b803a22)
/root/typress/deploy.sh
/root/typress/deploy.sh sha-b803a22
```

The script takes a WAL-safe backup via `./backup-db.sh`, pulls the new image, verifies `uid=999(typress)`, `--compile-worker` clean EOF, and `sqlite3`, tags the previous image as `typress-typress:rollback`, recreates the container, and automatically rolls back if `/healthz` fails.

## Environment Variables

| Variable | Default | Description |
| :--- | :--- | :--- |
| `BIND_ADDR` | `0.0.0.0:3000` | HTTP listen address |
| `DATA_DIR` | `./data` (`/data` in Docker) | Persistent data directory |
| `ADMIN_USERNAME` | `admin` | Admin login username |
| `ADMIN_PASSWORD` | — | Plaintext admin password (hashed with Argon2id on startup) |
| `ADMIN_PASSWORD_HASH` | — | Precomputed Argon2id PHC hash (takes precedence) |
| `COOKIE_SECURE` | `false` | Set `true` behind HTTPS |
| `TRUST_PROXY_HEADERS` | `false` | Trust `CF-Connecting-IP`, `X-Forwarded-For`, and `X-Forwarded-Host` from a reverse proxy (only set `true` behind a trusted proxy with port 3000 unexposed) |
| `TRUSTED_PROXY_HOPS` | `1` | Number of trusted proxy hops to skip from the right side of `X-Forwarded-For` when `TRUST_PROXY_HEADERS=true` |
| `SESSION_TTL_HOURS` | `168` | Session lifetime in hours |
| `MAX_CONCURRENT_COMPILES` | `2` | Max concurrent Typst compilations (30s queue timeout) |
| `COMPILE_TIMEOUT_SECS` | `15` | Per-compilation execution timeout in seconds (kills isolated worker subprocess) |
| `COMPILE_MEMORY_LIMIT_MB` | `384` | Per-worker compile memory limit in MiB (`0` disables limit; enforced via RSS watchdog + `RLIMIT_AS`) |
| `MAX_UPLOAD_MB` | `15` | Max image upload size (MB) |
| `CF_IMGBED_BASE_URL` | `https://img.saulchen.com` | Default Cloudflare ImgBed URL |
| `CF_IMGBED_AUTH_CODE` | — | Optional ImgBed `AUTH_CODE` |
| `CF_IMGBED_API_TOKEN` | — | Optional ImgBed Bearer token |

If neither `ADMIN_PASSWORD_HASH` nor `ADMIN_PASSWORD` is provided and no hash exists in SQLite, TyPress generates a one-time 16-character random password on first boot and logs it once.

## Frontend Development (Admin SPA)

The Admin SPA source code lives in modular ES modules under `frontend/admin/` and is bundled into `static/admin/admin.js` (embedded by `rust-embed`). No `node_modules/` directory is required for routine Rust builds because the compiled bundle is committed.

After editing files under `frontend/admin/`:

```bash
node scripts/build-frontend.mjs --admin
node --check frontend/admin/*.js frontend/admin/views/*.js static/admin/admin.js static/admin/theme-init.js scripts/build-frontend.mjs
```

To rebuild the offline CodeMirror 6 + Typst bundle (`static/admin/vendor/cm6-typst.js`), install the `@codemirror/*` and `@lezer/highlight` packages temporarily and run:

```bash
node scripts/build-frontend.mjs --cm6
```

## Backup & Restore

### WAL-Safe Online SQLite Backup

The runtime Docker image retains `sqlite3` specifically so `scripts/backup-db.sh` can take consistent online snapshots without stopping TyPress:

```bash
# Run manually or via cron (e.g. daily at 03:00)
CONTAINER_NAME=typress BACKUP_DIR=./backups RETENTION_DAYS=14 ./scripts/backup-db.sh
```

This writes verified gzip archives to `./backups/blog-YYYYMMDD-HHMMSS.db.gz`.

### Restoring from a SQLite Backup

```bash
docker compose stop typress
cp ./data/blog.db ./data/blog.db.bak
rm -f ./data/blog.db-wal ./data/blog.db-shm
gzip -dc ./backups/blog-YYYYMMDD-HHMMSS.db.gz > ./data/blog.db
docker compose start typress
```

### Logical JSON Backup & Import

In **Admin → 文章管理**, you can also download a portable JSON export (`GET /api/admin/export`, secrets masked) and import it into another instance (`POST /api/admin/import`) with `skip_existing` or `overwrite` mode.

## Database Migration Strategy

TyPress manages schema evolution with embedded SQLx migrations under `migrations/`:

- `0001_init.sql`: core `posts`, `tags`, `post_tags`, `templates`, `settings`, and `sessions` tables.
- `0002_features.sql`: `kind`, `pinned`, `allow_source`, `plain_text` columns on `posts`, `posts_fts` (FTS5 trigram virtual table), `post_revisions`, and `preview_tokens`.

Policy for future schema changes:
1. **Append-only**: Never edit or reorder an already-released migration file — SQLx verifies checksums in `_sqlx_migrations` at startup.
2. **Additive new files**: Add `0003_<name>.sql`, `0004_<name>.sql`, etc., using safe defaults for `ALTER TABLE ... ADD COLUMN` and `IF NOT EXISTS` where appropriate.
3. **Backup before upgrade**: Take a snapshot with `scripts/backup-db.sh` before deploying a release with new migrations.
4. **Upgrade test coverage**: Follow `test_real_upgrade_migration_0001_to_0002_backfill_render_and_pdf` in `tests/templates_and_backup.rs` to verify upgrading real prior-version databases.

## Reverse Proxy (HTTPS) Examples

Only enable `TRUST_PROXY_HEADERS=true` when TyPress sits behind a trusted reverse proxy (Cloudflare / Nginx / Caddy) and port `3000` is **not** directly exposed to the public internet. Adjust `TRUSTED_PROXY_HOPS` to match the number of trusted proxies appending to `X-Forwarded-For` (TyPress reads right-to-left).

```env
COOKIE_SECURE=true
TRUST_PROXY_HEADERS=true
TRUSTED_PROXY_HOPS=1
```

### Caddy

```caddyfile
blog.example.com {
    reverse_proxy 127.0.0.1:3000 {
        header_up X-Forwarded-Host {host}
        header_up X-Forwarded-Proto {scheme}
    }
    request_body {
        max_size 25MB
    }
}
```

### Nginx

```nginx
server {
    listen 443 ssl http2;
    server_name blog.example.com;

    ssl_certificate     /etc/letsencrypt/live/blog.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/blog.example.com/privkey.pem;

    client_max_body_size 25m;

    location / {
        proxy_pass http://127.0.0.1:3000;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Host $host;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_read_timeout 60s;
    }
}
```

## Development & Verification

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
node --check frontend/admin/*.js frontend/admin/views/*.js static/admin/admin.js static/admin/theme-init.js scripts/build-frontend.mjs
```
