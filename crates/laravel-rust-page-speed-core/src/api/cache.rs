//! Bounded in-memory API response cache and dynamic path tagging.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiResponseCache`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Dynamic path tagging settings (`laravel-page-speed.api.cache.dynamic_tagging`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DynamicTaggingConfig {
    /// Enable structured path/collection/resource/fqn tags (default `true`).
    pub enabled: bool,
    /// Path segments omitted from tags (default `["api"]`).
    pub ignore_segments: Vec<String>,
    /// Replace numeric, hex, UUID, and ULID segments with `{id}` (default `true`).
    pub normalize_ids: bool,
    /// Maximum number of relevant path segments to include (default `5`).
    pub max_depth: usize,
}

impl Default for DynamicTaggingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            ignore_segments: vec!["api".to_owned()],
            normalize_ids: true,
            max_depth: 5,
        }
    }
}

/// Configuration for [`ResponseCache`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApiCacheConfig {
    /// Enable API response caching (`api.cache.enabled`, default `false`).
    pub enabled: bool,
    /// Default entry time-to-live in seconds (`api.cache.ttl`, default `300`).
    pub ttl_seconds: u64,
    /// Partition cache keys per authenticated user (`api.cache.per_user`, default `false`).
    pub per_user: bool,
    /// Allow caching requests with an `Authorization` header (`api.cache.cache_authenticated`, default `false`).
    pub cache_authenticated: bool,
    /// Track hit/miss counters (`api.cache.track_metrics`, default `true`).
    pub track_metrics: bool,
    /// Request header names included in cache keys (`api.cache.vary_headers`).
    pub vary_headers: Vec<String>,
    /// Content-Type essences eligible for caching (`api.cache.cacheable_content_types`).
    pub cacheable_content_types: Vec<String>,
    /// HTTP verbs that invalidate matching tags (`api.cache.purge_methods`).
    pub purge_methods: Vec<String>,
    /// Dynamic path tagging settings.
    pub dynamic_tagging: DynamicTaggingConfig,
    /// Maximum number of cached entries retained in memory (default `1024`).
    pub max_entries: usize,
}

impl Default for ApiCacheConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            ttl_seconds: 300,
            per_user: false,
            cache_authenticated: false,
            track_metrics: true,
            vary_headers: Vec::new(),
            cacheable_content_types: vec![
                "application/json".to_owned(),
                "application/xml".to_owned(),
                "application/vnd.api+json".to_owned(),
            ],
            purge_methods: vec![
                "POST".to_owned(),
                "PUT".to_owned(),
                "PATCH".to_owned(),
                "DELETE".to_owned(),
            ],
            dynamic_tagging: DynamicTaggingConfig::default(),
            max_entries: 1024,
        }
    }
}

/// A cached HTTP API response stored in [`ResponseCache`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedResponse {
    /// Response body bytes.
    pub body: Vec<u8>,
    /// HTTP status code.
    pub status: u16,
    /// Preserved response headers (`Content-Type`, `Content-Encoding`, `ETag`, `Last-Modified`).
    pub headers: Vec<(String, String)>,
    /// Unix epoch timestamp in seconds when cached.
    pub cached_at_secs: u64,
    /// Expiration instant as Unix epoch seconds.
    pub expires_at_secs: u64,
}

/// Builds dynamic invalidation tags for `path`, matching `ApiResponseCache::buildDynamicPathTags`.
#[must_use]
pub fn build_dynamic_path_tags(path: &str, config: &DynamicTaggingConfig) -> Vec<String> {
    let raw_segments: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();

    if !config.enabled {
        return raw_segments
            .first()
            .map(|first| vec![format!("path:{}", first.to_ascii_lowercase())])
            .unwrap_or_default();
    }

    let mut segments: Vec<String> = raw_segments
        .into_iter()
        .filter(|seg| {
            !config
                .ignore_segments
                .iter()
                .any(|ign| ign.eq_ignore_ascii_case(seg))
        })
        .map(str::to_ascii_lowercase)
        .collect();

    if segments.is_empty() {
        return Vec::new();
    }

    if config.max_depth > 0 && segments.len() > config.max_depth {
        segments.truncate(config.max_depth);
    }

    let mut tags = Vec::new();
    let mut seen = HashSet::new();
    let mut push_unique = |tag: String| {
        if seen.insert(tag.clone()) {
            tags.push(tag);
        }
    };

    push_unique(format!("path:{}", segments[0]));
    push_unique(format!("collection:{}", segments[0]));

    let mut cumulative = Vec::new();
    for seg in &segments {
        cumulative.push(seg.as_str());
        push_unique(format!("resource:{}", cumulative.join(":")));
    }

    let normalized: Vec<String> = if config.normalize_ids {
        segments
            .iter()
            .map(|s| {
                if is_identifier_segment(s) {
                    "{id}".to_owned()
                } else {
                    s.clone()
                }
            })
            .collect()
    } else {
        segments.clone()
    };

    let mut norm_cumulative = Vec::new();
    for seg in &normalized {
        norm_cumulative.push(seg.as_str());
        push_unique(format!("resource:{}", norm_cumulative.join(":")));
    }

    push_unique(format!("fqn:{}", segments.join("/")));
    push_unique(format!("fqn:{}", normalized.join("/")));

    tags
}

/// Returns `true` if `segment` looks like a numeric ID, 24/32/40-char hex hash, UUID, or ULID.
#[must_use]
pub fn is_identifier_segment(segment: &str) -> bool {
    if segment.is_empty() {
        return false;
    }

    if segment.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }

    if matches!(segment.len(), 24 | 32 | 40) && segment.bytes().all(|b| b.is_ascii_hexdigit()) {
        return true;
    }

    if is_uuid(segment) || is_ulid(segment) {
        return true;
    }

    false
}

fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (idx, &ch) in b.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if ch != b'-' {
                return false;
            }
        } else if !ch.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn is_ulid(s: &str) -> bool {
    if s.len() != 26 {
        return false;
    }
    s.bytes().all(|ch| {
        let up = ch.to_ascii_uppercase();
        matches!(up, b'0'..=b'9' | b'A'..=b'H' | b'J' | b'K' | b'M' | b'N' | b'P'..=b'T' | b'V'..=b'Z')
    })
}

/// Snapshot of cache hit/miss counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheMetrics {
    /// Total cache hits.
    pub hits: u64,
    /// Total cache misses.
    pub misses: u64,
}

#[derive(Default)]
struct CacheInner {
    entries: HashMap<String, CachedResponse>,
    tag_index: HashMap<String, HashSet<String>>,
}

/// Thread-safe, entry-bounded in-memory API response cache with tag-based invalidation.
#[derive(Clone)]
pub struct ResponseCache {
    inner: Arc<Mutex<CacheInner>>,
    hits: Arc<AtomicU64>,
    misses: Arc<AtomicU64>,
    max_entries: usize,
}

impl Default for ResponseCache {
    fn default() -> Self {
        Self::new(1024)
    }
}

impl ResponseCache {
    /// Creates a new bounded [`ResponseCache`] holding at most `max_entries` items.
    #[must_use]
    pub fn new(max_entries: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(CacheInner::default())),
            hits: Arc::new(AtomicU64::new(0)),
            misses: Arc::new(AtomicU64::new(0)),
            max_entries: max_entries.max(1),
        }
    }

    /// Looks up a non-expired cached response by `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<CachedResponse> {
        let now = now_secs();
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let expired = guard
            .entries
            .get(key)
            .is_some_and(|entry| entry.expires_at_secs <= now);
        if expired {
            guard.entries.remove(key);
            return None;
        }
        guard.entries.get(key).cloned()
    }

    /// Stores `entry` under `key` and indexes it under every tag in `tags`.
    pub fn put(&self, key: String, mut entry: CachedResponse, tags: &[String], ttl: Duration) {
        let now = now_secs();
        entry.cached_at_secs = now;
        entry.expires_at_secs = now.saturating_add(ttl.as_secs());

        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);

        if guard.entries.len() >= self.max_entries && !guard.entries.contains_key(&key) {
            // Prune expired entries first; if still full, evict oldest entry.
            guard.entries.retain(|_, v| v.expires_at_secs > now);
            if guard.entries.len() >= self.max_entries
                && let Some(oldest_key) = guard
                    .entries
                    .iter()
                    .min_by_key(|(_, v)| v.cached_at_secs)
                    .map(|(k, _)| k.clone())
            {
                guard.entries.remove(&oldest_key);
            }
        }

        guard.entries.insert(key.clone(), entry);
        for tag in tags {
            guard
                .tag_index
                .entry(tag.clone())
                .or_default()
                .insert(key.clone());
        }
    }

    /// Invalidates all entries indexed under any tag in `tags`. Returns the count of removed entries.
    pub fn invalidate_tags(&self, tags: &[String]) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut removed = 0usize;
        for tag in tags {
            if let Some(keys) = guard.tag_index.remove(tag) {
                for key in keys {
                    if guard.entries.remove(&key).is_some() {
                        removed += 1;
                    }
                }
            }
        }
        removed
    }

    /// Records a cache hit.
    pub fn record_hit(&self) {
        self.hits.fetch_add(1, Ordering::Relaxed);
    }

    /// Records a cache miss.
    pub fn record_miss(&self) {
        self.misses.fetch_add(1, Ordering::Relaxed);
    }

    /// Returns current hit/miss counters.
    #[must_use]
    pub fn metrics(&self) -> CacheMetrics {
        CacheMetrics {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
        }
    }
}

/// Returns the current Unix timestamp in seconds.
#[must_use]
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
