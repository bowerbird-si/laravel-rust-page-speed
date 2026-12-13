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

/// A cached HTTP API response with byte-exact header values for middleware replay.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CachedResponseBytes {
    /// Response body bytes.
    pub body: Vec<u8>,
    /// HTTP status code.
    pub status: u16,
    /// Preserved response headers as name and raw value pairs.
    pub headers: Vec<(String, Vec<u8>)>,
    /// Unix epoch timestamp in seconds when cached.
    pub cached_at_secs: u64,
    /// Expiration instant as Unix epoch seconds.
    pub expires_at_secs: u64,
}

impl CachedResponseBytes {
    /// Creates a response entry for the PHP `ApiResponseCache` equivalent.
    ///
    /// ```
    /// use laravel_rust_page_speed_core::api::CachedResponseBytes;
    ///
    /// let entry = CachedResponseBytes::new(b"{}".to_vec(), 200, vec![]);
    /// assert_eq!(entry.status, 200);
    /// ```
    #[must_use]
    pub fn new(body: Vec<u8>, status: u16, headers: Vec<(String, Vec<u8>)>) -> Self {
        Self {
            body,
            status,
            headers,
            cached_at_secs: 0,
            expires_at_secs: 0,
        }
    }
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
    entries: HashMap<String, CachedResponseBytes>,
    tag_index: HashMap<String, HashSet<String>>,
    key_tags: HashMap<String, Vec<String>>,
}

impl CacheInner {
    /// Removes `key` from `entries` and cleans up every reverse tag-index membership so expired,
    /// evicted, overwritten, or invalidated keys never leak tag-index memory.
    fn remove_key(&mut self, key: &str) -> bool {
        let existed = self.entries.remove(key).is_some();
        if let Some(tags) = self.key_tags.remove(key) {
            for tag in tags {
                if let Some(bucket) = self.tag_index.get_mut(&tag) {
                    bucket.remove(key);
                    if bucket.is_empty() {
                        self.tag_index.remove(&tag);
                    }
                }
            }
        }
        existed
    }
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
    ///
    /// This string view includes UTF-8 header values. Use [`Self::get_bytes`] for all values.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<CachedResponse> {
        self.get_bytes(key).map(|entry| CachedResponse {
            body: entry.body,
            status: entry.status,
            headers: entry
                .headers
                .into_iter()
                .filter_map(|(name, value)| String::from_utf8(value).ok().map(|value| (name, value)))
                .collect(),
            cached_at_secs: entry.cached_at_secs,
            expires_at_secs: entry.expires_at_secs,
        })
    }

    /// Looks up a non-expired response with byte-exact headers for `ApiResponseCache` replay.
    #[must_use]
    pub fn get_bytes(&self, key: &str) -> Option<CachedResponseBytes> {
        let now = now_secs();
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let expired = guard
            .entries
            .get(key)
            .is_some_and(|entry| entry.expires_at_secs <= now);
        if expired {
            guard.remove_key(key);
            return None;
        }
        guard.entries.get(key).cloned()
    }

    /// Stores `entry` under `key` and indexes it under every tag in `tags`.
    pub fn put(&self, key: String, entry: CachedResponse, tags: &[String], ttl: Duration) {
        let headers = entry
            .headers
            .into_iter()
            .map(|(name, value)| (name, value.into_bytes()))
            .collect();
        self.put_bytes(
            key,
            CachedResponseBytes::new(entry.body, entry.status, headers),
            tags,
            ttl,
        );
    }

    /// Stores an `ApiResponseCache` entry with byte-exact headers and indexes it under `tags`.
    pub fn put_bytes(&self, key: String, mut entry: CachedResponseBytes, tags: &[String], ttl: Duration) {
        let now = now_secs();
        entry.cached_at_secs = now;
        entry.expires_at_secs = now.saturating_add(ttl.as_secs());

        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);

        // If overwriting an existing key, clean up its previous tag memberships first.
        if guard.entries.contains_key(&key) {
            guard.remove_key(&key);
        }

        if guard.entries.len() >= self.max_entries {
            // Prune expired entries first (with full tag-index cleanup).
            let expired_keys: Vec<String> = guard
                .entries
                .iter()
                .filter(|(_, v)| v.expires_at_secs <= now)
                .map(|(k, _)| k.clone())
                .collect();
            for expired_key in expired_keys {
                guard.remove_key(&expired_key);
            }

            // If still full, evict the oldest entry (with full tag-index cleanup).
            if guard.entries.len() >= self.max_entries
                && let Some(oldest_key) = guard
                    .entries
                    .iter()
                    .min_by_key(|(_, v)| v.cached_at_secs)
                    .map(|(k, _)| k.clone())
            {
                guard.remove_key(&oldest_key);
            }
        }

        let mut unique_tags = Vec::with_capacity(tags.len());
        let mut seen = HashSet::with_capacity(tags.len());
        for tag in tags {
            if seen.insert(tag.as_str()) {
                unique_tags.push(tag.clone());
                guard
                    .tag_index
                    .entry(tag.clone())
                    .or_default()
                    .insert(key.clone());
            }
        }
        guard.key_tags.insert(key.clone(), unique_tags);
        guard.entries.insert(key, entry);
    }

    /// Invalidates all entries indexed under any tag in `tags` and removes their memberships from
    /// every other tag bucket. Returns the count of removed entries.
    pub fn invalidate_tags(&self, tags: &[String]) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut keys_to_remove: Vec<String> = Vec::new();
        for tag in tags {
            if let Some(keys) = guard.tag_index.get(tag) {
                keys_to_remove.extend(keys.iter().cloned());
            }
        }
        let mut removed = 0usize;
        for key in keys_to_remove {
            if guard.remove_key(&key) {
                removed += 1;
            }
        }
        removed
    }

    /// Returns the number of currently stored entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .len()
    }

    /// Returns `true` if no entries are stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the number of active non-empty tag buckets in the tag index.
    #[must_use]
    pub fn tag_index_len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .tag_index
            .len()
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
