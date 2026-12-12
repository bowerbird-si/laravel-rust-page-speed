//! HTTP middleware implementations for HTML and API optimization.

pub mod api;
pub mod html;

pub use api::{
    ApiCircuitBreaker, ApiETag, ApiHealthCheck, ApiPerformanceHeaders, ApiResponseCache,
    ApiResponseCompression, ApiSecurityHeaders, CacheUserId, FallbackBuilder, MinifyJson, QueryCount,
    RouteName,
};
pub use html::{
    CollapseWhitespace, DeferJavascript, ElideAttributes, InlineCss, InsertDnsPrefetch, PageSpeedPipeline,
    RemoveComments, RemoveQuotes, SkipPageSpeed, TrimUrls,
};
