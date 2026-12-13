# Security

Trust boundaries, input size bounds, HTML/script safety invariants, and memory caps enforced by `laravel-rust-page-speed`.

## What this package enforces

- **No unsafe code:** Every library crate enables `#![forbid(unsafe_code)]` and denies `clippy::unwrap_used` and `clippy::expect_used`.
- **Bounded response buffering:** Middleware checks `body.size_hint().exact() <= max_response_bytes` (default 2 MiB) before polling and enforces the same byte cap frame by frame. Middleware skips polling bodies with unknown or oversized hints and may poll exact-size streams that fit the limit. On overflow or a trailer, it coalesces previously buffered bytes into a single data frame and then replays the stopping frame and remaining stream. An upstream error during buffering returns a Laravel error. Errors in the remaining stream propagate to the response body. Core functions enforce `Limits::max_input_bytes` and return `PageSpeedError::InputTooLarge` when exceeded.
- **Linear-time scanners:** HTML, CSS, JavaScript, JSON, and wildcard skip scanners are hand-written linear-time passes with no regular-expression backtracking or per-comment lookahead.
- **Markup and rawtext preservation:**
  - `inline_css` splices attributes in place without rebuilding unrelated attributes, skips foreign `<svg>`/`<math>` subtrees, requires a real `</head>` tag, and leaves any `style` attribute inline if its value contains CSS comments, entities, escapes, closing tags, braces, angle brackets, `@import`, NUL bytes, or unbalanced quotes/parentheses.
  - `insert_dns_prefetch` parses URLs strictly and rejects userinfo and non-hostname characters before emitting `<link rel="dns-prefetch">`.
  - `remove_comments` preserves IE conditional comments, non-JavaScript `<script>` blocks, CSS token separators and `//` sequences, JS string/template/regex literals and ASI line terminators (including U+2028/U+2029), and markup splice boundaries.
  - `collapse_whitespace` uses a single-pass lexical scanner and preserves `<pre>`, `<code>`, `<textarea>`, `<xmp>`, `<plaintext>`, `<script>`, `<style>`, `<iframe>`, `<noembed>`, `<noframes>`, `<noscript>`, and all attributes verbatim.
- **HTTP integrity, CSP, and BREACH guards:** HTML middleware requires an explicit `text/html` `Content-Type` and skips `Cache-Control: no-transform`, validators/digests, downloads, non-`identity` encodings, and header or `<meta>` CSP inline hashes; `InlineCss` also skips when CSP distinguishes `style-src-attr` from `style-src-elem`. `MinifyJson` and `ApiResponseCompression` apply the same integrity guards, and `ApiResponseCompression` skips `Set-Cookie` and credentialed requests unless `Cache-Control: public` is set.
- **Cache isolation and bounded stores:** `ApiResponseCache` uses length-prefixed scheme/host/origin/URI/user/vary keys, bypasses requests carrying `Cookie`, `Authorization`, or `Proxy-Authorization` unless both `api_cache_authenticated` and `api_cache_per_user` are enabled with a `CacheUserId` extension, enforces RFC 9111 storage rules (`200 OK`, `Cache-Control`, `Vary`, `Set-Cookie`), preserves security headers on hits, and cleans up all tag-index entries on expiry, eviction, overwrite, and invalidation. `CircuitBreaker` caps tracked circuits (`max_circuits`, default 1024) and admits a single generation-fenced half-open probe.

## What your application must still do

- Escape all untrusted user input in templates before rendering HTML. PageSpeed transforms preserve HTML meaning; they are not an HTML sanitizer.
- Configure trusted proxies in Laravel for Rust so `request.is_secure()` accurately reports HTTPS connections for `ApiSecurityHeaders` HSTS.
- Restrict detailed `ApiHealthCheck` routes to trusted callers. On public routes set
  `api_health_include_app_info = false` or `API_HEALTH_INCLUDE_APP_INFO=false` to omit application
  metadata. The default is `true`.
- Health checks serialize each probe's `CheckResult.message` as supplied, even when application
  metadata is disabled. Put a short public-safe message such as "Database unavailable" in the
  result, and log any underlying error separately to an internal sink.

## Threat model and vulnerability reporting

See the [threat model](../design/threat-model.md) for the full threat table and fuzz targets. To report a security issue, follow [SECURITY.md](../SECURITY.md).
