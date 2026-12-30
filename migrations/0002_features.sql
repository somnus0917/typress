ALTER TABLE posts ADD COLUMN kind TEXT NOT NULL DEFAULT 'post' CHECK (kind IN ('post', 'page'));
ALTER TABLE posts ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
ALTER TABLE posts ADD COLUMN allow_source INTEGER NOT NULL DEFAULT 0;
ALTER TABLE posts ADD COLUMN plain_text TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_posts_kind_status_pub
    ON posts (kind, status, pinned DESC, published_at DESC);

CREATE VIRTUAL TABLE IF NOT EXISTS posts_fts USING fts5(
    post_id UNINDEXED,
    title,
    summary,
    plain_text,
    tokenize='trigram'
);

CREATE TABLE IF NOT EXISTS post_revisions (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    post_id    INTEGER NOT NULL REFERENCES posts(id) ON DELETE CASCADE,
    title      TEXT    NOT NULL,
    slug       TEXT    NOT NULL,
    summary    TEXT    NOT NULL,
    source_typ TEXT    NOT NULL,
    status     TEXT    NOT NULL,
    created_at TEXT    NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_post_revisions_post
    ON post_revisions (post_id, id DESC);

CREATE TABLE IF NOT EXISTS preview_tokens (
    token      TEXT PRIMARY KEY,
    post_id    INTEGER NOT NULL REFERENCES posts(id) ON DELETE CASCADE,
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_preview_tokens_post
    ON preview_tokens (post_id);

CREATE INDEX IF NOT EXISTS idx_preview_tokens_expires
    ON preview_tokens (expires_at);
