# API middlewares

Eight API middlewares optimize JSON and XML endpoints without altering semantic payload data, backed by framework-free primitives in `laravel_rust_page_speed::core::api`.

## Overview

| Middleware | Applies to | Behaviour |
| --- | --- | --- |
| `MinifyJson` | `application/json`, `application/vnd.api+json` | Removes insignificant JSON whitespace while preserving Unicode and unescaped slashes; passes invalid JSON through unchanged. |
| `ApiETag` | 2xx `GET` JSON, XML, `application/vnd.api+json` | Computes quoted `ETag` (`md5`, `sha1`, or `sha256`), answers `304 Not Modified` on matching `If-None-Match` (including weak `W/` tags and lists), and sets `Cache-Control: private, max-age=N, must-revalidate` when unset. |
| `ApiSecurityHeaders` | JSON, XML, `application/vnd.api+json` | Adds `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `X-XSS-Protection: 0`, `Referrer-Policy`, `Content-Security-Policy`, `Permissions-Policy`, and HTTPS-only `Strict-Transport-Security` without overriding existing headers. |
| `ApiResponseCompression` | JSON, XML, `application/vnd.api+json`, `text/json` | Compresses bodies at or above `api_min_compression_size` with pure-Rust gzip when `Accept-Encoding` permits it and output is smaller; sets `Content-Encoding: gzip`, `Content-Length`, `Vary: Accept-Encoding`, and optional metrics headers. |
| `ApiPerformanceHeaders` | JSON, XML, `application/vnd.api+json` | Adds `X-Response-Time`, `X-Request-ID`, optional `X-Query-Count` (from the `QueryCount` response extension), and `X-Performance-Warning` when thresholds are exceeded. |
| `ApiResponseCache` | `GET` requests matching cacheable content types | Stores responses in a bounded in-memory `ResponseCache` with TTL, dynamic path tags (normalizing numeric, hex, UUID, and ULID IDs), vary headers, and invalidation on `POST`/`PUT`/`PATCH`/`DELETE`. |
| `ApiCircuitBreaker` | Configured API routes | Tracks `Closed`, `Open`, and `HalfOpen` states per endpoint, route, or first path segment, failing fast with HTTP `503` (configurable), `X-Circuit-Breaker-State`, and `Retry-After` when open. |
| `ApiHealthCheck` | Configured endpoint (default `/health`) | Runs pluggable `HealthProbe` closures, caches results for 10 seconds when enabled, and answers `200` (`healthy`) or `503` (`unhealthy`) JSON. |

## Stateful API middlewares

`ApiResponseCache`, `ApiCircuitBreaker`, and `ApiHealthCheck` hold shared `Arc`-backed state (`ResponseCache`, `CircuitBreaker`, `HealthChecker`). Construct each store once at application startup and clone the middleware onto the routes that share it.

See [Cookbook](cookbook.md) for complete examples of API caching, circuit breaking, and health probes.
