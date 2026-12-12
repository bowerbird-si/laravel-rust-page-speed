# Getting started

Install `laravel-rust-page-speed`, run the framework-free HTML optimization pipeline, and register the service provider and middleware in a Laravel for Rust application.

## Prerequisites

- Rust 1.99 or newer (edition 2024).
- Laravel for Rust 0.3 when using the HTTP middleware adapter (`laravel-rust-page-speed-core` works without the framework).

## Installation

Add the crate to `Cargo.toml`:

```toml
[dependencies]
laravel-rust-page-speed = { git = "https://github.com/bowerbird-si/laravel-rust-page-speed" }
```

To use only the framework-free HTML transforms and API helpers without pulling in `laravel-rust`, depend on `laravel-rust-page-speed-core` instead:

```toml
[dependencies]
laravel-rust-page-speed-core = { git = "https://github.com/bowerbird-si/laravel-rust-page-speed" }
```

## Quick start

Run the default eight-stage HTML pipeline on a document string (matches [`examples/quickstart.rs`](../crates/laravel-rust-page-speed/examples/quickstart.rs)):

```rust
use laravel_rust_page_speed::Pipeline;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let html = r#"<!DOCTYPE html>
<html>
<head>
    <!-- meta comment -->
    <title>Welcome</title>
</head>
<body>
    <div style="color: red; padding: 10px;">
        <a href="https://example.com/docs">Docs</a>
    </div>
    <form method="get">
        <input type="text" disabled="true"/>
    </form>
    <script src="https://cdn.example.com/app.js"></script>
</body>
</html>"#;

    let optimized = Pipeline::default().run(html)?;
    println!("{optimized}");
    Ok(())
}
```

## Laravel for Rust setup

Register `PageSpeedServiceProvider` and attach the middleware you want to routes or middleware groups (matches [`examples/application.rs`](../crates/laravel-rust-page-speed/examples/application.rs)):

```rust
use laravel::axum::response::Html;
use laravel::foundation::Application;
use laravel::http::{Json, Response};
use laravel_rust_page_speed::{
    ApiETag, ApiSecurityHeaders, CollapseWhitespace, DeferJavascript, ElideAttributes, InlineCss,
    InsertDnsPrefetch, PageSpeedServiceProvider, RemoveComments, RemoveQuotes, TrimUrls,
};

async fn home() -> Response {
    Response::new(Html(
        "<!DOCTYPE html><html><head><title>App</title></head>\
         <body><!-- comment --><div style=\"color: blue;\">Hello</div></body></html>",
    ))
}

async fn api_status() -> Response {
    Response::new(Json(serde_json::json!({ "status": "ok" })))
}

fn main() {
    let _app = Application::configure()
        .with_providers(|providers| {
            providers.add(PageSpeedServiceProvider::new());
        })
        .with_routing(|routes, _| {
            routes.routes(|route| {
                // Response middleware run inside-out (LIFO), so register inner stages last.
                route
                    .get("/", home)
                    .middleware((DeferJavascript, CollapseWhitespace, RemoveQuotes, TrimUrls))
                    .middleware((RemoveComments, InsertDnsPrefetch, ElideAttributes, InlineCss));
                route
                    .get("/api/status", api_status)
                    .middleware((ApiSecurityHeaders, ApiETag));
            });
        })
        .create();
}
```

If you want all eight HTML transforms to run in a single body read, use [`PageSpeedPipeline`](html-middlewares.md#single-pass-pipeline) instead of stacking eight individual middleware layers.

## Next

- Read [HTML middlewares](html-middlewares.md) for what each transform changes and preserves.
- Read [API middlewares](api-middlewares.md) for JSON minification, ETags, compression, headers, caching, circuit breaking, and health checks.
- Read [Configuration](configuration.md) for environment variables, skip patterns, and byte limits.
