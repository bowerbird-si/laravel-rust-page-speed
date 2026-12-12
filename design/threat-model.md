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
| Exhaust memory by buffering streamed or oversized responses | HTML and API middlewares inspect `size_hint().exact()` before reading any bytes and enforce `max_response_bytes` frame-by-frame. Streamed responses (`exact() == None`) pass straight through without buffering. Oversized or trailer-bearing bodies replay already-read frames unchanged. Core transforms also enforce `Limits::max_input_bytes`. | `limits.rs`, adapter middleware |
| Trigger catastrophic backtracking (ReDoS) with malformed HTML, comments, scripts, or wildcard skip patterns | No regex engine is used in any transform or skip matcher. Every HTML, CSS, JavaScript, and wildcard scanner is hand-written linear-time $O(n)$ with no EOF backtracking. Verified by adversarial scaling tests. | `scanner.rs`, `transforms/`, `skip.rs` |
| Turn inert text into markup or break out of `<style>`/`<script>` | `inline_css` rejects style values containing `</style`, `<!--`, `-->`, `@import`, `{`, `}`, `<`, `>`, NUL, or unbalanced quotes/parens. `insert_dns_prefetch` parses URLs strictly and rejects userinfo and non-hostname characters. `remove_comments` checks HTML (`<`, `<!`, `</`, `&`) and rawtext (`</script`, `</style`, `<!--`, `-->`) splice boundaries before eliding comments. `collapse_whitespace` uses a single-pass scanner with no placeholder string substitution and preserves `<pre>`, `<code>`, `<textarea>`, `<xmp>`, `<plaintext>`, `<script>`, `<style>`, and all attributes verbatim. | `transforms/` |
| Break response integrity, downloads, validators, or CSP inline hashes | `is_html_eligible` skips `1xx`/`204`/`205`/`206`/`304`, `Content-Disposition`, `Content-Range`, `Trailer`, `Transfer-Encoding`, non-identity `Content-Encoding`, `ETag`/`Last-Modified`/`*Digest`/`Content-MD5`, CSP headers containing inline hashes, and any `Content-Type` whose essence is not `text/html`. | `response.rs` |
| Unbounded memory growth in API cache or circuit breaker from high-cardinality paths | `ResponseCache` enforces `max_entries` with expiration pruning and oldest-entry eviction; `CircuitBreaker` enforces `max_circuits` with LRU eviction. | `api/cache.rs`, `api/circuit_breaker.rs` |
| Crash or memory corruption on malformed input | `#![forbid(unsafe_code)]` across every library crate; zero `unwrap`/`expect` in library code; fuzz targets for all HTML transforms, skip/response guards, and API helpers with committed seed corpora. | `fuzz/` |

## Assumptions

- Untrusted user input is escaped by the application's template engine before reaching HTTP responses. These transforms preserve HTML meaning; they are not an HTML sanitizer.
- Applications behind a reverse proxy configure trusted proxy handling in Laravel for Rust so HTTPS detection (`is_secure`) is accurate before enabling HSTS.

## Pre-release verification

Before releasing, run the independent `review-port` audit, the independent security review, all conformance and security tests, and the fuzz targets over their seed corpora.
