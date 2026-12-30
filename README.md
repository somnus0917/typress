# TyPress

**TyPress** (*Typst + Press*) is a self-hosted dynamic blog and personal publishing service built with **Rust (Axum 0.8 + SQLite WAL)** and **embedded Typst 0.15.1**.

## Features

- **Compile on write, serve from cache**: Posts compile once on save/publish into HTML with native MathML and extracted TOC.
- **One source, two targets**: Every `.typ` post renders to both clean Web HTML and downloadable PDF.
- **External image hosting**: Proxied uploads to Cloudflare ImgBed (default `https://img.saulchen.com`), Custom HTTP, or Cloudflare R2 (SigV4), outputting zero-bandwidth `<img>` tags in HTML.
- **Live Admin SPA**: Zero-Node.js admin panel with split-screen live preview, line-accurate diagnostics, template versioning & rollback, and drag-and-drop image upload.
- **Single binary + single data directory**: Static assets embedded via `rust-embed`; all state stored under `DATA_DIR`.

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
- Health: `http://localhost:3000/healthz`

### Docker Compose

```bash
cp .env.example .env
docker compose up -d --build
```

All runtime data (SQLite DB, PDF cache, image cache, Typst packages cache) is stored in `./data` mounted to `/data`.

## Environment Variables

| Variable | Default | Description |
| :--- | :--- | :--- |
| `BIND_ADDR` | `0.0.0.0:3000` | HTTP listen address |
| `DATA_DIR` | `./data` (`/data` in Docker) | Persistent data directory |
| `ADMIN_USERNAME` | `admin` | Admin login username |
| `ADMIN_PASSWORD` | — | Plaintext admin password (hashed with Argon2id on startup) |
| `ADMIN_PASSWORD_HASH` | — | Precomputed Argon2id PHC hash (takes precedence) |
| `COOKIE_SECURE` | `false` | Set `true` behind HTTPS |
| `SESSION_TTL_HOURS` | `168` | Session lifetime in hours |
| `MAX_CONCURRENT_COMPILES` | `2` | Max concurrent Typst compilations |
| `MAX_UPLOAD_MB` | `15` | Max image upload size (MB) |
| `CF_IMGBED_BASE_URL` | `https://img.saulchen.com` | Default Cloudflare ImgBed URL |
| `CF_IMGBED_AUTH_CODE` | — | Optional ImgBed `AUTH_CODE` |
| `CF_IMGBED_API_TOKEN` | — | Optional ImgBed Bearer token |

If neither `ADMIN_PASSWORD_HASH` nor `ADMIN_PASSWORD` is provided and no hash exists in SQLite, TyPress generates a one-time 16-character random password on first boot and logs it once.
