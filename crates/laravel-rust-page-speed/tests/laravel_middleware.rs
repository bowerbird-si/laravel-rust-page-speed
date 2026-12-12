//! End-to-end Laravel for Rust 0.3 integration tests for `laravel-rust-page-speed`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration tests fail on setup errors"
)]

use std::collections::VecDeque;
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};

use http_body::Frame;
use http_body_util::BodyExt as _;
use laravel::axum::body::{Body, Bytes};
use laravel::axum::http::{HeaderMap, HeaderValue, StatusCode};
use laravel::axum::response::Html;
use laravel::foundation::{Application, ApplicationBuilder};
use laravel::http::{Download, IntoResponse, Json, Response, Streamed, header};
use laravel::testing::MakesHttpRequests;
use laravel_rust_page_speed::core::api::{
    CheckResult, CheckStatus, CircuitBreaker, CircuitBreakerConfig, HealthCheckConfig, HealthChecker,
    ResponseCache,
};
use laravel_rust_page_speed::{
    ApiCircuitBreaker, ApiETag, ApiHealthCheck, ApiPerformanceHeaders, ApiResponseCache,
    ApiResponseCompression, ApiSecurityHeaders, CacheUserId, CollapseWhitespace, DeferJavascript,
    ElideAttributes, InlineCss, InsertDnsPrefetch, MinifyJson, PageSpeedConfig, PageSpeedPipeline,
    PageSpeedServiceProvider, Pipeline, QueryCount, RemoveComments, RemoveQuotes, RouteName, SkipPageSpeed,
    TrimUrls,
};

fn test_app() -> (tempfile::TempDir, ApplicationBuilder) {
    let dir = tempfile::tempdir().expect("tempdir");
    let builder = Application::configure()
        .for_testing(dir.path())
        .with_providers(|providers| {
            providers.add(PageSpeedServiceProvider::new());
        });
    (dir, builder)
}

fn html_response(html: &str) -> Response {
    Response::new(Html(html.to_owned()))
}

fn json_response(value: serde_json::Value) -> Response {
    Response::new(Json(value))
}

const SAMPLE_HTML: &str = "<!DOCTYPE html>\n<html>\n<head>\n<!-- head comment -->\n<title>Demo</title>\n</head>\n<body>\n<div style=\"color: red;\"><a href=\"https://example.com/a\">Link</a></div>\n<form method=\"get\"><input type=\"text\" disabled=\"true\"/></form>\n<script src=\"https://cdn.example.com/app.js\"></script>\n</body>\n</html>";

#[tokio::test]
async fn provider_registers_config_defaults_and_enable_flag_controls_processing() {
    let (_dir, builder) = test_app();
    let app = builder
        .with_routing(|routes, _| {
            routes.routes(|route| {
                route
                    .get("/page", || async { html_response(SAMPLE_HTML) })
                    .middleware(TrimUrls);
            });
        })
        .create();

    let res = app.get("/page").await;
    res.assert_ok();
    assert!(res.text().contains("href=\"//example.com/a\""));

    // Disabled via config: response passes through unchanged.
    let (_dir2, builder2) = test_app();
    let app_disabled = builder2
        .with_config(|cfg, _| {
            if let Some(ps) = cfg.get_mut::<PageSpeedConfig>() {
                ps.enable = false;
            }
        })
        .with_routing(|routes, _| {
            routes.routes(|route| {
                route
                    .get("/page", || async { html_response(SAMPLE_HTML) })
                    .middleware(TrimUrls);
            });
        })
        .create();

    let res2 = app_disabled.get("/page").await;
    res2.assert_ok();
    assert_eq!(res2.text(), SAMPLE_HTML);
}

#[tokio::test]
async fn all_eight_html_middlewares_and_pipeline_work_end_to_end() {
    let (_dir, builder) = test_app();
    let app = builder
        .with_routing(|routes, _| {
            routes.routes(|route| {
                route
                    .get("/chained", || async { html_response(SAMPLE_HTML) })
                    .middleware((DeferJavascript, CollapseWhitespace, RemoveQuotes, TrimUrls))
                    .middleware((RemoveComments, InsertDnsPrefetch, ElideAttributes, InlineCss));
                route
                    .get("/pipeline", || async { html_response(SAMPLE_HTML) })
                    .middleware(PageSpeedPipeline::new(Pipeline::default()));
            });
        })
        .create();

    let chained = app.get("/chained").await;
    chained.assert_ok();
    let body = chained.text();
    assert!(body.contains("<style>.page_speed_1{ color: red; }</style>"));
    assert!(body.contains("<link rel=\"dns-prefetch\" href=\"//example.com\">"));
    assert!(body.contains("<form><input type=text disabled></form>"));
    assert!(body.contains("src=//cdn.example.com/app.js defer></script>"));
    assert!(!body.contains("<!-- head comment -->"));

    let pipe = app.get("/pipeline").await;
    pipe.assert_ok();
    assert!(
        pipe.text()
            .contains("<style>.page_speed_1{ color: red; }</style>")
    );
    assert!(
        pipe.text()
            .contains("<link rel=\"dns-prefetch\" href=\"//cdn.example.com\">")
    );
}

#[tokio::test]
async fn skips_routes_non_html_downloads_streams_opt_out_and_updates_content_length() {
    let (_dir, builder) = test_app();
    let app = builder
        .with_routing(|routes, _| {
            routes.routes(|route| {
                route
                    .get("/_debugbar/open", || async { html_response(SAMPLE_HTML) })
                    .middleware(TrimUrls);
                route
                    .get("/files/report.pdf", || async { html_response(SAMPLE_HTML) })
                    .middleware(TrimUrls);
                route
                    .get("/json", || async {
                        json_response(serde_json::json!({ "url": "https://example.com" }))
                    })
                    .middleware(TrimUrls);
                route
                    .get("/download", || async {
                        Download::new("page.html", SAMPLE_HTML.as_bytes().to_vec()).into_response()
                    })
                    .middleware(TrimUrls);
                route
                    .get("/stream", || async {
                        Streamed::new(futures_util::stream::once(async {
                            SAMPLE_HTML.as_bytes().to_vec()
                        }))
                        .content_type("text/html; charset=utf-8")
                        .into_response()
                    })
                    .middleware(TrimUrls);
                route
                    .get("/opt-out", || async {
                        let mut res = html_response(SAMPLE_HTML);
                        res.extensions_mut().insert(SkipPageSpeed);
                        res
                    })
                    .middleware(TrimUrls);
                route
                    .get("/with-length", || async {
                        let mut res = html_response(SAMPLE_HTML);
                        res.headers_mut().insert(
                            header::CONTENT_LENGTH,
                            HeaderValue::from_str(&SAMPLE_HTML.len().to_string()).expect("len"),
                        );
                        res
                    })
                    .middleware(RemoveComments);
            });
        })
        .create();

    assert_eq!(app.get("/_debugbar/open").await.text(), SAMPLE_HTML);
    assert_eq!(app.get("/files/report.pdf").await.text(), SAMPLE_HTML);

    let json_res = app.get("/json").await;
    assert!(json_res.text().contains("https://example.com"));

    assert_eq!(app.get("/download").await.text(), SAMPLE_HTML);
    assert_eq!(app.get("/stream").await.text(), SAMPLE_HTML);
    assert_eq!(app.get("/opt-out").await.text(), SAMPLE_HTML);

    let len_res = app.get("/with-length").await;
    let body_len = len_res.text().len().to_string();
    assert_eq!(
        len_res
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()),
        Some(body_len.as_str())
    );
}

#[tokio::test]
async fn oversized_and_trailer_bodies_never_buffer_past_limit_and_replay_losslessly() {
    struct CustomFrames {
        frames: VecDeque<Frame<Bytes>>,
        polled: Arc<AtomicUsize>,
        hint_exact: u64,
    }

    impl http_body::Body for CustomFrames {
        type Data = Bytes;
        type Error = Infallible;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
            self.polled.fetch_add(1, Ordering::Relaxed);
            Poll::Ready(self.frames.pop_front().map(Ok))
        }

        fn size_hint(&self) -> http_body::SizeHint {
            http_body::SizeHint::with_exact(self.hint_exact)
        }
    }

    // 1. Over-limit exact body skips immediately without reading.
    let (_dir, builder) = test_app();
    let app = builder
        .with_config(|cfg, _| {
            if let Some(ps) = cfg.get_mut::<PageSpeedConfig>() {
                ps.max_response_bytes = 32;
            }
        })
        .with_routing(|routes, _| {
            routes.routes(|route| {
                route
                    .get("/big", || async { html_response(SAMPLE_HTML) })
                    .middleware(TrimUrls);
            });
        })
        .create();
    assert_eq!(app.get("/big").await.text(), SAMPLE_HTML);

    // 2. Lying size_hint or trailer frame stops early and replays every frame intact.
    for with_trailer in [false, true] {
        let polled = Arc::new(AtomicUsize::new(0));
        let mut trailer_map = HeaderMap::new();
        trailer_map.insert("x-digest", HeaderValue::from_static("ok"));

        let second = if with_trailer {
            Frame::trailers(trailer_map.clone())
        } else {
            Frame::data(Bytes::from_static(b"0123456789abcdef"))
        };

        let body = Body::new(CustomFrames {
            frames: VecDeque::from([
                Frame::data(Bytes::from_static(b"<html>")),
                second,
                Frame::data(Bytes::from_static(b"</html>")),
            ]),
            polled: Arc::clone(&polled),
            hint_exact: 4,
        });

        let (_dir_t, builder_t) = test_app();
        let app_t = builder_t
            .with_config(|cfg, _| {
                if let Some(ps) = cfg.get_mut::<PageSpeedConfig>() {
                    ps.max_response_bytes = 10;
                }
            })
            .with_routing(|routes, _| {
                let mut cell = Some(body);
                routes.routes(move |route| {
                    let b = cell.take().expect("body");
                    let shared = Arc::new(tokio::sync::Mutex::new(Some(b)));
                    route
                        .get("/replay", move || {
                            let shared = Arc::clone(&shared);
                            async move {
                                let body = shared.lock().await.take().expect("once");
                                let mut res = laravel::axum::http::Response::new(body);
                                res.headers_mut()
                                    .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
                                Response::from_http(res)
                            }
                        })
                        .middleware(TrimUrls);
                });
            })
            .create();

        let res = app_t.get("/replay").await;
        assert_eq!(res.status(), 200);
        assert!(polled.load(Ordering::Relaxed) >= 2);
        let text = res.text();
        assert!(text.starts_with("<html>"));
        assert!(text.ends_with("</html>"));
    }

    let streamed = Body::from_stream(futures_util::stream::once(async {
        Ok::<_, Infallible>(Bytes::from_static(b"streamed-chunk"))
    }));
    assert!(http_body::Body::size_hint(&streamed).exact().is_none());
    let collected = streamed.collect().await.expect("collect").to_bytes();
    assert_eq!(collected.as_ref(), b"streamed-chunk");
}

#[tokio::test]
async fn debug_metrics_and_api_middlewares_work_end_to_end() {
    let cache = ResponseCache::new(64);
    let mut cb_cfg = CircuitBreakerConfig::default();
    cb_cfg.enabled = true;
    cb_cfg.failure_threshold = 2;
    cb_cfg.timeout_seconds = 60;
    let breaker = CircuitBreaker::new(cb_cfg);
    let checker = HealthChecker::new(HealthCheckConfig::default()).with_probe("db", || CheckResult {
        status: CheckStatus::Ok,
        message: "ok".to_owned(),
        response_time: Some("1ms".to_owned()),
    });

    let fail_counter = Arc::new(AtomicUsize::new(0));
    let fc_route = Arc::clone(&fail_counter);
    let cache_hits_handler = Arc::new(AtomicUsize::new(0));
    let ch_route = Arc::clone(&cache_hits_handler);

    let (_dir, builder) = test_app();
    let app = builder
        .with_config(|cfg, _| {
            cfg.app.debug = true;
            if let Some(ps) = cfg.get_mut::<PageSpeedConfig>() {
                ps.api_track_queries = true;
                ps.api_query_threshold = 2;
                ps.api_show_compression_metrics = true;
                ps.api_cache_enabled = true;
                ps.api_circuit_breaker_enabled = true;
            }
        })
        .with_routing(move |routes, _| {
            let fc = Arc::clone(&fc_route);
            let ch = Arc::clone(&ch_route);
            routes.routes(move |route| {
                route
                    .get("/debug-html", || async { html_response(SAMPLE_HTML) })
                    .middleware(CollapseWhitespace);

                route
                    .get("/api/minify", || async {
                        let mut r = Response::new("{\n  \"a\": 1,\n  \"url\": \"https://example.com/x\"\n}");
                        r.headers_mut()
                            .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
                        r
                    })
                    .middleware(MinifyJson);

                route
                    .get("/api/etag", || async {
                        json_response(serde_json::json!({ "id": 1, "name": "Test" }))
                    })
                    .middleware(ApiETag);

                route
                    .get("/api/secure", || async {
                        json_response(serde_json::json!({ "ok": true }))
                    })
                    .middleware(ApiSecurityHeaders);

                route
                    .get("/api/compress", || async {
                        let payload: Vec<_> = (0..50)
                            .map(|i| serde_json::json!({ "id": i, "text": "lorem ipsum dolor sit amet" }))
                            .collect();
                        json_response(serde_json::Value::Array(payload))
                    })
                    .middleware(ApiResponseCompression);

                route
                    .get("/api/perf", || async {
                        let mut r = json_response(serde_json::json!({ "ok": true }));
                        r.extensions_mut().insert(QueryCount(5));
                        r
                    })
                    .middleware(ApiPerformanceHeaders);

                let cache_mw = ApiResponseCache::new(cache.clone());
                let ch_get = Arc::clone(&ch);
                route
                    .get("/api/items/42", move || {
                        let ch_get = Arc::clone(&ch_get);
                        async move {
                            let n = ch_get.fetch_add(1, Ordering::SeqCst) + 1;
                            json_response(serde_json::json!({ "call": n }))
                        }
                    })
                    .middleware(cache_mw.clone());
                route
                    .post("/api/items/42", || async {
                        json_response(serde_json::json!({ "updated": true }))
                    })
                    .middleware(cache_mw);

                let cb_mw = ApiCircuitBreaker::new(breaker.clone());
                route
                    .get("/api/flaky", move || {
                        let fc = Arc::clone(&fc);
                        async move {
                            fc.fetch_add(1, Ordering::SeqCst);
                            let mut r = json_response(serde_json::json!({ "err": true }));
                            *r.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
                            r
                        }
                    })
                    .middleware(cb_mw);

                let health_mw = ApiHealthCheck::new(checker.clone());
                route
                    .get("/health", || async { Response::new("fallback") })
                    .middleware(health_mw);
            });
        })
        .create();

    // Capture tracing events to verify `log_performance_metrics` emits a DEBUG `PageSpeed` event.
    struct DebugLogCapture(Arc<std::sync::Mutex<Vec<String>>>);
    impl tracing::Subscriber for DebugLogCapture {
        fn enabled(&self, meta: &tracing::Metadata<'_>) -> bool {
            meta.level() <= &tracing::Level::DEBUG
        }
        fn register_callsite(
            &self,
            meta: &'static tracing::Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            if self.enabled(meta) {
                tracing::subscriber::Interest::always()
            } else {
                tracing::subscriber::Interest::never()
            }
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            struct MsgVisitor(String);
            impl tracing::field::Visit for MsgVisitor {
                fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                    if !self.0.is_empty() {
                        self.0.push(' ');
                    }
                    self.0.push_str(&format!("{}={:?}", field.name(), value));
                }
            }
            let mut v = MsgVisitor(String::new());
            event.record(&mut v);
            self.0.lock().expect("lock").push(v.0);
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    let captured_logs = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let subscriber = DebugLogCapture(Arc::clone(&captured_logs));
    let dispatch = tracing::Dispatch::new(subscriber);
    let _guard = tracing::dispatcher::set_default(&dispatch);
    tracing::callsite::rebuild_interest_cache();

    let debug_res = app.get("/debug-html").await;
    debug_res.assert_ok();
    let debug_body = debug_res.text();
    assert!(debug_body.len() < SAMPLE_HTML.len());
    assert!(!debug_body.contains("<!-- meta -->"));
    assert_eq!(
        debug_res.header("content-length"),
        Some(debug_body.len().to_string().as_str())
    );
    drop(_guard);
    {
        let logs = captured_logs.lock().expect("lock");
        assert!(
            logs.iter()
                .any(|l| l.contains("PageSpeed") && l.contains("CollapseWhitespace")),
            "expected PageSpeed debug metrics log, got: {logs:?}"
        );
    }

    let min_res = app.get("/api/minify").await;
    min_res.assert_ok();
    assert_eq!(min_res.text(), "{\"a\":1,\"url\":\"https://example.com/x\"}");

    let etag_res = app.get("/api/etag").await;
    etag_res.assert_ok();
    let etag = etag_res.header("etag").expect("etag header").to_owned();
    assert!(etag.starts_with('"') && etag.ends_with('"'));
    assert!(etag_res.headers().contains_key(header::CACHE_CONTROL));

    let not_mod = app.get("/api/etag").header("If-None-Match", &etag).await;
    assert_eq!(not_mod.status(), 304);
    assert!(not_mod.text().is_empty());

    let sec_http = app.get("/api/secure").await;
    assert_eq!(sec_http.header("x-content-type-options"), Some("nosniff"));
    assert!(sec_http.header("strict-transport-security").is_none());

    let sec_https = app.get("https://api.example.test/api/secure").await;
    assert!(sec_https.header("strict-transport-security").is_some());

    let comp_res = app.get("/api/compress").header("Accept-Encoding", "gzip").await;
    assert_eq!(comp_res.header("content-encoding"), Some("gzip"));
    assert_eq!(comp_res.header("vary"), Some("Accept-Encoding"));
    assert!(comp_res.header("x-compression-savings").is_some());
    let orig_len: usize = comp_res
        .header("x-original-size")
        .expect("x-original-size")
        .parse()
        .expect("usize");
    let comp_len: usize = comp_res
        .header("x-compressed-size")
        .expect("x-compressed-size")
        .parse()
        .expect("usize");
    assert!(comp_len < orig_len);
    assert_eq!(
        comp_res.header("content-length"),
        Some(comp_len.to_string().as_str())
    );

    let perf = app.get("/api/perf").await;
    assert!(perf.header("x-response-time").is_some());
    assert!(perf.header("x-request-id").is_some());
    assert_eq!(perf.header("x-query-count"), Some("5"));
    assert_eq!(
        perf.header("x-performance-warning"),
        Some("High query count detected")
    );

    let c1 = app.get("/api/items/42").await;
    assert_eq!(c1.header("x-cache-status"), Some("MISS"));
    assert_eq!(c1.text(), "{\"call\":1}");

    let c2 = app.get("/api/items/42").await;
    assert_eq!(c2.header("x-cache-status"), Some("HIT"));
    assert_eq!(c2.text(), "{\"call\":1}");

    let _ = app.post("/api/items/42").await;
    let c3 = app.get("/api/items/42").await;
    assert_eq!(c3.header("x-cache-status"), Some("MISS"));
    assert_eq!(c3.text(), "{\"call\":2}");

    assert_eq!(app.get("/api/flaky").await.status(), 500);
    assert_eq!(app.get("/api/flaky").await.status(), 500);
    assert_eq!(fail_counter.load(Ordering::SeqCst), 2);
    let open_res = app.get("/api/flaky").await;
    assert_eq!(open_res.status(), 503);
    assert_eq!(open_res.header("x-circuit-breaker-state"), Some("open"));
    assert!(open_res.headers().contains_key(header::RETRY_AFTER));
    assert_eq!(fail_counter.load(Ordering::SeqCst), 2);

    let health = app.get("/health").await;
    health.assert_ok();
    let health_json: serde_json::Value = serde_json::from_str(&health.text()).expect("json");
    assert_eq!(health_json["status"], "healthy");
    assert_eq!(health_json["checks"]["db"]["status"], "ok");
}

#[tokio::test]
async fn api_cache_enforces_isolation_rfc9111_and_preserves_security_headers() {
    let cache = ResponseCache::new(64);
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_public = Arc::clone(&hits);
    let hits_user = Arc::clone(&hits);
    let hits_vary = Arc::clone(&hits);
    let hits_private = Arc::clone(&hits);
    let hits_set_cookie = Arc::clone(&hits);
    let hits_partial = Arc::clone(&hits);

    let (_dir, builder) = test_app();
    let app = builder
        .with_config(|cfg, _| {
            if let Some(ps) = cfg.get_mut::<PageSpeedConfig>() {
                ps.api_cache_enabled = true;
                ps.api_cache_vary_headers = vec!["Accept-Language".to_owned()];
            }
        })
        .with_routing(move |routes, _| {
            let cache_mw = ApiResponseCache::new(cache.clone());
            let hp = Arc::clone(&hits_public);
            let hv = Arc::clone(&hits_vary);
            let hpriv = Arc::clone(&hits_private);
            let hsc = Arc::clone(&hits_set_cookie);
            let hpart = Arc::clone(&hits_partial);

            routes.routes(move |route| {
                route
                    .get("/api/public", move || {
                        let hp = Arc::clone(&hp);
                        async move {
                            let n = hp.fetch_add(1, Ordering::SeqCst) + 1;
                            let mut r = json_response(serde_json::json!({ "n": n }));
                            r.headers_mut().insert(
                                header::X_CONTENT_TYPE_OPTIONS,
                                HeaderValue::from_static("nosniff"),
                            );
                            r
                        }
                    })
                    .middleware(cache_mw.clone());

                route
                    .get("/api/vary-uncovered", move || {
                        let hv = Arc::clone(&hv);
                        async move {
                            let n = hv.fetch_add(1, Ordering::SeqCst) + 1;
                            let mut r = json_response(serde_json::json!({ "n": n }));
                            r.headers_mut()
                                .insert(header::VARY, HeaderValue::from_static("X-Custom-Tenant"));
                            r
                        }
                    })
                    .middleware(cache_mw.clone());

                route
                    .get("/api/private", move || {
                        let hpriv = Arc::clone(&hpriv);
                        async move {
                            let n = hpriv.fetch_add(1, Ordering::SeqCst) + 1;
                            let mut r = json_response(serde_json::json!({ "n": n }));
                            r.headers_mut().insert(
                                header::CACHE_CONTROL,
                                HeaderValue::from_static("private, max-age=60"),
                            );
                            r
                        }
                    })
                    .middleware(cache_mw.clone());

                route
                    .get("/api/set-cookie", move || {
                        let hsc = Arc::clone(&hsc);
                        async move {
                            let n = hsc.fetch_add(1, Ordering::SeqCst) + 1;
                            let mut r = json_response(serde_json::json!({ "n": n }));
                            r.headers_mut()
                                .insert(header::SET_COOKIE, HeaderValue::from_static("sid=abc; HttpOnly"));
                            r
                        }
                    })
                    .middleware(cache_mw.clone());

                route
                    .get("/api/partial", move || {
                        let hpart = Arc::clone(&hpart);
                        async move {
                            let n = hpart.fetch_add(1, Ordering::SeqCst) + 1;
                            let mut r = json_response(serde_json::json!({ "n": n }));
                            *r.status_mut() = StatusCode::PARTIAL_CONTENT;
                            r
                        }
                    })
                    .middleware(cache_mw.clone());

                route
                    .get("/api/vary-star", || async {
                        let mut r = json_response(serde_json::json!({ "star": true }));
                        r.headers_mut()
                            .insert(header::VARY, HeaderValue::from_static("*"));
                        r
                    })
                    .middleware(cache_mw);
            });
        })
        .create();

    // 1. Public response cached; security headers preserved on HIT.
    let p1 = app.get("/api/public").header("Origin", "https://a.example").await;
    assert_eq!(p1.header("x-cache-status"), Some("MISS"));
    let p2 = app.get("/api/public").header("Origin", "https://a.example").await;
    assert_eq!(p2.header("x-cache-status"), Some("HIT"));
    assert_eq!(p2.text(), p1.text());
    assert_eq!(p2.header("x-content-type-options"), Some("nosniff"));

    // 2. Different Origin gets its own cache key (no cross-origin poisoning).
    let p_other_origin = app.get("/api/public").header("Origin", "https://b.example").await;
    assert_eq!(p_other_origin.header("x-cache-status"), Some("MISS"));
    assert_ne!(p_other_origin.text(), p1.text());

    // 3. Cookie, Authorization, and Proxy-Authorization requests bypass cache completely.
    let cookie_res = app.get("/api/public").header("Cookie", "session=secret").await;
    assert!(cookie_res.header("x-cache-status").is_none());
    let auth_res = app.get("/api/public").header("Authorization", "Bearer tok").await;
    assert!(auth_res.header("x-cache-status").is_none());
    let proxy_auth_res = app
        .get("/api/public")
        .header("Proxy-Authorization", "Basic abc")
        .await;
    assert!(proxy_auth_res.header("x-cache-status").is_none());

    // 4. Request `Cache-Control: no-cache`, `no-store`, and `Pragma: no-cache` bypass cache.
    for (hdr, val) in [
        ("Cache-Control", "no-cache"),
        ("Cache-Control", "no-store"),
        ("Pragma", "no-cache"),
    ] {
        let bypass = app
            .get("/api/public")
            .header("Origin", "https://a.example")
            .header(hdr, val)
            .await;
        assert!(
            bypass.header("x-cache-status").is_none(),
            "{hdr}: {val} must bypass"
        );
    }

    // 4b. Absent vs empty configured `Vary` header (`Accept-Language`) must use distinct cache keys.
    let lang_absent = app.get("/api/public").header("Origin", "https://v.example").await;
    assert_eq!(lang_absent.header("x-cache-status"), Some("MISS"));
    let lang_empty = app
        .get("/api/public")
        .header("Origin", "https://v.example")
        .header("Accept-Language", "")
        .await;
    assert_eq!(lang_empty.header("x-cache-status"), Some("MISS"));
    assert_ne!(lang_absent.text(), lang_empty.text());

    // 5. Response with uncovered Vary, `private`, `Set-Cookie`, or 206 is never stored.
    let v1 = app.get("/api/vary-uncovered").await;
    let v2 = app.get("/api/vary-uncovered").await;
    assert!(v1.header("x-cache-status").is_none());
    assert_ne!(v1.text(), v2.text());

    let pr1 = app.get("/api/private").await;
    let pr2 = app.get("/api/private").await;
    assert!(pr1.header("x-cache-status").is_none());
    assert_ne!(pr1.text(), pr2.text());

    let sc1 = app.get("/api/set-cookie").await;
    let sc2 = app.get("/api/set-cookie").await;
    assert!(sc1.header("x-cache-status").is_none());
    assert_ne!(sc1.text(), sc2.text());

    let pt1 = app.get("/api/partial").await;
    let pt2 = app.get("/api/partial").await;
    assert!(pt1.header("x-cache-status").is_none());
    assert_ne!(pt1.text(), pt2.text());

    let vs1 = app.get("/api/vary-star").await;
    let vs2 = app.get("/api/vary-star").await;
    assert!(vs1.header("x-cache-status").is_none());
    assert!(vs2.header("x-cache-status").is_none());

    // 6. Per-user mode isolates users and bypasses when CacheUserId is missing.
    #[derive(Clone, Copy)]
    struct InjectUserFromHeader;
    impl laravel::http::Middleware for InjectUserFromHeader {
        async fn handle(
            &self,
            mut request: laravel::http::Request,
            next: laravel::http::Next,
        ) -> laravel::Result<Response> {
            if let Some(uid) = request
                .headers()
                .get("x-test-user")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
            {
                request.extensions_mut().insert(CacheUserId(uid));
            }
            Ok(next.run(request).await)
        }
    }

    let user_cache = ResponseCache::new(32);
    let (_dir_u, builder_u) = test_app();
    let app_u = builder_u
        .with_config(|cfg, _| {
            if let Some(ps) = cfg.get_mut::<PageSpeedConfig>() {
                ps.api_cache_enabled = true;
                ps.api_cache_per_user = true;
                ps.api_cache_authenticated = true;
            }
        })
        .with_routing(move |routes, _| {
            let hu = Arc::clone(&hits_user);
            let cmw = ApiResponseCache::new(user_cache.clone());
            routes.routes(move |route| {
                route
                    .get("/api/me", move || {
                        let hu = Arc::clone(&hu);
                        async move {
                            let n = hu.fetch_add(1, Ordering::SeqCst) + 1;
                            let mut r = json_response(serde_json::json!({ "n": n }));
                            r.headers_mut().insert(
                                header::CACHE_CONTROL,
                                HeaderValue::from_static("private, max-age=60"),
                            );
                            r
                        }
                    })
                    .middleware((InjectUserFromHeader, cmw));
            });
        })
        .create();

    // Missing CacheUserId -> bypass (never shares a guest bucket)
    let g1 = app_u.get("/api/me").await;
    let g2 = app_u.get("/api/me").await;
    assert!(g1.header("x-cache-status").is_none());
    assert_ne!(g1.text(), g2.text());

    // User A and User B get isolated cache entries even with Cookie header present
    let a1 = app_u
        .get("/api/me")
        .header("Cookie", "sid=a")
        .header("x-test-user", "alice")
        .await;
    assert_eq!(a1.header("x-cache-status"), Some("MISS"));
    let a2 = app_u
        .get("/api/me")
        .header("Cookie", "sid=a")
        .header("x-test-user", "alice")
        .await;
    assert_eq!(a2.header("x-cache-status"), Some("HIT"));
    assert_eq!(a2.text(), a1.text());

    let b1 = app_u
        .get("/api/me")
        .header("Cookie", "sid=b")
        .header("x-test-user", "bob")
        .await;
    assert_eq!(b1.header("x-cache-status"), Some("MISS"));
    assert_ne!(b1.text(), a1.text());
}

#[tokio::test]
async fn api_guards_etag_policy_circuit_config_route_scope_slow_perf_and_csp_work() {
    #[derive(Clone, Copy)]
    struct InjectRouteName(&'static str);
    impl laravel::http::Middleware for InjectRouteName {
        async fn handle(
            &self,
            mut request: laravel::http::Request,
            next: laravel::http::Next,
        ) -> laravel::Result<Response> {
            request.extensions_mut().insert(RouteName(self.0.to_owned()));
            Ok(next.run(request).await)
        }
    }

    let (_dir, builder) = test_app();
    let app = builder
        .with_config(|cfg, _| {
            if let Some(ps) = cfg.get_mut::<PageSpeedConfig>() {
                ps.api_slow_request_threshold = 0;
                ps.api_circuit_breaker_enabled = true;
                ps.api_circuit_breaker_threshold = 1;
                ps.api_circuit_breaker_scope = "route".to_owned();
            }
        })
        .with_routing(|routes, _| {
            let cb_from_cfg = ApiCircuitBreaker::from_config();
            routes.routes(move |route| {
                // ApiETag must preserve an explicit `no-cache, private` Cache-Control policy.
                route
                    .get("/api/etag-nocache", || async {
                        let mut r = json_response(serde_json::json!({ "ok": true }));
                        r.headers_mut().insert(
                            header::CACHE_CONTROL,
                            HeaderValue::from_static("no-cache, private"),
                        );
                        r
                    })
                    .middleware(ApiETag);

                // MinifyJson must skip responses with `Cache-Control: no-transform` or `ETag`.
                route
                    .get("/api/minify-guarded", || async {
                        let mut r = Response::new("{\n  \"keep\": 1\n}");
                        r.headers_mut()
                            .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
                        r.headers_mut()
                            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-transform"));
                        r
                    })
                    .middleware(MinifyJson);

                // Compression must skip responses to credentialed requests without `public`.
                route
                    .get("/api/compress-secret", || async {
                        let payload: Vec<_> = (0..50)
                            .map(|i| serde_json::json!({ "id": i, "secret": "sensitive-token-value" }))
                            .collect();
                        json_response(serde_json::Value::Array(payload))
                    })
                    .middleware(ApiResponseCompression);

                // Slow request performance warning.
                route
                    .get("/api/slow", || async {
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                        json_response(serde_json::json!({ "ok": true }))
                    })
                    .middleware(ApiPerformanceHeaders);

                // Circuit breaker configured dynamically from PageSpeedConfig with RouteName scope.
                route
                    .get("/api/named-fail", || async {
                        let mut r = json_response(serde_json::json!({ "err": true }));
                        *r.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
                        r
                    })
                    .middleware((InjectRouteName("orders.show"), cb_from_cfg));

                // HTML InlineCss & PageSpeedPipeline respect CSP style-src-attr/elem and meta hashes.
                route
                    .get("/csp-style-split", || async {
                        let mut r = html_response(
                            "<!DOCTYPE html><html><head></head><body><div style=\"color: red;\">A</div></body></html>",
                        );
                        r.headers_mut().insert(
                            header::CONTENT_SECURITY_POLICY,
                            HeaderValue::from_static("style-src-attr 'none'; style-src-elem 'unsafe-inline'"),
                        );
                        r
                    })
                    .middleware(PageSpeedPipeline::default());

                route
                    .get("/csp-meta-hash", || async {
                        html_response(
                            "<!DOCTYPE html><html><head><meta http-equiv=\"Content-Security-Policy\" content=\"script-src 'sha256-abc'\"></head><body><!-- keep --><script>// keep\nvar x=1;</script></body></html>",
                        )
                    })
                    .middleware(PageSpeedPipeline::default());
            });
        })
        .create();

    let etag_res = app.get("/api/etag-nocache").await;
    assert_eq!(etag_res.header("cache-control"), Some("no-cache, private"));
    // Quoted comma/wildcard in If-None-Match must NOT return 304.
    let no_304 = app
        .get("/api/etag-nocache")
        .header("If-None-Match", "\"a,*,b\"")
        .await;
    assert_eq!(no_304.status(), 200);

    let guarded_min = app.get("/api/minify-guarded").await;
    assert_eq!(guarded_min.text(), "{\n  \"keep\": 1\n}");

    let comp_cred = app
        .get("/api/compress-secret")
        .header("Accept-Encoding", "gzip")
        .header("Cookie", "sid=123")
        .await;
    assert!(comp_cred.header("content-encoding").is_none());

    let slow = app.get("/api/slow").await;
    assert_eq!(
        slow.header("x-performance-warning"),
        Some("Slow request detected")
    );

    let cb1 = app.get("/api/named-fail").await;
    assert_eq!(cb1.status(), 500);
    assert_eq!(cb1.header("x-circuit-breaker-id"), Some("orders.show"));
    let cb2 = app.get("/api/named-fail").await;
    assert_eq!(cb2.status(), 503);
    assert_eq!(cb2.header("x-circuit-breaker-state"), Some("open"));

    let csp_split = app.get("/csp-style-split").await;
    assert!(csp_split.text().contains("style=\"color: red;\""));
    assert!(!csp_split.text().contains("<style>"));

    let csp_meta = app.get("/csp-meta-hash").await;
    assert!(csp_meta.text().contains("<!-- keep -->"));
    assert!(csp_meta.text().contains("// keep"));
}
