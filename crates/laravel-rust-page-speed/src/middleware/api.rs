//! API optimization middlewares for Laravel for Rust.
//!
//! Ports of `MinifyJson`, `ApiETag`, `ApiSecurityHeaders`, `ApiResponseCompression`,
//! `ApiPerformanceHeaders`, `ApiResponseCache`, `ApiCircuitBreaker`, and `ApiHealthCheck`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use laravel::axum::body::Body;
use laravel::axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use laravel::http::{Middleware, Next, Request, Response, header};
use laravel_rust_page_speed_core::api::cache::now_secs;
use laravel_rust_page_speed_core::api::{
    ApplicationInfo, CachedResponseBytes, CircuitBreaker, CircuitBreakerConfig, CircuitSnapshot,
    CircuitState, EtagAlgorithm, HealthChecker, ResponseCache, accepts_gzip, build_dynamic_path_tags,
    compress_gzip_if_smaller, compute_etag, etag_matches_header_bytes, minify_json_with_limits,
    security_headers_for,
};
use laravel_rust_page_speed_core::{
    cache_control_directive_is_zero, cache_control_directive_u64, cache_control_has_directive,
    is_api_content_type, is_api_transform_eligible, is_json_content_type, should_skip_path,
};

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

/// Optional request extension supplying the logical route name for [`ApiCircuitBreaker`] when
/// [`CircuitScope::Route`](laravel_rust_page_speed_core::api::CircuitScope::Route) is configured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteName(pub String);

// ---------------------------------------------------------------------------
// MinifyJson
// ---------------------------------------------------------------------------

/// Compacts JSON responses (`application/json`, `application/vnd.api+json`) and passes invalid
/// JSON or non-JSON responses through unchanged.
///
/// Preserves numeric tokens verbatim and skips responses carrying validators, digests, downloads,
/// partial content, non-identity encodings, or `Cache-Control: no-transform`.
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

        if !is_api_transform_eligible(response.status().as_u16(), response.headers()) {
            return Ok(response);
        }

        let is_json = response
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|v| is_json_content_type(v.as_bytes()));
        if !is_json {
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

/// Generates ETags for complete 2xx GET API responses (`application/json`, `application/xml`,
/// `application/vnd.api+json`) and answers `304 Not Modified` when `If-None-Match` matches.
///
/// Preserves any existing `Cache-Control` header (only setting a default policy when absent).
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiETag`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ApiETag;

impl Middleware for ApiETag {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let config = current_config();
        let path = request.path().to_owned();
        let is_get = request.method().as_str().eq_ignore_ascii_case("GET");
        let if_none_match_values: Vec<HeaderValue> = request
            .headers()
            .get_all(header::IF_NONE_MATCH)
            .iter()
            .cloned()
            .collect();

        let mut response = next.run(request).await;

        let status = response.status().as_u16();
        if !config.enable
            || !is_get
            || should_skip_path(&path, &config.skip)
            || !response.status().is_success()
            || matches!(status, 204..=206)
            || response.headers().contains_key(header::ETAG)
            || response.headers().contains_key(header::CONTENT_RANGE)
            || response.headers().contains_key(header::TRAILER)
            || response.headers().contains_key(header::TRANSFER_ENCODING)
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

        if etag_matches_header_bytes(
            if_none_match_values.iter().map(HeaderValue::as_bytes),
            etag.as_bytes(),
        ) {
            parts.status = StatusCode::NOT_MODIFIED;
            parts.headers.remove(header::CONTENT_LENGTH);
            parts.headers.remove(header::CONTENT_TYPE);
            return Ok(rebuild_response(parts, Body::empty()));
        }

        // Only add a default Cache-Control policy when none was explicitly set by the application.
        if !parts.headers.contains_key(header::CACHE_CONTROL) {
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
/// Skips responses carrying validators, digests, downloads, partial content, `Set-Cookie`,
/// `Cache-Control: no-transform`, or credentialed requests (`Authorization`, `Cookie`,
/// `Proxy-Authorization`) unless the response explicitly carries `Cache-Control: public`.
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
            .get_all(header::ACCEPT_ENCODING)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect::<Vec<_>>()
            .join(", ");
        let request_has_credentials = has_credential_headers(request.headers());

        let mut response = next.run(request).await;

        if !config.enable
            || should_skip_path(&path, &config.skip)
            || !accepts_gzip(&accept_encoding)
            || !is_api_transform_eligible(response.status().as_u16(), response.headers())
            || response.headers().contains_key(header::SET_COOKIE)
        {
            return Ok(response);
        }

        // BREACH defense: do not compress responses to credentialed requests unless explicitly
        // marked `Cache-Control: public`.
        if request_has_credentials && !header_map_has_cc_directive(response.headers(), b"public") {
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

/// Caches eligible `200 OK` GET API responses in a bounded in-memory [`ResponseCache`] with
/// origin/user/variant isolation, RFC 9111 cache-policy enforcement, dynamic path tagging, and
/// invalidation on mutating HTTP verbs (`POST`, `PUT`, `PATCH`, `DELETE`).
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

            // Respect client cache-bypass directives.
            if request_disallows_cache(request.headers()) {
                return Ok(next.run(request).await);
            }

            // Credential and per-user isolation:
            // - Detect `Authorization`, `Cookie`, and `Proxy-Authorization`.
            // - Never cache credentialed requests unless BOTH `cache_authenticated` AND `per_user`
            //   are enabled and a concrete `CacheUserId` is attached.
            // - When `per_user` is enabled, bypass caching whenever `CacheUserId` is absent so
            //   unattributed sessions never share a common guest cache entry.
            let has_creds = has_credential_headers(request.headers());
            let user_id = request.extension::<CacheUserId>().map(|u| u.0.clone());

            if has_creds && (!cache_cfg.cache_authenticated || !cache_cfg.per_user || user_id.is_none()) {
                return Ok(next.run(request).await);
            }
            if cache_cfg.per_user && user_id.is_none() {
                return Ok(next.run(request).await);
            }

            let is_isolated_per_user = cache_cfg.per_user && user_id.is_some();
            let cache_key = build_cache_key(&request, &cache_cfg, user_id.as_deref());

            if let Some(cached) = store.get_bytes(&cache_key) {
                if cache_cfg.track_metrics {
                    store.record_hit();
                }
                return Ok(response_from_cache(cached));
            }

            if cache_cfg.track_metrics {
                store.record_miss();
            }

            let mut response = next.run(request).await;
            if response.status() != StatusCode::OK {
                return Ok(response);
            }

            if !response_is_cacheable(response.headers(), &cache_cfg, is_isolated_per_user) {
                return Ok(response);
            }

            let (mut parts, body) = std::mem::take(&mut response).into_http().into_parts();
            let bytes = match read_bounded(body, config.max_response_bytes).await? {
                ReadOutcome::Buffered(bytes) => bytes,
                ReadOutcome::Passthrough(passthrough) => {
                    return Ok(rebuild_response(parts, passthrough));
                }
            };

            let effective_ttl =
                effective_cache_ttl(&parts.headers, cache_cfg.ttl_seconds, is_isolated_per_user);
            if effective_ttl == 0 {
                return Ok(rebuild_response(parts, Body::from(bytes)));
            }

            let saved_headers = collect_cacheable_headers(&parts.headers);

            store.put_bytes(
                cache_key,
                CachedResponseBytes::new(bytes.clone(), parts.status.as_u16(), saved_headers),
                &tags,
                Duration::from_secs(effective_ttl),
            );

            parts.headers.insert(
                HeaderName::from_static("x-cache-status"),
                HeaderValue::from_static("MISS"),
            );

            Ok(rebuild_response(parts, Body::from(bytes)))
        }
    }
}

fn has_credential_headers(headers: &HeaderMap) -> bool {
    headers.contains_key(header::AUTHORIZATION)
        || headers.contains_key(header::COOKIE)
        || headers.contains_key(header::PROXY_AUTHORIZATION)
}

fn header_map_has_cc_directive(headers: &HeaderMap, directive: &[u8]) -> bool {
    headers
        .get_all(header::CACHE_CONTROL)
        .iter()
        .any(|v| cache_control_has_directive(v.as_bytes(), directive))
}

fn header_map_cc_directive_is_zero(headers: &HeaderMap, directive: &[u8]) -> bool {
    headers
        .get_all(header::CACHE_CONTROL)
        .iter()
        .any(|v| cache_control_directive_is_zero(v.as_bytes(), directive))
}

fn request_disallows_cache(headers: &HeaderMap) -> bool {
    if header_map_has_cc_directive(headers, b"no-store")
        || header_map_has_cc_directive(headers, b"no-cache")
        || header_map_cc_directive_is_zero(headers, b"max-age")
    {
        return true;
    }
    headers
        .get_all(header::PRAGMA)
        .iter()
        .any(|v| cache_control_has_directive(v.as_bytes(), b"no-cache"))
}

fn response_is_cacheable(
    headers: &HeaderMap,
    cache_cfg: &laravel_rust_page_speed_core::api::ApiCacheConfig,
    is_isolated_per_user: bool,
) -> bool {
    let cacheable_ct = headers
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
        return false;
    }

    if headers.contains_key(header::SET_COOKIE)
        || headers.contains_key(header::WWW_AUTHENTICATE)
        || headers.contains_key(header::CONTENT_DISPOSITION)
        || headers.contains_key(header::CONTENT_RANGE)
        || headers.contains_key(header::TRAILER)
        || headers.contains_key(header::TRANSFER_ENCODING)
    {
        return false;
    }

    if header_map_has_cc_directive(headers, b"no-store")
        || header_map_has_cc_directive(headers, b"no-cache")
        || header_map_cc_directive_is_zero(headers, b"max-age")
        || header_map_cc_directive_is_zero(headers, b"s-maxage")
    {
        return false;
    }

    if header_map_has_cc_directive(headers, b"private") && !is_isolated_per_user {
        return false;
    }

    // Enforce RFC 9111 Vary semantics: reject `Vary: *` and any Vary field absent from the cache key.
    for vary_val in headers.get_all(header::VARY) {
        let Ok(vary_str) = vary_val.to_str() else {
            return false;
        };
        for field in vary_str.split(',') {
            let field = field.trim();
            if field.is_empty() {
                continue;
            }
            if field == "*" {
                return false;
            }
            let covered = field.eq_ignore_ascii_case("host")
                || field.eq_ignore_ascii_case("origin")
                || cache_cfg
                    .vary_headers
                    .iter()
                    .any(|h| h.eq_ignore_ascii_case(field));
            if !covered {
                return false;
            }
        }
    }

    true
}

fn collect_cacheable_headers(headers: &HeaderMap) -> Vec<(String, Vec<u8>)> {
    const HOP_BY_HOP_OR_TRANSIENT: &[&str] = &[
        "set-cookie",
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "trailers",
        "transfer-encoding",
        "upgrade",
        "content-length",
        "age",
        "x-cache-status",
        "x-cache-time",
    ];

    let connection_options: std::collections::HashSet<_> = headers
        .get_all(header::CONNECTION)
        .iter()
        .flat_map(|value| value.as_bytes().split(|&byte| byte == b','))
        .filter_map(|option| HeaderName::from_bytes(option.trim_ascii()).ok())
        .collect();

    headers
        .iter()
        .filter(|(name, _)| {
            !HOP_BY_HOP_OR_TRANSIENT.contains(&name.as_str()) && !connection_options.contains(*name)
        })
        .map(|(name, value)| (name.as_str().to_owned(), value.as_bytes().to_vec()))
        .collect()
}

/// Caps the configured TTL by the response's `s-maxage` (for shared entries) or `max-age`
/// directive per RFC 9111 so cached responses never outlive origin freshness limits.
fn effective_cache_ttl(headers: &HeaderMap, configured_ttl: u64, is_isolated_per_user: bool) -> u64 {
    let mut ttl = configured_ttl;
    for val in headers.get_all(header::CACHE_CONTROL) {
        let bytes = val.as_bytes();
        if !is_isolated_per_user && let Some(s_maxage) = cache_control_directive_u64(bytes, b"s-maxage") {
            ttl = ttl.min(s_maxage);
        }
        if let Some(max_age) = cache_control_directive_u64(bytes, b"max-age") {
            ttl = ttl.min(max_age);
        }
    }
    ttl
}

fn push_framed_bytes(out: &mut Vec<u8>, label: &[u8], value: &[u8]) {
    out.extend_from_slice(&(label.len() as u64).to_be_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&(value.len() as u64).to_be_bytes());
    out.extend_from_slice(value);
}

fn push_header_field_bytes(out: &mut Vec<u8>, label: &[u8], headers: &HeaderMap, name: &HeaderName) {
    let values: Vec<&[u8]> = headers.get_all(name).iter().map(HeaderValue::as_bytes).collect();
    out.extend_from_slice(&(label.len() as u64).to_be_bytes());
    out.extend_from_slice(label);
    if values.is_empty() {
        // Explicit absence tag distinguishes missing header from present empty header.
        out.push(0);
    } else {
        out.push(1);
        out.extend_from_slice(&(values.len() as u64).to_be_bytes());
        for val in values {
            out.extend_from_slice(&(val.len() as u64).to_be_bytes());
            out.extend_from_slice(val);
        }
    }
}

fn build_cache_key(
    request: &Request,
    cfg: &laravel_rust_page_speed_core::api::ApiCacheConfig,
    user_id: Option<&str>,
) -> String {
    let mut raw: Vec<u8> = Vec::with_capacity(256);

    // Use Laravel's framework-resolved origin (which honors trusted proxy headers when configured)
    // alongside the raw Host header bytes.
    push_framed_bytes(&mut raw, b"req_origin", request.origin().as_bytes());
    push_header_field_bytes(&mut raw, b"host", request.headers(), &header::HOST);
    push_header_field_bytes(&mut raw, b"origin", request.headers(), &header::ORIGIN);
    push_framed_bytes(
        &mut raw,
        b"uri",
        request
            .uri()
            .path_and_query()
            .map_or("/", |pq| pq.as_str())
            .as_bytes(),
    );

    if let Some(uid) = user_id {
        push_framed_bytes(&mut raw, b"user", uid.as_bytes());
    }

    for hdr in &cfg.vary_headers {
        let lower = hdr.to_ascii_lowercase();
        let label = format!("hdr:{lower}");
        if let Ok(name) = HeaderName::from_bytes(lower.as_bytes()) {
            push_header_field_bytes(&mut raw, label.as_bytes(), request.headers(), &name);
        }
    }

    let hash = compute_etag(&raw, EtagAlgorithm::Sha256);
    format!("laravel_page_speed:api:{}", hash.trim_matches('"'))
}

fn response_from_cache(cached: CachedResponseBytes) -> Response {
    let status = StatusCode::from_u16(cached.status).unwrap_or(StatusCode::OK);
    let mut http_res = laravel::axum::http::Response::new(Body::from(cached.body));
    *http_res.status_mut() = status;

    for (k, v) in &cached.headers {
        if let (Ok(name), Ok(val)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_bytes(v)) {
            http_res.headers_mut().append(name, val);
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
/// Construct via [`ApiCircuitBreaker::default`] / [`ApiCircuitBreaker::from_config`] to read
/// thresholds and scope dynamically from [`PageSpeedConfig`](crate::PageSpeedConfig), or via
/// [`ApiCircuitBreaker::new`] to supply an explicit [`CircuitBreaker`] instance and config.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiCircuitBreaker`.
#[derive(Clone)]
pub struct ApiCircuitBreaker {
    breaker: CircuitBreaker,
    use_app_config: bool,
    fallback: Option<FallbackBuilder>,
}

impl Default for ApiCircuitBreaker {
    fn default() -> Self {
        Self::from_config()
    }
}

impl ApiCircuitBreaker {
    /// Creates an [`ApiCircuitBreaker`] backed by `breaker` using `breaker`'s own configuration.
    #[must_use]
    pub fn new(breaker: CircuitBreaker) -> Self {
        Self {
            breaker,
            use_app_config: false,
            fallback: None,
        }
    }

    /// Creates an [`ApiCircuitBreaker`] whose thresholds, scope, timeout, and fallback status
    /// follow the active [`PageSpeedConfig`](crate::PageSpeedConfig).
    #[must_use]
    pub fn from_config() -> Self {
        Self {
            breaker: CircuitBreaker::new(CircuitBreakerConfig::default()),
            use_app_config: true,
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

struct HalfOpenProbeGuard<'a> {
    breaker: &'a CircuitBreaker,
    circuit_id: &'a str,
    snapshot: &'a CircuitSnapshot,
    completed: bool,
}

impl Drop for HalfOpenProbeGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.breaker
                .release_abandoned_probe(self.circuit_id, self.snapshot, None);
        }
    }
}

impl Middleware for ApiCircuitBreaker {
    fn handle(&self, request: Request, next: Next) -> impl Future<Output = laravel::Result<Response>> + Send {
        let breaker = self.breaker.clone();
        let use_app_config = self.use_app_config;
        let fallback = self.fallback.clone();
        async move {
            let config = current_config();
            let effective_cfg = if use_app_config {
                config.circuit_breaker_config()
            } else {
                breaker.config().clone()
            };

            if !config.enable || (!effective_cfg.enabled && !config.api_circuit_breaker_enabled) {
                return Ok(next.run(request).await);
            }

            let method = request.method().as_str().to_owned();
            let path = request.path().to_owned();
            let route_name = request.extension::<RouteName>().map(|r| r.0.clone());
            let circuit_id = CircuitBreaker::circuit_id_for_scope(
                effective_cfg.scope,
                &method,
                &path,
                route_name.as_deref(),
            );
            let snapshot = breaker.evaluate_with_config(&circuit_id, &effective_cfg, None);

            if snapshot.state == CircuitState::Open {
                let payload = match &fallback {
                    Some(cb) => cb(&snapshot),
                    None => breaker.fallback_json(&snapshot),
                };
                let body = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
                let status = StatusCode::from_u16(effective_cfg.fallback_status_code)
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

            let mut probe_guard = HalfOpenProbeGuard {
                breaker: &breaker,
                circuit_id: &circuit_id,
                snapshot: &snapshot,
                completed: false,
            };

            let started = Instant::now();
            let mut response = next.run(request).await;
            let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

            if CircuitBreaker::is_failure_for_config(&effective_cfg, response.status().as_u16(), elapsed_ms) {
                breaker.record_failure_with_config(&circuit_id, &snapshot, &effective_cfg, None);
            } else {
                breaker.record_success(&circuit_id, &snapshot, None);
            }
            probe_guard.completed = true;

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
/// Matches PHP's `ApiHealthCheck`, which intercepts its configured endpoint independently of
/// `PageSpeedConfig::enable`.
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
