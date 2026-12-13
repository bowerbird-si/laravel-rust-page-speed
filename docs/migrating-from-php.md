# Migrating from PHP

This page maps `renatomarinho/laravel-page-speed` v4.4.4 middlewares, utilities, and configuration settings to their Rust equivalents and explains every deliberate difference recorded in `parity.toml`.

## Class and function mapping

| PHP (`VinkiusLabs\LaravelPageSpeed\...`) | Rust (`laravel_rust_page_speed::...`) |
| --- | --- |
| `ServiceProvider` | `PageSpeedServiceProvider` |
| `Middleware\InlineCss` | `InlineCss` / `inline_css()` |
| `Middleware\ElideAttributes` | `ElideAttributes` / `elide_attributes()` |
| `Middleware\InsertDNSPrefetch` | `InsertDnsPrefetch` / `insert_dns_prefetch()` |
| `Middleware\RemoveComments` | `RemoveComments` / `remove_comments()` |
| `Middleware\TrimUrls` | `TrimUrls` / `trim_urls()` |
| `Middleware\RemoveQuotes` | `RemoveQuotes` / `remove_quotes()` |
| `Middleware\CollapseWhitespace` | `CollapseWhitespace` / `collapse_whitespace()` |
| `Middleware\DeferJavascript` | `DeferJavascript` / `defer_javascript()` |
| `Middleware\MinifyJson` | `MinifyJson` / `core::api::minify_json()` |
| `Middleware\ApiETag` | `ApiETag` / `core::api::compute_etag()` |
| `Middleware\ApiSecurityHeaders` | `ApiSecurityHeaders` / `core::api::security_headers_for()` |
| `Middleware\ApiResponseCompression` | `ApiResponseCompression` / `core::api::compress_gzip_if_smaller()` |
| `Middleware\ApiPerformanceHeaders` | `ApiPerformanceHeaders` + `QueryCount` |
| `Middleware\ApiResponseCache` | `ApiResponseCache` + `core::api::ResponseCache` |
| `Middleware\ApiCircuitBreaker` | `ApiCircuitBreaker` + `core::api::CircuitBreaker` |
| `Middleware\ApiHealthCheck` | `ApiHealthCheck` + `core::api::HealthChecker` |
| `Entities\HtmlSpecs::voidElements()` | `void_elements()` / `VOID_ELEMENTS` |
| `Traits\FormatsBytes::formatBytes()` | `format_bytes()` |

## Configuration mapping

Shared environment variable names match PHP (`LARAVEL_PAGE_SPEED_ENABLE`, `API_ETAG_ALGORITHM`, `API_HSTS_MAX_AGE`, etc.) on the typed `PageSpeedConfig` section registered by `PageSpeedServiceProvider::config()`. `LARAVEL_PAGE_SPEED_MAX_RESPONSE_BYTES` is added to cap buffered middleware responses at 2 MiB by default.

PHP-only configuration keys that do not exist in `PageSpeedConfig` (recorded as `diverged` in `parity.toml`):
- `vendor:publish` config file publishing (replaced by `PageSpeedConfig` + `with_config`).
- `api.cache.store` and per-route `api.cache.routes` TTL/tag maps (v0.1 ships a bounded in-memory `ResponseCache` with dynamic path tagging).
- `api.health.checks.*` built-in PHP DB/Cache/Queue/Disk/Memory probe toggles and thresholds (replaced by explicit `HealthProbe` closures on `HealthChecker`).
- Brotli extension compression toggle and PHP `memory_get_peak_usage()` / global `DB::enableQueryLog()` toggles.

## Deliberate differences

Every `diverged` row in [`parity.toml`](../parity.toml) is summarized below:

- **Response guards (`middleware.response_guards`):** HTML middleware requires an explicit `text/html` `Content-Type` (skipping missing `Content-Type`) and skips responses with `Cache-Control: no-transform`, pre-computed validators or digests, non-`identity` `Content-Encoding`, or CSP header/meta inline hashes.
- **Bounded body reads and stream safety (`middleware.size_limit_and_streaming`):** Middleware only polls bodies with an exact size hint within `max_response_bytes`, including exact-size streams. On overflow or trailers, it replays buffered bytes as a single data frame before forwarding the stopping frame and stream tail. See [response buffering](security.md#what-this-package-enforces).
- **Config publishing (`provider.publish_config`):** `PageSpeedServiceProvider` registers typed `PageSpeedConfig` defaults rather than publishing a PHP array file.
- **Start-tag scoping (`html.elide_attributes.tag_scope`, `html.trim_urls.tag_scope`, `html.defer_javascript.tag_scope`):** `elide_attributes`, `trim_urls`, and `defer_javascript` inspect only real HTML start tags rather than raw document text.
- **Inline CSS safety (`html.inline_css.safety`):** `inline_css` numbers generated classes deterministically per call starting past any existing `page_speed_N` token, splices attributes in place without rebuilding unrelated attributes or promoting duplicate `class` attributes, skips foreign `<svg>`/`<math>` subtrees, skips when `</head>` is absent or CSP distinguishes `style-src-attr` from `style-src-elem`, and leaves styles inline when values contain CSS comments, entities, escapes, structural characters, or closing tags.
- **DNS prefetch URL validation (`html.insert_dns_prefetch.host_validation`):** `insert_dns_prefetch` parses external URLs with a strict RFC parser, rejects userinfo and non-hostname characters, emits hosts in single-pass document order, and supports `<head>` tags with attributes.
- **Comment removal boundaries (`html.remove_comments.safety`):** `remove_comments` leaves non-JavaScript `<script>` elements untouched, never strips `//` in `<style>`, preserves CSS token separators and ECMAScript ASI line terminators (including U+2028/U+2029), runs in linear time, and keeps a boundary when removing a comment would join adjacent text into HTML or closing-tag markup.
- **HTML5 unquoted attribute rules (`html.remove_quotes.html5_safety`):** `remove_quotes` keeps quotes whenever HTML5 requires them or when the following byte is not a clean attribute separator, and never modifies `/>` inside quoted attribute values.
- **Rawtext preservation (`html.collapse_whitespace.rawtext_safety`):** `collapse_whitespace` uses a single-pass lexical scanner and preserves whitespace verbatim inside `<pre>`, `<code>`, `<textarea>`, `<xmp>`, `<plaintext>`, `<script>`, `<style>`, `<iframe>`, `<noembed>`, `<noframes>`, `<noscript>`, and HTML attributes.
- **JSON minification (`api.minify_json`):** `minify_json` validates JSON strictly and strips only insignificant whitespace outside strings, preserving numeric tokens verbatim and skipping responses with validators, digests, downloads, or `Cache-Control: no-transform`.
- **ETag policy (`api.etag`):** `ApiETag` parses quoted `If-None-Match` lists across all header fields per RFC 9110 and preserves any existing `Cache-Control` header instead of overwriting it.
- **Compression (`api.compression.brotli`):** Pure-Rust gzip compression is built in without an external Brotli encoder dependency, and skips responses carrying `Set-Cookie`, validators/digests, `Cache-Control: no-transform`, or credentialed requests without `Cache-Control: public`.
- **Cache store and route rules (`api.response_cache.backend_and_route_rules`):** `ApiResponseCache` uses a bounded in-memory `ResponseCache` with full tag-index cleanup, origin/user/variant isolation, and RFC 9111 storage enforcement rather than external PHP cache drivers or per-route TTL/tag maps.
- **Runtime metrics and health probes (`api.performance_headers.runtime_metrics`, `api.health_check.php_probes`):** Rust does not expose PHP's per-request `memory_get_peak_usage()`, `ini_get('memory_limit')`, or global `DB`/`Queue` facades. Pass `QueryCount` via response extensions for `X-Query-Count` and register explicit `HealthProbe` closures on `HealthChecker`.
