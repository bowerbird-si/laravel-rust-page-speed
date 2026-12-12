# Threat model

`laravel-rust-page-speed` inspects and rewrites untrusted HTTP response bodies (HTML and API JSON/XML) and evaluates untrusted HTTP request paths and headers in middleware.

## Trust boundaries

| Trusted | Untrusted |
| --- | --- |
| Application configuration (`PageSpeedConfig`, `Limits`, skip patterns, security header policies) | HTTP response bodies (HTML, CSS, JS, JSON, XML), which may embed user-submitted content |
| Application-registered health probes and middleware ordering | HTTP request paths, query strings, `If-None-Match`, `Accept-Encoding`, and `Vary` headers |

Adversaries:
- A remote user whose input is rendered into an HTML page or JSON payload processed by a transform.
- A remote client sending crafted request paths, headers, or triggering very large or streamed responses to exhaust CPU or memory.

## Assets

- Integrity of rendered HTML, embedded CSS, and inline JavaScript (no mutation of inert text into executable markup, no breaking of `<script>` or `<style>` syntax or CSP hashes).
- Server memory and CPU availability (no unbounded buffering of streamed or oversized responses, no catastrophic regex backtracking).
- Cache and circuit-breaker memory bounds under arbitrary request paths.

## Threats and mitigations

| Threat | Mitigation | Where |
| --- | --- | --- |
| Exhaust memory by buffering streamed or oversized responses | HTML and API middlewares inspect `size_hint().exact()` before reading any bytes and enforce `max_response_bytes` frame-by-frame. Unknown or over-limit exact hints pass straight through without polling. Overflow or trailer-bearing bodies replay the collected bytes and trailers unchanged (coalescing earlier data frames). Core transforms enforce `Limits::max_input_bytes`. | `limits.rs`, `body.rs` |
| Trigger quadratic or exponential CPU on malformed HTML, adjacent comments, duplicate attributes, or wildcard skip patterns | No regex engine is used in any transform or skip matcher. Every HTML, CSS, JavaScript, JSON, and wildcard scanner is strictly linear $O(n)$ (precomputed next-token index for HTML comments, single-pass attribute lookup in `inline_css`). Verified by adversarial scaling tests. | `scanner.rs`, `transforms/`, `skip.rs` |
| Turn inert text into markup or break `<style>`/`<script>`/`<iframe`> semantics | HTML5-aligned scanner handles rawtext elements (`<script>`, `<style>`, `<textarea>`, `<title>`, `<xmp>`, `<plaintext>`, `<iframe>`, `<noembed>`, `<noframes>`, `<noscript>`), self-closing rawtext, quoted end-tag attributes, leading-`=` attribute names, unquoted trailing `/`, and `--!>` comments. `inline_css` splices attributes in place, skips foreign subtrees, and rejects CSS comments, entities, escapes, braces, angle brackets, `@import`, and closing tags. `remove_quotes` checks attribute boundaries. `remove_comments` preserves CSS token separators, JS ASI line terminators (including U+2028/U+2029), and markup splice boundaries. | `scanner.rs`, `transforms/` |
| Break response integrity, downloads, validators, CSP, or BREACH privacy | `is_html_eligible` requires explicit `text/html` and rejects `1xx`/`204`/`205`/`206`/`304`, downloads, ranges, trailers, transfer-encoding, non-identity encodings, validators/digests, `Cache-Control: no-transform`, and header/`<meta>` CSP inline hashes. `InlineCss` checks CSP `style-src-attr` vs `style-src-elem`. `MinifyJson` and `ApiResponseCompression` apply the same integrity guards, and compression skips `Set-Cookie` and credentialed requests without `Cache-Control: public`. | `response.rs`, `middleware/` |
| Cross-user/origin cache disclosure, poisoning, or unbounded tag-index growth | `ApiResponseCache` frames scheme, host, origin, URI, user ID, and vary headers with length prefixes, bypasses credentialed requests unless `cache_authenticated && per_user && CacheUserId`, enforces RFC 9111 storage rules (`200 OK`, `Cache-Control`, `Vary`, `Set-Cookie`), preserves security headers on hits, and cleans up all tag-index entries on expiry, eviction, overwrite, and invalidation. | `api/cache.rs`, `middleware/api.rs` |
| Half-open circuit breaker stampede or stale-completion closure | `CircuitBreaker` grants an exclusive generation-fenced half-open probe with RAII drop recovery and ignores stale completions from superseded generations; `max_circuits` bounds tracked circuits. | `api/circuit_breaker.rs`, `middleware/api.rs` |
| Crash or memory corruption on malformed input | `#![forbid(unsafe_code)]` across every library crate; zero `unwrap`/`expect` in library code; fuzz targets for all HTML transforms, skip/response guards, and API helpers with committed seed corpora. | `fuzz/` |

## Assumptions

- Untrusted user input is escaped by the application's template engine before reaching HTTP responses. These transforms preserve HTML meaning; they are not an HTML sanitizer.
- Applications behind a reverse proxy configure trusted proxy handling in Laravel for Rust so HTTPS detection (`is_secure`) is accurate before enabling HSTS.

## Pre-release verification

Before releasing, run the independent `review-port` audit, the independent security review, all conformance and security tests, and the fuzz targets over their seed corpora.
