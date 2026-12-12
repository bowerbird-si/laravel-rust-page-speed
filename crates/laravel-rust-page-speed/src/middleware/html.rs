//! HTML optimization middlewares for Laravel for Rust.
//!
//! Each middleware corresponds to one PHP middleware in `renatomarinho/laravel-page-speed` and
//! delegates its transformation to `laravel-rust-page-speed-core`.

use std::time::Instant;

use laravel::axum::body::Body;
use laravel::http::{Middleware, Next, Request, Response};
use laravel_rust_page_speed_core::{
    Pipeline, Transform, csp_allows_inline_css_hoist, has_meta_csp_hashes, is_html_eligible,
    meta_csp_allows_inline_css_hoist, should_skip_path,
};

use crate::body::{ReadOutcome, read_bounded, rebuild_response, set_content_length};
use crate::config::{PageSpeedConfig, current_config, is_app_debug};

/// Response extension that instructs all PageSpeed HTML middlewares to leave a response untouched.
///
/// ```no_run
/// use laravel::axum::response::Html;
/// use laravel::http::Response;
/// use laravel_rust_page_speed::SkipPageSpeed;
///
/// let mut response = Response::new(Html("<p>Keep verbatim</p>"));
/// response.extensions_mut().insert(SkipPageSpeed);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkipPageSpeed;

/// Extracts safe inline `style="..."` attributes into a `<style>` block in `<head>`.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\InlineCss`.
#[derive(Clone, Copy, Debug, Default)]
pub struct InlineCss;

impl Middleware for InlineCss {
    fn handle(&self, request: Request, next: Next) -> impl Future<Output = laravel::Result<Response>> + Send {
        run_single(Transform::InlineCss, "InlineCss", request, next)
    }
}

/// Removes `method="get"` on `<form>` elements and simplifies `disabled`/`selected` attributes.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ElideAttributes`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ElideAttributes;

impl Middleware for ElideAttributes {
    fn handle(&self, request: Request, next: Next) -> impl Future<Output = laravel::Result<Response>> + Send {
        run_single(Transform::ElideAttributes, "ElideAttributes", request, next)
    }
}

/// Injects `<link rel="dns-prefetch">` tags into `<head>` for external resource domains.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\InsertDNSPrefetch`.
#[derive(Clone, Copy, Debug, Default)]
pub struct InsertDnsPrefetch;

impl Middleware for InsertDnsPrefetch {
    fn handle(&self, request: Request, next: Next) -> impl Future<Output = laravel::Result<Response>> + Send {
        run_single(Transform::InsertDnsPrefetch, "InsertDnsPrefetch", request, next)
    }
}

/// Removes HTML, CSS (`<style>`), and JavaScript (`<script>`) comments safely.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\RemoveComments`.
#[derive(Clone, Copy, Debug, Default)]
pub struct RemoveComments;

impl Middleware for RemoveComments {
    fn handle(&self, request: Request, next: Next) -> impl Future<Output = laravel::Result<Response>> + Send {
        run_single(Transform::RemoveComments, "RemoveComments", request, next)
    }
}

/// Converts `http://` and `https://` URLs in `src`, `href`, and `action` attributes to `//`.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\TrimUrls`.
#[derive(Clone, Copy, Debug, Default)]
pub struct TrimUrls;

impl Middleware for TrimUrls {
    fn handle(&self, request: Request, next: Next) -> impl Future<Output = laravel::Result<Response>> + Send {
        run_single(Transform::TrimUrls, "TrimUrls", request, next)
    }
}

/// Removes trailing `/>` on HTML5 void elements and safe double quotes on targeted attributes.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\RemoveQuotes`.
#[derive(Clone, Copy, Debug, Default)]
pub struct RemoveQuotes;

impl Middleware for RemoveQuotes {
    fn handle(&self, request: Request, next: Next) -> impl Future<Output = laravel::Result<Response>> + Send {
        run_single(Transform::RemoveQuotes, "RemoveQuotes", request, next)
    }
}

/// Removes comments and collapses redundant HTML whitespace while preserving formatted elements.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\CollapseWhitespace`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CollapseWhitespace;

impl Middleware for CollapseWhitespace {
    fn handle(&self, request: Request, next: Next) -> impl Future<Output = laravel::Result<Response>> + Send {
        run_single(Transform::CollapseWhitespace, "CollapseWhitespace", request, next)
    }
}

/// Adds `defer` to external `<script src="...">` elements unless opted out.
///
/// Port of `VinkiusLabs\LaravelPageSpeed\Middleware\DeferJavascript`.
#[derive(Clone, Copy, Debug, Default)]
pub struct DeferJavascript;

impl Middleware for DeferJavascript {
    fn handle(&self, request: Request, next: Next) -> impl Future<Output = laravel::Result<Response>> + Send {
        run_single(Transform::DeferJavascript, "DeferJavascript", request, next)
    }
}

/// Runs a [`Pipeline`] of multiple HTML transforms in a single middleware pass.
#[derive(Clone, Debug, Default)]
pub struct PageSpeedPipeline {
    pipeline: Pipeline,
}

impl PageSpeedPipeline {
    /// Wraps an existing [`Pipeline`].
    #[must_use]
    pub fn new(pipeline: Pipeline) -> Self {
        Self { pipeline }
    }
}

impl Middleware for PageSpeedPipeline {
    fn handle(&self, request: Request, next: Next) -> impl Future<Output = laravel::Result<Response>> + Send {
        let pipeline = self.pipeline.clone();
        async move {
            let config = current_config();
            let path = request.path().to_owned();
            let mut response = next.run(request).await;
            let header_allows_inline_css = csp_allows_inline_css_hoist(response.headers());
            apply_html_middleware(
                &mut response,
                &config,
                &path,
                "PageSpeedPipeline",
                |html, limits| {
                    let allow_hoist = header_allows_inline_css && meta_csp_allows_inline_css_hoist(html);
                    if allow_hoist {
                        pipeline.clone().with_limits(limits).run(html)
                    } else {
                        let filtered: Vec<Transform> = pipeline
                            .transforms()
                            .iter()
                            .copied()
                            .filter(|&t| t != Transform::InlineCss)
                            .collect();
                        Pipeline::new(filtered).with_limits(limits).run(html)
                    }
                },
            )
            .await?;
            Ok(response)
        }
    }
}

async fn run_single(
    transform: Transform,
    name: &'static str,
    request: Request,
    next: Next,
) -> laravel::Result<Response> {
    let config = current_config();
    let path = request.path().to_owned();
    let mut response = next.run(request).await;
    if transform == Transform::InlineCss && !csp_allows_inline_css_hoist(response.headers()) {
        return Ok(response);
    }
    apply_html_middleware(&mut response, &config, &path, name, |html, limits| {
        if transform == Transform::InlineCss && !meta_csp_allows_inline_css_hoist(html) {
            return Ok(html.to_owned());
        }
        transform.apply(html, &limits)
    })
    .await?;
    Ok(response)
}

async fn apply_html_middleware<F>(
    response: &mut Response,
    config: &PageSpeedConfig,
    path: &str,
    middleware_name: &'static str,
    transform: F,
) -> laravel::Result<()>
where
    F: FnOnce(
        &str,
        laravel_rust_page_speed_core::Limits,
    ) -> Result<String, laravel_rust_page_speed_core::PageSpeedError>,
{
    if !config.enable || should_skip_path(path, &config.skip) {
        return Ok(());
    }

    if !is_html_eligible(response.status().as_u16(), response.headers()) {
        return Ok(());
    }

    let (mut parts, body) = std::mem::take(response).into_http().into_parts();

    if parts.extensions.get::<SkipPageSpeed>().is_some() {
        *response = rebuild_response(parts, body);
        return Ok(());
    }

    let bytes = match read_bounded(body, config.max_response_bytes).await? {
        ReadOutcome::Buffered(bytes) => bytes,
        ReadOutcome::Passthrough(passthrough) => {
            *response = rebuild_response(parts, passthrough);
            return Ok(());
        }
    };

    if bytes.is_empty() {
        *response = rebuild_response(parts, Body::from(bytes));
        return Ok(());
    }

    let Ok(html) = std::str::from_utf8(&bytes) else {
        *response = rebuild_response(parts, Body::from(bytes));
        return Ok(());
    };

    if has_meta_csp_hashes(html) {
        *response = rebuild_response(parts, Body::from(bytes));
        return Ok(());
    }

    let original_size = html.len();
    let started = is_app_debug().then(Instant::now);

    let output = match transform(html, config.limits()) {
        Ok(out) => out,
        Err(_) => {
            *response = rebuild_response(parts, Body::from(bytes));
            return Ok(());
        }
    };

    if let Some(started) = started {
        log_performance_metrics(middleware_name, started, original_size, output.len());
    }

    if output.len() != original_size {
        set_content_length(&mut parts.headers, output.len(), false)?;
    }

    *response = rebuild_response(parts, Body::from(output));
    Ok(())
}

/// Logs middleware reduction and timing at `DEBUG` level when `app.debug` is enabled, matching
/// PHP's `PageSpeed::logPerformanceMetrics`.
fn log_performance_metrics(
    middleware_name: &'static str,
    started: Instant,
    original_size: usize,
    final_size: usize,
) {
    let process_time_ms = started.elapsed().as_secs_f64() * 1000.0;
    let reduction = if original_size > 0 {
        ((1.0 - (final_size as f64 / original_size as f64)) * 10000.0).round() / 100.0
    } else {
        0.0
    };

    if process_time_ms > 1.0 || reduction.abs() > 1.0 {
        tracing::debug!(
            middleware = middleware_name,
            time_ms = (process_time_ms * 100.0).round() / 100.0,
            original_kb = ((original_size as f64 / 1024.0) * 100.0).round() / 100.0,
            final_kb = ((final_size as f64 / 1024.0) * 100.0).round() / 100.0,
            reduction = format!("{reduction}%"),
            bytes_saved = (original_size as i64) - (final_size as i64),
            "PageSpeed"
        );
    }
}
