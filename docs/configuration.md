# Configuration

Configure `laravel-rust-page-speed` through environment variables or the `PageSpeedConfig` section registered by `PageSpeedServiceProvider`, and control core input bounds with `Limits`.

## General settings

| Config field | Environment variable | Default | Notes |
| --- | --- | --- | --- |
| `enable` | `LARAVEL_PAGE_SPEED_ENABLE` | `true` | Master switch for HTML and API optimization middlewares (`ApiHealthCheck` always intercepts its configured endpoint). |
| `skip` | `LARAVEL_PAGE_SPEED_SKIP` | 35 default patterns | Comma-separated `*` wildcard patterns matching Laravel's `$request->is()`. |
| `max_response_bytes` | `LARAVEL_PAGE_SPEED_MAX_RESPONSE_BYTES` | `2097152` (2 MiB) | Maximum exact `size_hint().exact()` response body size buffered by middleware. |

## Default skip patterns

The default `skip` list matches PHP's 35 entries:

- Five debug/admin tool prefixes: `_debugbar/*`, `horizon/*`, `_ignition/*`, `clockwork/*`, `telescope/*`.
- Thirty binary and document extensions: `*.xml`, `*.less`, `*.pdf`, `*.doc`, `*.txt`, `*.ico`, `*.rss`, `*.zip`, `*.mp3`, `*.rar`, `*.exe`, `*.wmv`, `*.avi`, `*.ppt`, `*.mpg`, `*.mpeg`, `*.tif`, `*.wav`, `*.mov`, `*.psd`, `*.ai`, `*.xls`, `*.mp4`, `*.m4a`, `*.swf`, `*.dat`, `*.dmg`, `*.iso`, `*.flv`, `*.m4v`, `*.torrent`.

## API settings

| Config field | Environment variable | Default |
| --- | --- | --- |
| `api_min_compression_size` | `API_MIN_COMPRESSION_SIZE` | `1024` |
| `api_show_compression_metrics` | `API_SHOW_COMPRESSION_METRICS` | `false` |
| `api_skip_error_compression` | `API_SKIP_ERROR_COMPRESSION` | `false` |
| `api_track_queries` | `API_TRACK_QUERIES` | `false` |
| `api_query_threshold` | `API_QUERY_THRESHOLD` | `20` |
| `api_slow_request_threshold` | `API_SLOW_REQUEST_THRESHOLD` | `1000` |
| `api_etag_algorithm` | `API_ETAG_ALGORITHM` | `"md5"` |
| `api_etag_max_age` | `API_ETAG_MAX_AGE` | `300` |
| `api_referrer_policy` | `API_REFERRER_POLICY` | `"strict-origin-when-cross-origin"` |
| `api_hsts_max_age` | `API_HSTS_MAX_AGE` | `31536000` |
| `api_hsts_include_subdomains` | `API_HSTS_INCLUDE_SUBDOMAINS` | `false` |
| `api_content_security_policy` | `API_CSP` | `"default-src 'none'; frame-ancestors 'none'"` |
| `api_permissions_policy` | `API_PERMISSIONS_POLICY` | `"geolocation=(), microphone=(), camera=()"` |
| `api_cache_enabled` | `API_CACHE_ENABLED` | `false` |
| `api_cache_ttl` | `API_CACHE_TTL` | `300` |
| `api_cache_per_user` | `API_CACHE_PER_USER` | `false` |
| `api_cache_authenticated` | `API_CACHE_AUTHENTICATED` | `false` |
| `api_cache_track_metrics` | `API_CACHE_TRACK_METRICS` | `true` |
| `api_cache_vary_headers` | `API_CACHE_VARY_HEADERS` | `[]` |
| `api_cache_dynamic_tags` | `API_CACHE_DYNAMIC_TAGS` | `true` |
| `api_health_endpoint` | `API_HEALTH_ENDPOINT` | `"/health"` |
| `api_health_cache_results` | `API_HEALTH_CACHE_RESULTS` | `true` |
| `api_health_include_app_info` | `API_HEALTH_INCLUDE_APP_INFO` | `true` |
| `api_circuit_breaker_enabled` | `API_CIRCUIT_BREAKER_ENABLED` | `false` |
| `api_circuit_breaker_threshold` | `API_CIRCUIT_BREAKER_THRESHOLD` | `5` |
| `api_circuit_breaker_timeout` | `API_CIRCUIT_BREAKER_TIMEOUT` | `60` |
| `api_circuit_breaker_scope` | `API_CIRCUIT_BREAKER_SCOPE` | `"endpoint"` |
| `api_circuit_breaker_slow_ms` | `API_CIRCUIT_BREAKER_SLOW_MS` | `5000` |
| `api_circuit_breaker_fallback_code` | `API_CIRCUIT_BREAKER_FALLBACK_CODE` | `503` |

## Programmatic overrides

Override fields during application boot with `Application::configure().with_config(...)`:

```rust
use laravel::foundation::Application;
use laravel_rust_page_speed::{PageSpeedConfig, PageSpeedServiceProvider};

let _app = Application::configure()
    .with_providers(|providers| {
        providers.add(PageSpeedServiceProvider::new());
    })
    .with_config(|config, _| {
        if let Some(ps) = config.get_mut::<PageSpeedConfig>() {
            ps.max_response_bytes = 1_048_576;
            ps.skip.push("admin/*".to_owned());
        }
    })
    .create();
```
