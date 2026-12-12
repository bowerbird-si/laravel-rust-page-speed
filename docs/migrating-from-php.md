# Migrating from PHP

This page maps every `renatomarinho/laravel-page-speed` v4.4.4 middleware, utility, and configuration key to its Rust equivalent and explains every deliberate difference recorded in `parity.toml`.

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

Environment variable names match PHP (`LARAVEL_PAGE_SPEED_ENABLE`, `API_ETAG_ALGORITHM`, `API_HSTS_MAX_AGE`, etc.). In Rust, the configuration lives on the `PageSpeedConfig` section rather than a PHP array file. `LARAVEL_PAGE_SPEED_MAX_RESPONSE_BYTES` is added to cap buffered middleware responses at 2 MiB by default.

## Deliberate differences

Every `diverged` row in [`parity.toml`](../parity.toml) is summarized below:

- **Bounded body reads and stream safety (`middleware.size_limit_and_streaming`):** Middleware only buffers responses whose exact length is known and at most `max_response_bytes`. Streamed bodies, trailer-bearing bodies, and oversized responses pass through untouched.
- **Start-tag scoping (`html.elide_attributes.tag_scope`, `html.trim_urls.tag_scope`, `html.defer_javascript.tag_scope`):** `elide_attributes`, `trim_urls`, and `defer_javascript` inspect only real HTML start tags rather than raw document text. `elide_attributes` removes `method="get"` only on `<form>` elements, `trim_urls` requires `http://` or `https://` on exact `src`/`href`/`action` attributes, and `defer_javascript` requires an exact `src` attribute and appends ` defer` with a single space.
- **Inline CSS validation and deterministic numbering (`html.inline_css.safety`):** `inline_css` numbers generated classes deterministically per call starting past any existing `page_speed_N` token, leaves documents without `</head>` unchanged, and keeps an inline `style` attribute in place when its value contains CSS structural characters or closing tags.
- **DNS prefetch URL validation (`html.insert_dns_prefetch.host_validation`):** `insert_dns_prefetch` parses external URLs with a strict RFC parser, rejects userinfo and non-hostname characters, emits hosts in single-pass document order, and supports `<head>` tags with attributes.
- **Comment removal boundaries (`html.remove_comments.safety`):** `remove_comments` leaves non-JavaScript `<script>` elements (such as `application/ld+json`) untouched, does not strip `//` in `<style>`, keeps required JS token separators, and keeps a boundary whenever removing a comment would join adjacent text into HTML or closing-tag markup.
- **HTML5 unquoted attribute rules (`html.remove_quotes.html5_safety`):** `remove_quotes` keeps quotes whenever HTML5 requires them (empty values, special characters, or a trailing `/` on the final attribute) and never modifies `/>` inside quoted attribute values.
- **Rawtext preservation (`html.collapse_whitespace.rawtext_safety`):** `collapse_whitespace` uses a single-pass lexical scanner with no placeholder strings and keeps whitespace verbatim inside `<pre>`, `<code>`, `<textarea>`, `<xmp>`, `<plaintext>`, `<script>`, `<style>`, and HTML attributes.
- **Compression (`api.compression.brotli`):** Pure-Rust gzip compression is built in without an external Brotli encoder dependency.
- **Runtime metrics and health probes (`api.performance_headers.runtime_metrics`, `api.health_check.php_probes`):** Rust does not expose PHP's per-request `memory_get_peak_usage()`, `ini_get('memory_limit')`, or global `DB`/`Queue` facades. Pass `QueryCount` via response extensions for `X-Query-Count` and register explicit `HealthProbe` closures on `HealthChecker`.
