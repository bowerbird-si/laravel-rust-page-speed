//! Isolated integration test verifying `PageSpeed` DEBUG metrics logging when `app.debug` is on.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration tests fail on setup errors"
)]

use std::sync::{Arc, Mutex};

use laravel::axum::http::HeaderValue;
use laravel::foundation::Application;
use laravel::http::{Response, header};
use laravel::testing::MakesHttpRequests;
use laravel_rust_page_speed::{CollapseWhitespace, PageSpeedServiceProvider};

struct GlobalDebugCapture(Arc<Mutex<Vec<String>>>);

impl tracing::Subscriber for GlobalDebugCapture {
    fn enabled(&self, meta: &tracing::Metadata<'_>) -> bool {
        meta.level() <= &tracing::Level::DEBUG
    }

    fn register_callsite(&self, meta: &'static tracing::Metadata<'static>) -> tracing::subscriber::Interest {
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
        let mut visitor = MsgVisitor(String::new());
        event.record(&mut visitor);
        self.0.lock().expect("lock").push(visitor.0);
    }

    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[tokio::test]
async fn debug_metrics_logs_pagespeed_event_when_app_debug_is_enabled() {
    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    tracing::subscriber::set_global_default(GlobalDebugCapture(Arc::clone(&captured)))
        .expect("single-test binary sets global subscriber once");

    let dir = tempfile::tempdir().expect("tempdir");
    let sample = "<!DOCTYPE html>\n<html>\n<head>\n    <!-- meta -->\n    <title>Demo</title>\n</head>\n<body>\n    <p>Hello    world</p>\n</body>\n</html>";

    let app = Application::configure()
        .for_testing(dir.path())
        .with_providers(|providers| {
            providers.add(PageSpeedServiceProvider::new());
        })
        .with_config(|cfg, _| {
            cfg.app.debug = true;
        })
        .with_routing(move |routes, _| {
            routes.routes(move |route| {
                route
                    .get("/debug-html", move || async move {
                        let mut res = Response::new(sample);
                        res.headers_mut().insert(
                            header::CONTENT_TYPE,
                            HeaderValue::from_static("text/html; charset=utf-8"),
                        );
                        res
                    })
                    .middleware(CollapseWhitespace);
            });
        })
        .create();

    let res = app.get("/debug-html").await;
    res.assert_ok();
    let body = res.text();
    assert!(body.len() < sample.len());
    assert!(!body.contains("<!-- meta -->"));
    assert_eq!(
        res.header("content-length"),
        Some(body.len().to_string().as_str())
    );

    let logs = captured.lock().expect("lock");
    assert!(
        logs.iter()
            .any(|l| l.contains("PageSpeed") && l.contains("CollapseWhitespace")),
        "expected PageSpeed debug metrics log, got: {logs:?}"
    );
}
