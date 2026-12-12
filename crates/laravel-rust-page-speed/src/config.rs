//! Configuration section for `laravel-rust-page-speed`.
//!
//! Mirrors PHP's `config/laravel-page-speed.php` keys, defaults, and environment variable names,
//! plus `max_response_bytes` to bound in-memory middleware buffering.

use laravel::config::Section;
use laravel_rust_page_speed_core::api::{
    ApiCacheConfig, ApiSecurityHeadersConfig, ApplicationInfo, CircuitBreakerConfig, CircuitScope,
    CompressionConfig, DynamicTaggingConfig, EtagAlgorithm, HealthCheckConfig,
};
use laravel_rust_page_speed_core::{DEFAULT_MAX_INPUT_BYTES, Limits, default_skip_patterns};

/// Default maximum HTTP response size in bytes buffered by middleware (2 MiB).
pub const DEFAULT_MAX_RESPONSE_BYTES: u64 = DEFAULT_MAX_INPUT_BYTES as u64;

/// Package configuration section (`laravel-page-speed` in PHP).
///
/// ```
/// use laravel_rust_page_speed::PageSpeedConfig;
///
/// let cfg = PageSpeedConfig::default();
/// assert!(cfg.enable);
/// assert!(cfg.skip.iter().any(|p| p == "_debugbar/*"));
/// assert_eq!(cfg.api_etag_algorithm, "md5");
/// ```
#[derive(Clone, Debug, Section)]
pub struct PageSpeedConfig {
    /// Master enable switch (`laravel-page-speed.enable`, `LARAVEL_PAGE_SPEED_ENABLE`).
    #[env("LARAVEL_PAGE_SPEED_ENABLE", default = true)]
    pub enable: bool,

    /// Route wildcard patterns to skip (`laravel-page-speed.skip`, `LARAVEL_PAGE_SPEED_SKIP`).
    #[env("LARAVEL_PAGE_SPEED_SKIP", separator = ",", default = default_skip_patterns())]
    pub skip: Vec<String>,

    /// Maximum exact response body size in bytes to buffer (`LARAVEL_PAGE_SPEED_MAX_RESPONSE_BYTES`).
    ///
    /// Responses without an exact size hint (such as streamed responses) or larger than this limit
    /// pass through untouched without buffering.
    #[env("LARAVEL_PAGE_SPEED_MAX_RESPONSE_BYTES", default = DEFAULT_MAX_RESPONSE_BYTES)]
    pub max_response_bytes: u64,

    /// Minimum API response size in bytes to compress (`api.min_compression_size`, `API_MIN_COMPRESSION_SIZE`).
    #[env("API_MIN_COMPRESSION_SIZE", default = 1024usize)]
    pub api_min_compression_size: usize,

    /// Add `X-Original-Size`, `X-Compressed-Size`, and `X-Compression-Savings` headers (`API_SHOW_COMPRESSION_METRICS`).
    #[env("API_SHOW_COMPRESSION_METRICS", default = false)]
    pub api_show_compression_metrics: bool,

    /// Skip compressing 4xx/5xx API responses (`API_SKIP_ERROR_COMPRESSION`).
    #[env("API_SKIP_ERROR_COMPRESSION", default = false)]
    pub api_skip_error_compression: bool,

    /// Emit `X-Query-Count` when a request attaches [`QueryCount`](crate::QueryCount) (`API_TRACK_QUERIES`).
    #[env("API_TRACK_QUERIES", default = false)]
    pub api_track_queries: bool,

    /// Query count warning threshold (`API_QUERY_THRESHOLD`).
    #[env("API_QUERY_THRESHOLD", default = 20usize)]
    pub api_query_threshold: usize,

    /// Slow request warning threshold in milliseconds (`API_SLOW_REQUEST_THRESHOLD`).
    #[env("API_SLOW_REQUEST_THRESHOLD", default = 1000u64)]
    pub api_slow_request_threshold: u64,

    /// ETag hash algorithm: `md5`, `sha1`, or `sha256` (`API_ETAG_ALGORITHM`).
    #[env("API_ETAG_ALGORITHM", default = "md5")]
    pub api_etag_algorithm: String,

    /// Default `Cache-Control` max-age in seconds for ETag responses (`API_ETAG_MAX_AGE`).
    #[env("API_ETAG_MAX_AGE", default = 300u64)]
    pub api_etag_max_age: u64,

    /// `Referrer-Policy` header value (`API_REFERRER_POLICY`).
    #[env("API_REFERRER_POLICY", default = "strict-origin-when-cross-origin")]
    pub api_referrer_policy: String,

    /// HSTS `max-age` in seconds (`API_HSTS_MAX_AGE`).
    #[env("API_HSTS_MAX_AGE", default = 31_536_000u64)]
    pub api_hsts_max_age: u64,

    /// Append `; includeSubDomains` to HSTS (`API_HSTS_INCLUDE_SUBDOMAINS`).
    #[env("API_HSTS_INCLUDE_SUBDOMAINS", default = false)]
    pub api_hsts_include_subdomains: bool,

    /// `Content-Security-Policy` header value for API responses (`API_CSP`).
    #[env("API_CSP", default = "default-src 'none'; frame-ancestors 'none'")]
    pub api_content_security_policy: String,

    /// `Permissions-Policy` header value (`API_PERMISSIONS_POLICY`).
    #[env(
        "API_PERMISSIONS_POLICY",
        default = "geolocation=(), microphone=(), camera=()"
    )]
    pub api_permissions_policy: String,

    /// Enable API response caching (`API_CACHE_ENABLED`).
    #[env("API_CACHE_ENABLED", default = false)]
    pub api_cache_enabled: bool,

    /// API cache TTL in seconds (`API_CACHE_TTL`).
    #[env("API_CACHE_TTL", default = 300u64)]
    pub api_cache_ttl: u64,

    /// Partition API cache entries per user (`API_CACHE_PER_USER`).
    #[env("API_CACHE_PER_USER", default = false)]
    pub api_cache_per_user: bool,

    /// Allow caching requests with an `Authorization` header (`API_CACHE_AUTHENTICATED`).
    #[env("API_CACHE_AUTHENTICATED", default = false)]
    pub api_cache_authenticated: bool,

    /// Track API cache hit/miss counters (`API_CACHE_TRACK_METRICS`).
    #[env("API_CACHE_TRACK_METRICS", default = true)]
    pub api_cache_track_metrics: bool,

    /// Request header names included in API cache keys (`API_CACHE_VARY_HEADERS`).
    #[env("API_CACHE_VARY_HEADERS", separator = ",", default = vec![])]
    pub api_cache_vary_headers: Vec<String>,

    /// Enable dynamic path tagging (`API_CACHE_DYNAMIC_TAGS`).
    #[env("API_CACHE_DYNAMIC_TAGS", default = true)]
    pub api_cache_dynamic_tags: bool,

    /// Health check endpoint path (`API_HEALTH_ENDPOINT`).
    #[env("API_HEALTH_ENDPOINT", default = "/health")]
    pub api_health_endpoint: String,

    /// Cache health check results for 10 seconds (`API_HEALTH_CACHE_RESULTS`).
    #[env("API_HEALTH_CACHE_RESULTS", default = true)]
    pub api_health_cache_results: bool,

    /// Include application metadata in health check JSON (`API_HEALTH_INCLUDE_APP_INFO`).
    #[env("API_HEALTH_INCLUDE_APP_INFO", default = true)]
    pub api_health_include_app_info: bool,

    /// Enable API circuit breaker (`API_CIRCUIT_BREAKER_ENABLED`).
    #[env("API_CIRCUIT_BREAKER_ENABLED", default = false)]
    pub api_circuit_breaker_enabled: bool,

    /// Consecutive failures before opening circuit (`API_CIRCUIT_BREAKER_THRESHOLD`).
    #[env("API_CIRCUIT_BREAKER_THRESHOLD", default = 5u32)]
    pub api_circuit_breaker_threshold: u32,

    /// Seconds before open circuit moves to half-open (`API_CIRCUIT_BREAKER_TIMEOUT`).
    #[env("API_CIRCUIT_BREAKER_TIMEOUT", default = 60u64)]
    pub api_circuit_breaker_timeout: u64,

    /// Circuit scope: `endpoint`, `route`, or `path` (`API_CIRCUIT_BREAKER_SCOPE`).
    #[env("API_CIRCUIT_BREAKER_SCOPE", default = "endpoint")]
    pub api_circuit_breaker_scope: String,

    /// Slow request failure threshold in milliseconds (`API_CIRCUIT_BREAKER_SLOW_MS`).
    #[env("API_CIRCUIT_BREAKER_SLOW_MS", default = 5000u64)]
    pub api_circuit_breaker_slow_ms: u64,

    /// HTTP status returned when circuit is open (`API_CIRCUIT_BREAKER_FALLBACK_CODE`).
    #[env("API_CIRCUIT_BREAKER_FALLBACK_CODE", default = 503u16)]
    pub api_circuit_breaker_fallback_code: u16,
}

impl PageSpeedConfig {
    /// Returns [`Limits`] derived from [`Self::max_response_bytes`].
    #[must_use]
    pub fn limits(&self) -> Limits {
        Limits::new(usize::try_from(self.max_response_bytes).unwrap_or(usize::MAX))
    }

    /// Returns the configured [`EtagAlgorithm`].
    #[must_use]
    pub fn etag_algorithm(&self) -> EtagAlgorithm {
        EtagAlgorithm::from_config_str(&self.api_etag_algorithm)
    }

    /// Returns [`ApiSecurityHeadersConfig`] derived from this config.
    #[must_use]
    pub fn security_headers_config(&self) -> ApiSecurityHeadersConfig {
        let mut cfg = ApiSecurityHeadersConfig::default();
        cfg.referrer_policy = self.api_referrer_policy.clone();
        cfg.hsts_max_age = self.api_hsts_max_age;
        cfg.hsts_include_subdomains = self.api_hsts_include_subdomains;
        cfg.content_security_policy = self.api_content_security_policy.clone();
        cfg.permissions_policy = self.api_permissions_policy.clone();
        cfg
    }

    /// Returns [`CompressionConfig`] derived from this config.
    #[must_use]
    pub fn compression_config(&self) -> CompressionConfig {
        let mut cfg = CompressionConfig::default();
        cfg.min_size = self.api_min_compression_size;
        cfg.show_metrics = self.api_show_compression_metrics;
        cfg.skip_error_compression = self.api_skip_error_compression;
        cfg
    }

    /// Returns [`ApiCacheConfig`] derived from this config.
    #[must_use]
    pub fn cache_config(&self) -> ApiCacheConfig {
        let mut tagging = DynamicTaggingConfig::default();
        tagging.enabled = self.api_cache_dynamic_tags;

        let mut cfg = ApiCacheConfig::default();
        cfg.enabled = self.api_cache_enabled;
        cfg.ttl_seconds = self.api_cache_ttl;
        cfg.per_user = self.api_cache_per_user;
        cfg.cache_authenticated = self.api_cache_authenticated;
        cfg.track_metrics = self.api_cache_track_metrics;
        cfg.vary_headers = self.api_cache_vary_headers.clone();
        cfg.dynamic_tagging = tagging;
        cfg
    }

    /// Returns [`CircuitBreakerConfig`] derived from this config.
    #[must_use]
    pub fn circuit_breaker_config(&self) -> CircuitBreakerConfig {
        let mut cfg = CircuitBreakerConfig::default();
        cfg.enabled = self.api_circuit_breaker_enabled;
        cfg.failure_threshold = self.api_circuit_breaker_threshold;
        cfg.timeout_seconds = self.api_circuit_breaker_timeout;
        cfg.scope = CircuitScope::from_config_str(&self.api_circuit_breaker_scope);
        cfg.slow_threshold_ms = self.api_circuit_breaker_slow_ms;
        cfg.fallback_status_code = self.api_circuit_breaker_fallback_code;
        cfg
    }

    /// Returns [`HealthCheckConfig`] derived from this config.
    #[must_use]
    pub fn health_check_config(&self, app_info: ApplicationInfo) -> HealthCheckConfig {
        let mut cfg = HealthCheckConfig::default();
        cfg.endpoint = self.api_health_endpoint.clone();
        cfg.cache_results = self.api_health_cache_results;
        cfg.include_app_info = self.api_health_include_app_info;
        cfg.application = app_info;
        cfg
    }
}

/// Reads the current request's [`PageSpeedConfig`] from Laravel's context, falling back to
/// defaults when called outside an application context.
pub(crate) fn current_config() -> PageSpeedConfig {
    laravel::context::Context::current()
        .map(|_| laravel::config())
        .and_then(|cfg| cfg.get::<PageSpeedConfig>().cloned())
        .unwrap_or_default()
}

/// Returns `true` when `app.debug` is enabled in the active Laravel context.
pub(crate) fn is_app_debug() -> bool {
    laravel::context::Context::current()
        .map(|_| laravel::config().app.debug)
        .unwrap_or(false)
}
