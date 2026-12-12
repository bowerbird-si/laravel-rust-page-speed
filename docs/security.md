# Security

Trust boundaries, input size bounds, HTML/script safety invariants, and memory caps enforced by `laravel-rust-page-speed`.

## What this package enforces

- **No unsafe code:** Every library crate enables `#![forbid(unsafe_code)]` and denies `clippy::unwrap_used` and `clippy::expect_used`.
- **Bounded response buffering:** Middleware checks `body.size_hint().exact() <= max_response_bytes` (default 2 MiB) before reading and enforces the same limit frame by frame. Streamed responses and trailer-bearing responses are never buffered past the limit and replay losslessly. Core functions enforce `Limits::max_input_bytes` and return `PageSpeedError::InputTooLarge` when exceeded.
- **Linear-time scanners:** HTML, CSS, JavaScript, and wildcard skip scanners are hand-written linear-time passes with no regular-expression backtracking.
- **Markup and rawtext preservation:**
  - `inline_css` requires a real `</head>` tag and leaves any `style` attribute inline if its value contains closing tags, braces, angle brackets, `@import`, NUL bytes, or unbalanced quotes/parentheses.
  - `insert_dns_prefetch` parses URLs strictly and rejects userinfo and non-hostname characters before emitting `<link rel="dns-prefetch">`.
  - `remove_comments` preserves IE conditional comments, non-JavaScript `<script>` blocks, CSS `//` sequences, JS string/template/regex literals, and markup splice boundaries so inert text never becomes markup.
  - `collapse_whitespace` uses a single-pass lexical scanner with no string-placeholder substitution and preserves `<pre>`, `<code>`, `<textarea>`, `<xmp>`, `<plaintext>`, `<script>`, `<style>`, and all attributes verbatim.
- **Validator and CSP integrity:** HTML middleware skips responses carrying `ETag`, `Last-Modified`, digest headers, `Content-Disposition`, non-`identity` `Content-Encoding`, or `Content-Security-Policy` inline hashes (`'sha256-'`, `'sha384-'`, `'sha512-'`).
- **Bounded stateful stores:** `ResponseCache` caps stored entries (`max_entries`, default 1024) and `CircuitBreaker` caps tracked circuits (`max_circuits`, default 1024).

## What your application must still do

- Escape all untrusted user input in templates before rendering HTML. PageSpeed transforms preserve HTML meaning; they are not an HTML sanitizer.
- Configure trusted proxies in Laravel for Rust so `request.is_secure()` accurately reports HTTPS connections for `ApiSecurityHeaders` HSTS.
- Enable `api_cache_authenticated` only when responses are safe to cache across authenticated requests or when `api_cache_per_user` is enabled with `CacheUserId`.

## Threat model and vulnerability reporting

See the [threat model](../design/threat-model.md) for the full threat table and fuzz targets. To report a security issue, follow [SECURITY.md](../SECURITY.md).
