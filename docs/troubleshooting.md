# Troubleshooting

Common issues when configuring HTML optimization and API middleware in `laravel-rust-page-speed`, along with their causes and fixes.

## `InsertDnsPrefetch` did not add `<link rel="dns-prefetch">` tags

- **Symptom:** External links exist on the page, but no `dns-prefetch` links appear in `<head>`.
- **Cause:** Either `TrimUrls` ran on the response before `InsertDnsPrefetch` (converting `https://` to `//`), the document has no `<head>` tag, or the URL included userinfo (`https://user@host/...`).
- **Fix:** Register `InsertDnsPrefetch` closer to the route handler than `TrimUrls` (remember middleware execute inside-out on responses), or use `PageSpeedPipeline::new(Pipeline::default())`.

## An HTML response was not optimized at all

- **Symptom:** The response body arrived unchanged.
- **Cause:** One of the safety guards skipped the response:
  - `PageSpeedConfig::enable` is `false`;
  - the request path matched a pattern in `PageSpeedConfig::skip`;
  - the response carried `SkipPageSpeed`, `Content-Disposition`, `Content-Range`, `Trailer`, `Transfer-Encoding`, `ETag`, `Last-Modified`, a digest header, non-`identity` `Content-Encoding`, or a `Content-Security-Policy` containing `'sha256-'` / `'sha384-'` / `'sha512-'`;
  - the response was a streamed body (`size_hint().exact() == None`) or exceeded `max_response_bytes`;
  - `Content-Type` was set to something other than `text/html`;
  - `CollapseWhitespace` ran on a fragment with neither `<html` nor `<!doctype`.
- **Fix:** Check the response headers, body size, and `PageSpeedConfig::skip` list. For `CollapseWhitespace`, ensure the response is a complete HTML document.

## `Strict-Transport-Security` header is missing behind a reverse proxy

- **Symptom:** `ApiSecurityHeaders` sets `X-Content-Type-Options` and `Content-Security-Policy` but omits `Strict-Transport-Security`.
- **Cause:** `ApiSecurityHeaders` checks `request.is_secure()`. Behind a TLS-terminating proxy, `is_secure()` only returns `true` when the proxy is trusted by Laravel for Rust.
- **Fix:** Configure trusted proxies in your Laravel for Rust application so `request.is_secure()` reflects the proxy's forwarded protocol.

## Inline `style="..."` remained on one element after `InlineCss`

- **Symptom:** Most inline styles moved into `<style>`, while one element kept its `style="..."` attribute.
- **Cause:** `inline_css` leaves an attribute in place when its value is empty, uses single quotes, or contains characters that cannot be safely wrapped inside `.page_speed_N{ ... }` (such as `{`, `}`, `<`, `>`, `@import`, or unbalanced quotes).
- **Fix:** Keep standard CSS declarations in double-quoted `style="..."` attributes or move complex rules to a stylesheet.
