//! Framework-free primitives for the API optimization middlewares.

pub mod cache;
pub mod circuit_breaker;
pub mod compression;
pub mod etag;
pub mod health;
pub mod minify_json;
pub mod security_headers;

pub use cache::{
    ApiCacheConfig, CacheMetrics, CachedResponse, CachedResponseBytes, DynamicTaggingConfig, ResponseCache,
    build_dynamic_path_tags, is_identifier_segment,
};
pub use circuit_breaker::{
    CircuitBreaker, CircuitBreakerConfig, CircuitScope, CircuitSnapshot, CircuitState,
};
pub use compression::{
    CompressedPayload, CompressionConfig, DEFAULT_MIN_COMPRESSION_SIZE, accepts_gzip,
    compress_gzip_if_smaller,
};
pub use etag::{EtagAlgorithm, compute_etag, etag_matches, etag_matches_header_bytes, etag_matches_headers};
pub use health::{
    ApplicationInfo, CheckResult, CheckStatus, DEFAULT_HEALTH_CACHE_TTL_SECS, HealthCheckConfig,
    HealthChecker, HealthProbe, HealthReport,
};
pub use minify_json::{minify_json, minify_json_with_limits};
pub use security_headers::{ApiSecurityHeadersConfig, security_headers_for};
