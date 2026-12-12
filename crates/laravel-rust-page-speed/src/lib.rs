//! Rust port of [`renatomarinho/laravel-page-speed`](https://github.com/vinkius-labs/laravel-page-speed):
//! HTML optimization and API performance middleware for Laravel for Rust.
//!
//! Community package, not affiliated with Laravel.
//!
//! # HTML middlewares
//!
//! - [`InlineCss`] — extract inline `style="..."` attributes into a `<style>` block in `<head>`
//! - [`ElideAttributes`] — remove `method="get"` on `<form>` and simplify `disabled`/`selected`
//! - [`InsertDnsPrefetch`] — inject `<link rel="dns-prefetch">` tags into `<head>`
//! - [`RemoveComments`] — strip HTML, CSS, and JavaScript comments safely
//! - [`TrimUrls`] — convert `http://`/`https://` in `src`, `href`, and `action` to `//`
//! - [`RemoveQuotes`] — strip void-element `/>` and safe optional quotes
//! - [`CollapseWhitespace`] — collapse redundant HTML whitespace while preserving rawtext tags
//! - [`DeferJavascript`] — add `defer` to external `<script src="...">` tags
//! - [`PageSpeedPipeline`] — run any [`Pipeline`] in a single middleware pass
//!
//! # API middlewares
//!
//! - [`MinifyJson`], [`ApiETag`], [`ApiSecurityHeaders`], [`ApiResponseCompression`],
//!   [`ApiPerformanceHeaders`], [`ApiResponseCache`], [`ApiCircuitBreaker`], [`ApiHealthCheck`]

pub(crate) mod body;
pub mod config;
pub mod middleware;
pub mod provider;

pub use config::{DEFAULT_MAX_RESPONSE_BYTES, PageSpeedConfig};
pub use laravel_rust_page_speed_core as core;
pub use laravel_rust_page_speed_core::{
    DEFAULT_MAX_INPUT_BYTES, DEFAULT_SKIP_PATTERNS, Limits, PageSpeedError, Pipeline, Transform,
    VOID_ELEMENTS, collapse_whitespace, collapse_whitespace_with_limits, default_skip_patterns,
    defer_javascript, defer_javascript_with_limits, elide_attributes, elide_attributes_with_limits,
    format_bytes, inline_css, inline_css_with_limits, insert_dns_prefetch, insert_dns_prefetch_with_limits,
    is_api_content_type, is_html_content_type, is_html_eligible, is_json_content_type, is_void_element,
    remove_comments, remove_comments_with_limits, remove_quotes, remove_quotes_with_limits, should_skip_path,
    trim_urls, trim_urls_with_limits, void_elements,
};
pub use middleware::{
    ApiCircuitBreaker, ApiETag, ApiHealthCheck, ApiPerformanceHeaders, ApiResponseCache,
    ApiResponseCompression, ApiSecurityHeaders, CacheUserId, CollapseWhitespace, DeferJavascript,
    ElideAttributes, FallbackBuilder, InlineCss, InsertDnsPrefetch, MinifyJson, PageSpeedPipeline,
    QueryCount, RemoveComments, RemoveQuotes, RouteName, SkipPageSpeed, TrimUrls,
};
pub use provider::PageSpeedServiceProvider;

/// Returns the version of `laravel-rust-page-speed`.
#[must_use]
pub const fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
