//! Compile- and behaviour-checks for snippets in `docs/cookbook.md` and `docs/home.toml`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "doc snippet verification tests fail on setup errors"
)]

use laravel::axum::response::Html;
use laravel::foundation::Application;
use laravel::http::{Json, Response};
use laravel::testing::MakesHttpRequests;
use laravel_rust_page_speed::core::api::{
    CheckResult, CheckStatus, CircuitBreaker, CircuitBreakerConfig, HealthCheckConfig, HealthChecker,
    ResponseCache,
};
use laravel_rust_page_speed::{
    ApiCircuitBreaker, ApiETag, ApiHealthCheck, ApiResponseCache, ApiSecurityHeaders, PageSpeedConfig,
    PageSpeedPipeline, PageSpeedServiceProvider, Pipeline, SkipPageSpeed, Transform,
};

#[tokio::test]
async fn cookbook_single_pass_pipeline_and_custom_skip() {
    let dir = tempfile::tempdir().expect("tempdir");
    let pipeline = Pipeline::new(vec![
        Transform::InlineCss,
        Transform::InsertDnsPrefetch,
        Transform::RemoveComments,
        Transform::CollapseWhitespace,
    ]);

    let app = Application::configure()
        .for_testing(dir.path())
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
                route
                    .get("/", || async {
                        Response::new(Html(
                            "<!DOCTYPE html><html><head><!-- note --><title>Home</title></head>\
                             <body><div style=\"margin: 0;\"><a href=\"https://example.com\">Link</a></div></body></html>",
                        ))
                    })
                    .middleware(mw.clone());
                route
                    .get("/admin/dashboard", || async {
                        Response::new(Html(
                            "<!DOCTYPE html><html><head><!-- keep --></head><body><p>Admin</p></body></html>",
                        ))
                    })
                    .middleware(mw);
            });
        })
        .create();

    let home = app.get("/").await;
    home.assert_ok();
    assert!(home.text().contains("<style>.page_speed_1{ margin: 0; }</style>"));
    assert!(
        home.text()
            .contains("<link rel=\"dns-prefetch\" href=\"//example.com\">")
    );
    assert!(!home.text().contains("<!-- note -->"));

    let admin = app.get("/admin/dashboard").await;
    admin.assert_ok();
    assert!(admin.text().contains("<!-- keep -->"));
}

#[tokio::test]
async fn cookbook_skip_single_response_extension() {
    let dir = tempfile::tempdir().expect("tempdir");
    let app = Application::configure()
        .for_testing(dir.path())
        .with_providers(|p| {
            p.add(PageSpeedServiceProvider::new());
        })
        .with_routing(|routes, _| {
            routes.routes(|route| {
                route
                    .get("/preview", || async {
                        let mut response = Response::new(Html(
                            "<!DOCTYPE html><html><head></head><body><p style=\"color: red;\">Preview</p></body></html>",
                        ));
                        response.extensions_mut().insert(SkipPageSpeed);
                        response
                    })
                    .middleware(PageSpeedPipeline::new(Pipeline::default()));
            });
        })
        .create();

    let res = app.get("/preview").await;
    res.assert_ok();
    assert!(res.text().contains("style=\"color: red;\""));
}

#[tokio::test]
async fn cookbook_api_cache_and_resilient_endpoint() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cache_store = ResponseCache::new(512);
    let mut cb_cfg = CircuitBreakerConfig::default();
    cb_cfg.enabled = true;
    cb_cfg.failure_threshold = 3;
    cb_cfg.timeout_seconds = 30;
    let breaker = CircuitBreaker::new(cb_cfg);
    let health = HealthChecker::new(HealthCheckConfig::default()).with_probe("database", || CheckResult {
        status: CheckStatus::Ok,
        message: "reachable".to_owned(),
        response_time: Some("1ms".to_owned()),
    });

    let app = Application::configure()
        .for_testing(dir.path())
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
            let cb_mw = ApiCircuitBreaker::new(breaker.clone());
            let health_mw = ApiHealthCheck::new(health.clone());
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

    assert_eq!(
        app.get("/api/items/42").await.header("x-cache-status"),
        Some("MISS")
    );
    assert_eq!(
        app.get("/api/items/42").await.header("x-cache-status"),
        Some("HIT")
    );
    let _ = app.post("/api/items/42").await;
    assert_eq!(
        app.get("/api/items/42").await.header("x-cache-status"),
        Some("MISS")
    );

    let catalog = app.get("/api/catalog").await;
    catalog.assert_ok();
    assert!(catalog.header("etag").is_some());
    assert_eq!(catalog.header("x-content-type-options"), Some("nosniff"));

    let health_res = app.get("/health").await;
    health_res.assert_ok();
    assert_eq!(health_res.json()["status"], "healthy");
}
