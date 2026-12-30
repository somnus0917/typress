use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Post {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub source_typ: String,
    pub rendered_html: String,
    pub toc_json: String,
    pub status: String,
    pub allow_pdf: i64,
    pub template_version: i64,
    pub content_hash: String,
    pub published_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostWithTags {
    #[serde(flatten)]
    pub post: Post,
    pub tags: Vec<Tag>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct PostListItem {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub status: String,
    pub allow_pdf: i64,
    pub template_version: i64,
    pub content_hash: String,
    pub published_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostListItemWithTags {
    #[serde(flatten)]
    pub post: PostListItem,
    pub tags: Vec<Tag>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ArchivePostRow {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub published_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AdjacentPost {
    pub slug: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Tag {
    pub id: i64,
    pub name: String,
    pub slug: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TagWithCount {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub post_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Template {
    pub version: i64,
    pub typst_code: String,
    pub custom_css: String,
    pub note: String,
    pub is_active: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TemplateSummary {
    pub version: i64,
    pub note: String,
    pub is_active: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteSettings {
    pub site_title: String,
    pub site_subtitle: String,
    pub site_url: String,
    pub author_name: String,
    pub pdf_allowed_image_hosts: String,
    pub uploader_config: String,
}

impl Default for SiteSettings {
    fn default() -> Self {
        Self {
            site_title: "TyPress".to_string(),
            site_subtitle: "Typeset thoughts, published as Web & PDF".to_string(),
            site_url: "http://localhost:3000".to_string(),
            author_name: "Admin".to_string(),
            pdf_allowed_image_hosts: "img.saulchen.com".to_string(),
            uploader_config: "{}".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Session {
    pub token_hash: String,
    pub expires_at: String,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct PostFilter {
    pub status: Option<String>,
    pub tag: Option<String>,
    pub q: Option<String>,
    pub page: i64,
    pub per_page: i64,
}

impl Default for PostFilter {
    fn default() -> Self {
        Self {
            status: None,
            tag: None,
            q: None,
            page: 1,
            per_page: 20,
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewPost {
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub source_typ: String,
    pub rendered_html: String,
    pub toc_json: String,
    pub status: String,
    pub allow_pdf: bool,
    pub template_version: i64,
    pub content_hash: String,
    pub published_at: Option<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct UpdatePost {
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub source_typ: String,
    pub rendered_html: String,
    pub toc_json: String,
    pub status: String,
    pub allow_pdf: bool,
    pub template_version: i64,
    pub content_hash: String,
    pub published_at: Option<String>,
    pub tags: Vec<String>,
}
