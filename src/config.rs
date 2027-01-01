use std::env;
use std::path::PathBuf;

use anyhow::Context;

#[derive(Debug, Clone)]
pub struct Config {
    pub bind_addr: String,
    pub data_dir: PathBuf,
    pub admin_username: String,
    pub admin_password: Option<String>,
    pub admin_password_hash: Option<String>,
    pub cookie_secure: bool,
    pub session_ttl_hours: i64,
    pub max_concurrent_compiles: usize,
    pub max_upload_mb: usize,
    pub cf_imgbed_base_url: String,
    pub cf_imgbed_auth_code: Option<String>,
    pub cf_imgbed_api_token: Option<String>,
    pub trust_proxy_headers: bool,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let _ = dotenvy::dotenv();

        let bind_addr = env_non_empty("BIND_ADDR").unwrap_or_else(|| "0.0.0.0:3000".to_string());
        let data_dir = env_non_empty("DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("./data"));
        let admin_username = env_non_empty("ADMIN_USERNAME").unwrap_or_else(|| "admin".to_string());
        let admin_password = env_non_empty("ADMIN_PASSWORD");
        let admin_password_hash = env_non_empty("ADMIN_PASSWORD_HASH");

        let cookie_secure = env_non_empty("COOKIE_SECURE")
            .map(|v| parse_bool(&v))
            .unwrap_or(false);

        let trust_proxy_headers = env_non_empty("TRUST_PROXY_HEADERS")
            .map(|v| parse_bool(&v))
            .unwrap_or(true);

        let session_ttl_hours = match env_non_empty("SESSION_TTL_HOURS") {
            Some(v) => v
                .parse::<i64>()
                .context("SESSION_TTL_HOURS must be a valid integer")?
                .max(1),
            None => 168,
        };

        let max_concurrent_compiles = match env_non_empty("MAX_CONCURRENT_COMPILES") {
            Some(v) => v
                .parse::<usize>()
                .context("MAX_CONCURRENT_COMPILES must be a valid positive integer")?
                .max(1),
            None => 2,
        };

        let max_upload_mb = match env_non_empty("MAX_UPLOAD_MB") {
            Some(v) => v
                .parse::<usize>()
                .context("MAX_UPLOAD_MB must be a valid positive integer")?
                .max(1),
            None => 15,
        };

        let cf_imgbed_base_url = env_non_empty("CF_IMGBED_BASE_URL")
            .unwrap_or_else(|| "https://img.saulchen.com".to_string())
            .trim_end_matches('/')
            .to_string();
        let cf_imgbed_auth_code = env_non_empty("CF_IMGBED_AUTH_CODE");
        let cf_imgbed_api_token = env_non_empty("CF_IMGBED_API_TOKEN");

        Ok(Self {
            bind_addr,
            data_dir,
            admin_username,
            admin_password,
            admin_password_hash,
            cookie_secure,
            session_ttl_hours,
            max_concurrent_compiles,
            max_upload_mb,
            cf_imgbed_base_url,
            cf_imgbed_auth_code,
            cf_imgbed_api_token,
            trust_proxy_headers,
        })
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("blog.db")
    }

    pub fn pdf_cache_dir(&self) -> PathBuf {
        self.data_dir.join("pdf-cache")
    }

    pub fn img_cache_dir(&self) -> PathBuf {
        self.data_dir.join("img-cache")
    }

    pub fn packages_dir(&self) -> PathBuf {
        self.data_dir.join("typst-packages")
    }

    pub fn max_upload_bytes(&self) -> usize {
        self.max_upload_mb.saturating_mul(1024 * 1024)
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(self.pdf_cache_dir())?;
        std::fs::create_dir_all(self.img_cache_dir())?;
        std::fs::create_dir_all(self.packages_dir())?;
        Ok(())
    }
}

fn env_non_empty(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn parse_bool(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}
