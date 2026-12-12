//! API optimization middlewares for Laravel for Rust.
//!
//! Ports of `MinifyJson`, `ApiETag`, `ApiSecurityHeaders`, `ApiResponseCompression`,
//! `ApiPerformanceHeaders`, `ApiResponseCache`, `ApiCircuitBreaker`, and `ApiHealthCheck`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use laravel::axum::body::Body;
use laravel::axum::http::{HeaderName, HeaderValue, StatusCode};
use laravel::http::{Middleware, Next, Request, Response, header};
use laravel_rust_page_speed_core::api::cache::now_secs;
use laravel_rust_page_speed_core::api::{
    ApplicationInfo, CachedResponse, CircuitBreaker, CircuitSnapshot, CircuitState, EtagAlgorithm,
    HealthChecker, ResponseCache, accepts_gzip, build_dynamic_path_tags, compress_gzip_if_smaller,
    compute_etag, etag_matches, minify_json_with_limits, security_headers_for,
};
use laravel_rust_page_speed_core::{is_api_content_type, is_json_content_type, should_skip_path};

use crate::body::{ReadOutcome, read_bounded, rebuild_response, set_content_length};
use crate::config::current_config;

/// Optional response extension carrying the executed database query count for
/// [`ApiPerformanceHeaders`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueryCount(pub usize);

/// Optional request extension identifying the authenticated user for per-user
/// [`ApiResponseCache`] keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheUserId(pub String);

// ---------------------------------------------------------------------------
// MinifyJson
// ---------------------------------------------------------------------------

/// Compacts JSON responses (`application/json`, `application/vnd.api+json`) and passes invalid
/// JSON or non-JSON responses through unchanged.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\MinifyJson`.
#[derive(Clone, Copy, Debug, Default)]
pub struct MinifyJson;

impl Middleware for MinifyJson {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let config = current_config();
        let path = request.path().to_owned();
        let mut response = next.run(request).await;

        if !config.enable || should_skip_path(&path, &config.skip) {
            return Ok(response);
        }

        let is_json = response
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|v| is_json_content_type(v.as_bytes()));
        if !is_json || response.headers().contains_key(header::CONTENT_ENCODING) {
            return Ok(response);
        }

        let (mut parts, body) = std::mem::take(&mut response).into_http().into_parts();
        let bytes = match read_bounded(body, config.max_response_bytes).await? {
            ReadOutcome::Buffered(bytes) => bytes,
            ReadOutcome::Passthrough(passthrough) => {
                return Ok(rebuild_response(parts, passthrough));
            }
        };

        let Ok(text) = std::str::from_utf8(&bytes) else {
            return Ok(rebuild_response(parts, Body::from(bytes)));
        };

        let out = match minify_json_with_limits(text, &config.limits()) {
            Ok(compact) => compact,
            Err(_) => return Ok(rebuild_response(parts, Body::from(bytes))),
        };

        if out.len() != text.len() {
            set_content_length(&mut parts.headers, out.len(), false)?;
        }
        Ok(rebuild_response(parts, Body::from(out)))
    }
}

// ---------------------------------------------------------------------------
// ApiETag
// ---------------------------------------------------------------------------

/// Generates ETags for 2xx GET API responses (`application/json`, `application/xml`,
/// `application/vnd.api+json`) and answers `304 Not Modified` when `If-None-Match` matches.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiETag`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ApiETag;

impl Middleware for ApiETag {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let config = current_config();
        let path = request.path().to_owned();
        let is_get = request.method().as_str().eq_ignore_ascii_case("GET");
        let if_none_match = request
            .headers()
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);

        let mut response = next.run(request).await;

        if !config.enable
            || !is_get
            || should_skip_path(&path, &config.skip)
            || !response.status().is_success()
            || response.headers().contains_key(header::ETAG)
        {
            return Ok(response);
        }

        let is_api = response
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|v| is_api_content_type(v.as_bytes(), false));
        if !is_api {
            return Ok(response);
        }

        let (mut parts, body) = std::mem::take(&mut response).into_http().into_parts();
        let bytes = match read_bounded(body, config.max_response_bytes).await? {
            ReadOutcome::Buffered(bytes) => bytes,
            ReadOutcome::Passthrough(passthrough) => {
                return Ok(rebuild_response(parts, passthrough));
            }
        };

        let etag = compute_etag(&bytes, config.etag_algorithm());
        if let Ok(val) = HeaderValue::from_str(&etag) {
            parts.headers.insert(header::ETAG, val);
        }

        if if_none_match
            .as_deref()
            .is_some_and(|hdr| etag_matches(hdr, &etag))
        {
            parts.status = StatusCode::NOT_MODIFIED;
            parts.headers.remove(header::CONTENT_LENGTH);
            parts.headers.remove(header::CONTENT_TYPE);
            return Ok(rebuild_response(parts, Body::empty()));
        }

        let current_cc = parts
            .headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if current_cc.is_empty() || current_cc == "no-cache, private" {
            let cc = format!("private, max-age={}, must-revalidate", config.api_etag_max_age);
            if let Ok(val) = HeaderValue::from_str(&cc) {
                parts.headers.insert(header::CACHE_CONTROL, val);
            }
        }

        Ok(rebuild_response(parts, Body::from(bytes)))
    }
}

// ---------------------------------------------------------------------------
// ApiSecurityHeaders
// ---------------------------------------------------------------------------

/// Adds protective HTTP security headers to API responses without overriding existing headers.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiSecurityHeaders`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ApiSecurityHeaders;

impl Middleware for ApiSecurityHeaders {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let config = current_config();
        let path = request.path().to_owned();
        let is_https = request.is_secure();

        let mut response = next.run(request).await;

        if !config.enable || should_skip_path(&path, &config.skip) {
            return Ok(response);
        }

        let is_api = response
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|v| is_api_content_type(v.as_bytes(), false));
        if !is_api {
            return Ok(response);
        }

        let sec_cfg = config.security_headers_config();
        for (name, value) in security_headers_for(is_https, &sec_cfg) {
            if let (Ok(hdr_name), Ok(hdr_val)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(&value),
            ) && !response.headers().contains_key(&hdr_name)
            {
                response.headers_mut().insert(hdr_name, hdr_val);
            }
        }

        Ok(response)
    }
}

// ---------------------------------------------------------------------------
// ApiResponseCompression
// ---------------------------------------------------------------------------

/// Compresses eligible API responses with gzip when accepted by the client and smaller than the
/// original payload.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiResponseCompression`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ApiResponseCompression;

impl Middleware for ApiResponseCompression {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let config = current_config();
        let path = request.path().to_owned();
        let accept_encoding = request
            .headers()
            .get(header::ACCEPT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();

        let mut response = next.run(request).await;

        if !config.enable
            || should_skip_path(&path, &config.skip)
            || response.headers().contains_key(header::CONTENT_ENCODING)
            || !accepts_gzip(&accept_encoding)
        {
            return Ok(response);
        }

        let is_api = response
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|v| is_api_content_type(v.as_bytes(), true));
        if !is_api {
            return Ok(response);
        }

        let comp_cfg = config.compression_config();
        if comp_cfg.skip_error_compression && response.status().as_u16() >= 400 {
            return Ok(response);
        }

        let (mut parts, body) = std::mem::take(&mut response).into_http().into_parts();
        let bytes = match read_bounded(body, config.max_response_bytes).await? {
            ReadOutcome::Buffered(bytes) => bytes,
            ReadOutcome::Passthrough(passthrough) => {
                return Ok(rebuild_response(parts, passthrough));
            }
        };

        let Ok(Some(payload)) = compress_gzip_if_smaller(&bytes, &comp_cfg) else {
            return Ok(rebuild_response(parts, Body::from(bytes)));
        };

        parts
            .headers
            .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        set_content_length(&mut parts.headers, payload.compressed_size, true)?;
        parts
            .headers
            .append(header::VARY, HeaderValue::from_static("Accept-Encoding"));

        if comp_cfg.show_metrics {
            if let Ok(v) = HeaderValue::from_str(&payload.original_size.to_string()) {
                parts
                    .headers
                    .insert(HeaderName::from_static("x-original-size"), v);
            }
            if let Ok(v) = HeaderValue::from_str(&payload.compressed_size.to_string()) {
                parts
                    .headers
                    .insert(HeaderName::from_static("x-compressed-size"), v);
            }
            if let Ok(v) = HeaderValue::from_str(&format!("{}%", payload.savings_percent)) {
                parts
                    .headers
                    .insert(HeaderName::from_static("x-compression-savings"), v);
            }
        }

        Ok(rebuild_response(parts, Body::from(payload.bytes)))
    }
}

// ---------------------------------------------------------------------------
// ApiPerformanceHeaders
// ---------------------------------------------------------------------------

static REQUEST_SEQ: AtomicU64 = AtomicU64::new(1);

/// Adds `X-Response-Time`, `X-Request-ID`, and optional `X-Query-Count` / `X-Performance-Warning`
/// headers to API responses without altering the body.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiPerformanceHeaders`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ApiPerformanceHeaders;

impl Middleware for ApiPerformanceHeaders {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let started = Instant::now();
        let config = current_config();
        let path = request.path().to_owned();
        let req_id = generate_request_id();

        let mut response = next.run(request).await;

        if !config.enable || should_skip_path(&path, &config.skip) {
            return Ok(response);
        }

        let is_api = response
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|v| is_api_content_type(v.as_bytes(), false));
        if !is_api {
            return Ok(response);
        }

        let elapsed_ms = (started.elapsed().as_secs_f64() * 100_000.0).round() / 100.0;

        if let Ok(v) = HeaderValue::from_str(&format!("{elapsed_ms}ms")) {
            response
                .headers_mut()
                .insert(HeaderName::from_static("x-response-time"), v);
        }
        if let Ok(v) = HeaderValue::from_str(&req_id) {
            response
                .headers_mut()
                .insert(HeaderName::from_static("x-request-id"), v);
        }

        let mut warnings: Vec<&'static str> = Vec::new();
        if config.api_track_queries
            && let Some(qc) = response.extensions().get::<QueryCount>().copied()
        {
            if let Ok(v) = HeaderValue::from_str(&qc.0.to_string()) {
                response
                    .headers_mut()
                    .insert(HeaderName::from_static("x-query-count"), v);
            }
            if qc.0 > config.api_query_threshold {
                warnings.push("High query count detected");
            }
        }

        if elapsed_ms > config.api_slow_request_threshold as f64 {
            warnings.push("Slow request detected");
        }

        if !warnings.is_empty()
            && let Ok(v) = HeaderValue::from_str(&warnings.join("; "))
        {
            response
                .headers_mut()
                .insert(HeaderName::from_static("x-performance-warning"), v);
        }

        Ok(response)
    }
}

fn generate_request_id() -> String {
    let ts = now_secs();
    let seq = REQUEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let raw = format!("{ts}-{seq}");
    let digest = compute_etag(raw.as_bytes(), EtagAlgorithm::Sha256);
    let hex_part = digest.trim_matches('"');
    let short = &hex_part[..8.min(hex_part.len())];
    format!("{ts}-{short}")
}

// ---------------------------------------------------------------------------
// ApiResponseCache
// ---------------------------------------------------------------------------

/// Caches eligible GET API responses in a bounded in-memory [`ResponseCache`] with dynamic path
/// tagging and invalidation on mutating HTTP verbs (`POST`, `PUT`, `PATCH`, `DELETE`).
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiResponseCache`.
#[derive(Clone)]
pub struct ApiResponseCache {
    store: ResponseCache,
}

impl Default for ApiResponseCache {
    fn default() -> Self {
        Self::new(ResponseCache::default())
    }
}

impl ApiResponseCache {
    /// Creates an [`ApiResponseCache`] middleware backed by `store`.
    #[must_use]
    pub fn new(store: ResponseCache) -> Self {
        Self { store }
    }

    /// Returns a handle to the underlying [`ResponseCache`].
    #[must_use]
    pub fn store(&self) -> &ResponseCache {
        &self.store
    }
}

impl Middleware for ApiResponseCache {
    fn handle(&self, request: Request, next: Next) -> impl Future<Output = laravel::Result<Response>> + Send {
        let store = self.store.clone();
        async move {
            let config = current_config();
            let cache_cfg = config.cache_config();
            if !config.enable || !cache_cfg.enabled {
                return Ok(next.run(request).await);
            }

            let method = request.method().as_str().to_ascii_uppercase();
            let path = request.path().to_owned();
            let tags = build_dynamic_path_tags(&path, &cache_cfg.dynamic_tagging);

            if method != "GET" {
                let response = next.run(request).await;
                if cache_cfg
                    .purge_methods
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case(&method))
                {
                    store.invalidate_tags(&tags);
                }
                return Ok(response);
            }

            if should_skip_path(&path, &config.skip) {
                return Ok(next.run(request).await);
            }

            let has_auth = request.headers().contains_key(header::AUTHORIZATION);
            if has_auth && !cache_cfg.cache_authenticated {
                return Ok(next.run(request).await);
            }

            let cache_key = build_cache_key(&request, &cache_cfg);

            if let Some(cached) = store.get(&cache_key) {
                if cache_cfg.track_metrics {
                    store.record_hit();
                }
                return Ok(response_from_cache(cached));
            }

            if cache_cfg.track_metrics {
                store.record_miss();
            }

            let mut response = next.run(request).await;
            if !response.status().is_success() {
                return Ok(response);
            }

            let cacheable_ct = response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|ct| {
                    let essence = ct.split(';').next().unwrap_or(ct).trim();
                    cache_cfg
                        .cacheable_content_types
                        .iter()
                        .any(|allowed| allowed.eq_ignore_ascii_case(essence))
                });
            if !cacheable_ct {
                return Ok(response);
            }

            let (mut parts, body) = std::mem::take(&mut response).into_http().into_parts();
            let bytes = match read_bounded(body, config.max_response_bytes).await? {
                ReadOutcome::Buffered(bytes) => bytes,
                ReadOutcome::Passthrough(passthrough) => {
                    return Ok(rebuild_response(parts, passthrough));
                }
            };

            let mut saved_headers = Vec::new();
            for hdr_name in [
                header::CONTENT_TYPE,
                header::CONTENT_ENCODING,
                header::ETAG,
                header::LAST_MODIFIED,
            ] {
                if let Some(val) = parts.headers.get(&hdr_name)
                    && let Ok(s) = val.to_str()
                {
                    saved_headers.push((hdr_name.as_str().to_owned(), s.to_owned()));
                }
            }

            store.put(
                cache_key,
                CachedResponse {
                    body: bytes.clone(),
                    status: parts.status.as_u16(),
                    headers: saved_headers,
                    cached_at_secs: 0,
                    expires_at_secs: 0,
                },
                &tags,
                Duration::from_secs(cache_cfg.ttl_seconds),
            );

            parts.headers.insert(
                HeaderName::from_static("x-cache-status"),
                HeaderValue::from_static("MISS"),
            );

            Ok(rebuild_response(parts, Body::from(bytes)))
        }
    }
}

fn build_cache_key(request: &Request, cfg: &laravel_rust_page_speed_core::api::ApiCacheConfig) -> String {
    let mut raw = String::new();
    raw.push_str(request.uri().path_and_query().map_or("/", |pq| pq.as_str()));

    if cfg.per_user {
        if let Some(user) = request.extension::<CacheUserId>() {
            raw.push_str(":user:");
            raw.push_str(&user.0);
        } else {
            raw.push_str(":guest");
        }
    }

    for hdr in &cfg.vary_headers {
        if let Ok(name) = HeaderName::from_bytes(hdr.as_bytes())
            && let Some(val) = request.headers().get(&name)
            && let Ok(s) = val.to_str()
        {
            raw.push(':');
            raw.push_str(hdr);
            raw.push(':');
            raw.push_str(s);
        }
    }

    let hash = compute_etag(raw.as_bytes(), EtagAlgorithm::Sha256);
    format!("laravel_page_speed:api:{}", hash.trim_matches('"'))
}

fn response_from_cache(cached: CachedResponse) -> Response {
    let status = StatusCode::from_u16(cached.status).unwrap_or(StatusCode::OK);
    let mut http_res = laravel::axum::http::Response::new(Body::from(cached.body));
    *http_res.status_mut() = status;

    for (k, v) in &cached.headers {
        if let (Ok(name), Ok(val)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) {
            http_res.headers_mut().insert(name, val);
        }
    }

    http_res.headers_mut().insert(
        HeaderName::from_static("x-cache-status"),
        HeaderValue::from_static("HIT"),
    );
    if let Ok(v) = HeaderValue::from_str(&cached.cached_at_secs.to_string()) {
        http_res
            .headers_mut()
            .insert(HeaderName::from_static("x-cache-time"), v);
    }
    let age = now_secs().saturating_sub(cached.cached_at_secs);
    if let Ok(v) = HeaderValue::from_str(&age.to_string()) {
        http_res.headers_mut().insert(header::AGE, v);
    }

    Response::from_http(http_res)
}

// ---------------------------------------------------------------------------
// ApiCircuitBreaker
// ---------------------------------------------------------------------------

/// Custom fallback response builder invoked when an [`ApiCircuitBreaker`] circuit is open.
pub type FallbackBuilder = Arc<dyn Fn(&CircuitSnapshot) -> serde_json::Value + Send + Sync>;

/// Circuit breaker middleware protecting API endpoints from cascading failures.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiCircuitBreaker`.
#[derive(Clone)]
pub struct ApiCircuitBreaker {
    breaker: CircuitBreaker,
    fallback: Option<FallbackBuilder>,
}

impl ApiCircuitBreaker {
    /// Creates an [`ApiCircuitBreaker`] backed by `breaker`.
    #[must_use]
    pub fn new(breaker: CircuitBreaker) -> Self {
        Self {
            breaker,
            fallback: None,
        }
    }

    /// Sets a custom JSON fallback builder for open circuits.
    #[must_use]
    pub fn with_fallback(
        mut self,
        fallback: impl Fn(&CircuitSnapshot) -> serde_json::Value + Send + Sync + 'static,
    ) -> Self {
        self.fallback = Some(Arc::new(fallback));
        self
    }

    /// Returns a reference to the underlying [`CircuitBreaker`].
    #[must_use]
    pub fn breaker(&self) -> &CircuitBreaker {
        &self.breaker
    }
}

impl Middleware for ApiCircuitBreaker {
    fn handle(&self, request: Request, next: Next) -> impl Future<Output = laravel::Result<Response>> + Send {
        let breaker = self.breaker.clone();
        let fallback = self.fallback.clone();
        async move {
            let config = current_config();
            if !config.enable || (!breaker.config().enabled && !config.api_circuit_breaker_enabled) {
                return Ok(next.run(request).await);
            }

            let method = request.method().as_str().to_owned();
            let path = request.path().to_owned();
            let circuit_id = breaker.circuit_id(&method, &path, None);
            let snapshot = breaker.evaluate(&circuit_id, None);

            if snapshot.state == CircuitState::Open {
                let payload = match &fallback {
                    Some(cb) => cb(&snapshot),
                    None => breaker.fallback_json(&snapshot),
                };
                let body = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
                let status = StatusCode::from_u16(breaker.config().fallback_status_code)
                    .unwrap_or(StatusCode::SERVICE_UNAVAILABLE);
                let mut http_res = laravel::axum::http::Response::new(Body::from(body));
                *http_res.status_mut() = status;
                http_res
                    .headers_mut()
                    .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
                http_res.headers_mut().insert(
                    HeaderName::from_static("x-circuit-breaker-state"),
                    HeaderValue::from_static("open"),
                );
                if let Ok(v) = HeaderValue::from_str(&snapshot.retry_after_secs.to_string()) {
                    http_res.headers_mut().insert(header::RETRY_AFTER, v);
                }
                return Ok(Response::from_http(http_res));
            }

            let was_half_open = snapshot.state == CircuitState::HalfOpen;
            let started = Instant::now();
            let mut response = next.run(request).await;
            let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

            if breaker.is_failure(response.status().as_u16(), elapsed_ms) {
                breaker.record_failure(&circuit_id, was_half_open, None);
            } else {
                breaker.record_success(&circuit_id, was_half_open, None);
            }

            response.headers_mut().insert(
                HeaderName::from_static("x-circuit-breaker-state"),
                HeaderValue::from_static(snapshot.state.as_str()),
            );
            if let Ok(v) = HeaderValue::from_str(&circuit_id) {
                response
                    .headers_mut()
                    .insert(HeaderName::from_static("x-circuit-breaker-id"), v);
            }

            Ok(response)
        }
    }
}

// ---------------------------------------------------------------------------
// ApiHealthCheck
// ---------------------------------------------------------------------------

/// Intercepts the configured health check endpoint (default `/health`) and serves a JSON health
/// report with HTTP `200` (healthy) or `503` (unhealthy).
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiHealthCheck`.
#[derive(Clone)]
pub struct ApiHealthCheck {
    checker: HealthChecker,
}

impl ApiHealthCheck {
    /// Creates an [`ApiHealthCheck`] middleware backed by `checker`.
    #[must_use]
    pub fn new(checker: HealthChecker) -> Self {
        Self { checker }
    }

    /// Creates an [`ApiHealthCheck`] from the active [`PageSpeedConfig`](crate::PageSpeedConfig)
    /// and application metadata.
    #[must_use]
    pub fn from_app_info(app_info: ApplicationInfo) -> Self {
        let cfg = current_config().health_check_config(app_info);
        Self::new(HealthChecker::new(cfg))
    }
}

impl Middleware for ApiHealthCheck {
    fn handle(&self, request: Request, next: Next) -> impl Future<Output = laravel::Result<Response>> + Send {
        let checker = self.checker.clone();
        async move {
            if !checker.matches_endpoint(request.path()) {
                return Ok(next.run(request).await);
            }

            let report = checker.run();
            let status = StatusCode::from_u16(report.status_code).unwrap_or(StatusCode::OK);
            let body = serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_owned());
            let mut http_res = laravel::axum::http::Response::new(Body::from(body));
            *http_res.status_mut() = status;
            http_res
                .headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
            Ok(Response::from_http(http_res))
        }
    }
}
