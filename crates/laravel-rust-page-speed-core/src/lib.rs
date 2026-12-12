//! Framework-free core for `laravel-rust-page-speed`, a Rust port of
//! `renatomarinho/laravel-page-speed`.
//!
//! Provides eight individually usable, linear-time HTML optimization transforms, a composable
//! [`Pipeline`], route skip-pattern matching, response eligibility checks, and framework-free API
//! middleware primitives.
//!
//! Community package, not affiliated with Laravel.

pub mod api;
pub mod error;
pub mod format_bytes;
pub mod html_specs;
pub mod limits;
pub mod response;
pub(crate) mod scanner;
pub mod skip;
pub mod transforms;

pub use error::PageSpeedError;
pub use format_bytes::format_bytes;
pub use html_specs::{VOID_ELEMENTS, is_void_element, void_elements};
pub use limits::{DEFAULT_MAX_INPUT_BYTES, Limits};
pub use response::{
    cache_control_directive_is_zero, cache_control_directive_u64, cache_control_has_directive,
    csp_allows_inline_css_hoist, has_meta_csp_hashes, is_api_content_type, is_api_transform_eligible,
    is_html_content_type, is_html_eligible, is_json_content_type, meta_csp_allows_inline_css_hoist,
};
pub use skip::{DEFAULT_SKIP_PATTERNS, default_skip_patterns, should_skip_path};
pub use transforms::{
    Pipeline, Transform, collapse_whitespace, collapse_whitespace_with_limits, defer_javascript,
    defer_javascript_with_limits, elide_attributes, elide_attributes_with_limits, inline_css,
    inline_css_with_limits, insert_dns_prefetch, insert_dns_prefetch_with_limits, remove_comments,
    remove_comments_with_limits, remove_quotes, remove_quotes_with_limits, trim_urls, trim_urls_with_limits,
};
