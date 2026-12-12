# Cookbook

Task-oriented recipes for optimizing HTML pages in one pass, skipping specific routes or responses, caching API collections with automatic invalidation, and guarding flaky endpoints with a circuit breaker and health probe.

## Recipe 1: Single-pass HTML pipeline with custom skip routes

**Goal:** Run a chosen subset of HTML transforms in a single response body pass while skipping admin routes and setting a 1 MiB response cap.

**Setup:** Register `PageSpeedServiceProvider` and wrap routes with `PageSpeedPipeline`.

```rust
use laravel::axum::response::Html;
use laravel::foundation::Application;
use laravel::http::Response;
use laravel_rust_page_speed::{
    PageSpeedConfig, PageSpeedPipeline, PageSpeedServiceProvider, Pipeline, Transform,
};

async fn landing() -> Response {
    Response::new(Html(
        "<!DOCTYPE html><html><head><!-- note --><title>Home</title></head>\
         <body><div style=\"margin: 0;\"><a href=\"https://example.com\">Link</a></div></body></html>",
    ))
}

let pipeline = Pipeline::new(vec![
    Transform::InlineCss,
    Transform::InsertDnsPrefetch,
    Transform::RemoveComments,
    Transform::CollapseWhitespace,
]);

let _app = Application::configure()
    .with_providers(|p| {
        p.add(PageSpeedServiceProvider::new());
    })
    .with_config(|cfg, _| {
        if let Some(ps) = cfg.get_mut::<PageSpeedConfig>() {
            ps.max_response_bytes = 1_048_576;
            ps.skip.push("admin/*".to_owned());
        }
    })
    .with_routing(move |routes, _| {
        let mw = PageSpeedPipeline::new(pipeline.clone());
        routes.routes(move |route| {
            route.get("/", landing).middleware(mw.clone());
            route.get("/admin/dashboard", landing).middleware(mw);
        });
    })
    .create();
```

**How it works and pitfalls:** `PageSpeedPipeline` runs every selected transform in forward order after reading the response body once, avoiding duplicate allocations and middleware-ordering surprises. Requests to `/admin/dashboard` match `admin/*` and return untouched before the body is read.

## Recipe 2: Skip a single handler response without changing global config

**Goal:** Keep an HTML response verbatim (for example, a server-rendered email preview) on a route group where PageSpeed middleware is active.

```rust
use laravel::axum::response::Html;
use laravel::http::Response;
use laravel_rust_page_speed::SkipPageSpeed;

async fn email_preview() -> Response {
    let mut response = Response::new(Html(
        "<!DOCTYPE html><html><body><p style=\"color: red;\">Preview</p></body></html>",
    ));
    response.extensions_mut().insert(SkipPageSpeed);
    response
}
```

**How it works and pitfalls:** Every HTML middleware checks `SkipPageSpeed` before reading any body frames, so streamed or large opt-out responses incur no buffering cost.

## Recipe 3: Cache GET API responses and invalidate on writes

**Goal:** Cache `GET /api/items/{id}` responses in memory and purge matching collection and resource tags automatically when `POST /api/items/{id}` runs.

```rust
use laravel::foundation::Application;
use laravel::http::{Json, Response};
use laravel_rust_page_speed::core::api::ResponseCache;
use laravel_rust_page_speed::{ApiResponseCache, PageSpeedConfig, PageSpeedServiceProvider};

let cache_store = ResponseCache::new(512);

let _app = Application::configure()
    .with_providers(|p| {
        p.add(PageSpeedServiceProvider::new());
    })
    .with_config(|cfg, _| {
        if let Some(ps) = cfg.get_mut::<PageSpeedConfig>() {
            ps.api_cache_enabled = true;
            ps.api_cache_ttl = 120;
        }
    })
    .with_routing(move |routes, _| {
        let cache_mw = ApiResponseCache::new(cache_store.clone());
        routes.routes(move |route| {
            route
                .get("/api/items/42", || async {
                    Response::new(Json(serde_json::json!({ "id": 42 })))
                })
                .middleware(cache_mw.clone());
            route
                .post("/api/items/42", || async {
                    Response::new(Json(serde_json::json!({ "updated": true })))
                })
                .middleware(cache_mw);
        });
    })
    .create();
```

**How it works and pitfalls:** Dynamic path tagging normalizes numeric, hex, UUID, and ULID segments into `{id}` so mutations purge both specific item and collection keys. Requests with an `Authorization` header skip caching unless `api_cache_authenticated = true` is explicitly enabled.

## Recipe 4: Combine circuit breaker, security headers, ETag, and health check

**Goal:** Protect an upstream-backed API route with a circuit breaker, add API security headers and ETags, and expose `/health` with explicit probes.

```rust
use laravel::foundation::Application;
use laravel::http::{Json, Response};
use laravel_rust_page_speed::core::api::{
    CheckResult, CheckStatus, CircuitBreaker, CircuitBreakerConfig, HealthCheckConfig,
    HealthChecker,
};
use laravel_rust_page_speed::{
    ApiCircuitBreaker, ApiETag, ApiHealthCheck, ApiSecurityHeaders, PageSpeedServiceProvider,
};

let mut cb_cfg = CircuitBreakerConfig::default();
cb_cfg.enabled = true;
cb_cfg.failure_threshold = 3;
cb_cfg.timeout_seconds = 30;
let breaker = CircuitBreaker::new(cb_cfg);

let health = HealthChecker::new(HealthCheckConfig::default()).with_probe("database", || {
    CheckResult {
        status: CheckStatus::Ok,
        message: "reachable".to_owned(),
        response_time: Some("1ms".to_owned()),
    }
});

let _app = Application::configure()
    .with_providers(|p| {
        p.add(PageSpeedServiceProvider::new());
    })
    .with_routing(move |routes, _| {
        let cb_mw = ApiCircuitBreaker::new(breaker.clone());
        let health_mw = ApiHealthCheck::new(health.clone());
        routes.routes(move |route| {
            route
                .get("/api/catalog", || async {
                    Response::new(Json(serde_json::json!({ "items": [] })))
                })
                .middleware((ApiSecurityHeaders, ApiETag, cb_mw));
            route
                .get("/health", || async { Response::new("ok") })
                .middleware(health_mw);
        });
    })
    .create();
```

**How it works and pitfalls:** Once three consecutive `5xx` or slow responses hit `/api/catalog`, subsequent requests receive HTTP `503` with `X-Circuit-Breaker-State: open` and `Retry-After` without calling the handler until the timeout elapses.
