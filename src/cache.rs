use std::collections::HashMap;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

const DEFAULT_MAX_ENTRIES: usize = 128;
const DEFAULT_TTL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct CachedPage {
    pub body: Vec<u8>,
    pub content_type: &'static str,
    pub etag: String,
    pub last_modified: Option<DateTime<Utc>>,
    pub cache_control: &'static str,
    pub cached_at: Instant,
    pub expires_at: Option<DateTime<Utc>>,
}

impl CachedPage {
    fn is_expired(&self, now_instant: Instant, now_utc: DateTime<Utc>, ttl: Duration) -> bool {
        if now_instant.saturating_duration_since(self.cached_at) >= ttl {
            return true;
        }
        self.expires_at.is_some_and(|exp| now_utc >= exp)
    }
}

/// Bounded in-memory cache for hot rendered public pages and feeds.
#[derive(Debug)]
pub struct PageCache {
    entries: HashMap<String, CachedPage>,
    max_entries: usize,
    ttl: Duration,
}

impl Default for PageCache {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_ENTRIES, DEFAULT_TTL)
    }
}

impl PageCache {
    pub fn new(max_entries: usize, ttl: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            max_entries: max_entries.max(1),
            ttl,
        }
    }

    pub fn get(&self, key: &str) -> Option<CachedPage> {
        let entry = self.entries.get(key)?;
        if entry.is_expired(Instant::now(), Utc::now(), self.ttl) {
            return None;
        }
        Some(entry.clone())
    }

    pub fn insert(&mut self, key: String, entry: CachedPage) {
        let now_instant = Instant::now();
        let now_utc = Utc::now();
        let ttl = self.ttl;

        self.entries
            .retain(|_, v| !v.is_expired(now_instant, now_utc, ttl));

        if !self.entries.contains_key(&key)
            && self.entries.len() >= self.max_entries
            && let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, v)| v.cached_at)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest_key);
        }

        self.entries.insert(key, entry);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry(etag: &str, expires_at: Option<DateTime<Utc>>) -> CachedPage {
        CachedPage {
            body: b"<html>ok</html>".to_vec(),
            content_type: "text/html; charset=utf-8",
            etag: etag.to_string(),
            last_modified: None,
            cache_control: "public, max-age=60, must-revalidate",
            cached_at: Instant::now(),
            expires_at,
        }
    }

    #[test]
    fn page_cache_hit_and_clear() {
        let mut cache = PageCache::new(4, Duration::from_secs(60));
        cache.insert("index:1".to_string(), sample_entry("\"e1\"", None));

        let hit = cache.get("index:1").expect("expected cache hit");
        assert_eq!(hit.etag, "\"e1\"");
        assert!(cache.get("missing").is_none());

        cache.clear();
        assert_eq!(cache.len(), 0);
        assert!(cache.get("index:1").is_none());
    }

    #[test]
    fn page_cache_respects_ttl_and_expires_at() {
        let mut short_cache = PageCache::new(4, Duration::from_millis(25));
        short_cache.insert("k".to_string(), sample_entry("\"e\"", None));
        assert!(short_cache.get("k").is_some());
        std::thread::sleep(Duration::from_millis(40));
        assert!(short_cache.get("k").is_none());

        let mut scheduled_cache = PageCache::new(4, Duration::from_secs(60));
        let past = Utc::now() - chrono::Duration::seconds(1);
        scheduled_cache.insert("past".to_string(), sample_entry("\"p\"", Some(past)));
        assert!(scheduled_cache.get("past").is_none());

        let future = Utc::now() + chrono::Duration::seconds(60);
        scheduled_cache.insert("future".to_string(), sample_entry("\"f\"", Some(future)));
        assert!(scheduled_cache.get("future").is_some());
    }

    #[test]
    fn page_cache_evicts_oldest_entry_at_capacity() {
        let mut cache = PageCache::new(2, Duration::from_secs(60));
        cache.insert("k1".to_string(), sample_entry("\"1\"", None));
        std::thread::sleep(Duration::from_millis(5));
        cache.insert("k2".to_string(), sample_entry("\"2\"", None));
        std::thread::sleep(Duration::from_millis(5));
        cache.insert("k3".to_string(), sample_entry("\"3\"", None));

        assert_eq!(cache.len(), 2);
        assert!(cache.get("k1").is_none());
        assert!(cache.get("k2").is_some());
        assert!(cache.get("k3").is_some());
    }
}
