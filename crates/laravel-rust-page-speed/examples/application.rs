//! Laravel for Rust application setup with `PageSpeedServiceProvider` and HTML/API middlewares.
//!
//! This example compiles in CI without starting a server.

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
