CREATE TABLE IF NOT EXISTS posts (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    slug             TEXT    NOT NULL UNIQUE,
    title            TEXT    NOT NULL,
    summary          TEXT    NOT NULL DEFAULT '',
    source_typ       TEXT    NOT NULL,
    rendered_html    TEXT    NOT NULL DEFAULT '',
    toc_json         TEXT    NOT NULL DEFAULT '[]',
    status           TEXT    NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'published')),
    allow_pdf        INTEGER NOT NULL DEFAULT 1,
    template_version INTEGER NOT NULL DEFAULT 0,
    content_hash     TEXT    NOT NULL DEFAULT '',
    published_at     TEXT,
    created_at       TEXT    NOT NULL,
    updated_at       TEXT    NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_posts_status_pub
    ON posts (status, published_at DESC);

CREATE TABLE IF NOT EXISTS tags (
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    slug TEXT NOT NULL UNIQUE
);

CREATE TABLE IF NOT EXISTS post_tags (
    post_id INTEGER NOT NULL REFERENCES posts(id) ON DELETE CASCADE,
    tag_id  INTEGER NOT NULL REFERENCES tags(id)  ON DELETE CASCADE,
    PRIMARY KEY (post_id, tag_id)
);

CREATE INDEX IF NOT EXISTS idx_post_tags_tag
    ON post_tags (tag_id);

CREATE TABLE IF NOT EXISTS templates (
    version    INTEGER PRIMARY KEY AUTOINCREMENT,
    typst_code TEXT    NOT NULL,
    custom_css TEXT    NOT NULL DEFAULT '',
    note       TEXT    NOT NULL DEFAULT '',
    is_active  INTEGER NOT NULL DEFAULT 0,
    created_at TEXT    NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    token_hash TEXT PRIMARY KEY,
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_sessions_expires
    ON sessions (expires_at);
