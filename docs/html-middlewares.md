# HTML middlewares

Every HTML middleware wraps a standalone transform from `laravel-rust-page-speed-core`, runs in a single linear pass without regular expressions, and leaves streamed, oversized, and non-HTML responses untouched.

## The eight HTML transforms

| Middleware | Core function | What it does |
| --- | --- | --- |
| `InlineCss` | `inline_css` | Moves safe `style="..."` attributes into a `<style>` block before `</head>` using deterministic `.page_speed_N` classes and consolidates exact `class` attributes while keeping `ng-class`, `:class`, `v-bind:class`, and `data-*-class` intact. |
| `ElideAttributes` | `elide_attributes` | Removes `method="get"` / `method=get` on `<form>` elements and simplifies `disabled=<val>` and `selected=<val>` to boolean form inside HTML start tags. |
| `InsertDnsPrefetch` | `insert_dns_prefetch` | Extracts validated external `http://` and `https://` hosts from resource attributes (`link`, `img`, `a`, `iframe`, `video`, `audio`, `source`, and `script[src]`) and inserts `<link rel="dns-prefetch" href="//host">` after `<head...>`. |
| `RemoveComments` | `remove_comments` | Removes HTML comments (keeping IE conditional comments), CSS `/* ... */` comments inside `<style>`, and JavaScript `/* ... */` and `//` comments inside JavaScript `<script>` blocks while preserving strings, template literals, regex literals, URLs, and non-JS `<script>` types. |
| `TrimUrls` | `trim_urls` | Strips `http:` and `https:` from exact `src`, `href`, and `action` attributes whose value begins with `http://` or `https://`, keeping `xmlns`, `data-src`, and script contents untouched. |
| `RemoveQuotes` | `remove_quotes` | Removes self-closing `/>` on HTML5 void elements (preserving SVG and non-void elements) and removes double quotes from `src`, `width`, `height`, `name`, `charset`, `align`, `border`, `crossorigin`, and `type` when unquoted HTML5 syntax is valid. |
| `CollapseWhitespace` | `collapse_whitespace` | Runs `remove_comments` and collapses redundant HTML whitespace on documents containing `<html` or `<!doctype`, keeping a single space between indented sibling tags (`> <`) and preserving `<pre>`, `<code>`, `<textarea>`, `<xmp>`, `<plaintext>`, `<script>`, `<style>`, and attribute values verbatim. |
| `DeferJavascript` | `defer_javascript` | Appends `defer` to `<script>` start tags with an exact `src` attribute unless `defer` or `data-pagespeed-no-defer` is present. Inline scripts are never modified. |

## Single-pass pipeline

`PageSpeedPipeline` runs a `Pipeline` of transforms in order while reading and rebuilding the response body only once:

```rust
use laravel_rust_page_speed::{PageSpeedPipeline, Pipeline, Transform};

let pipeline = Pipeline::new(vec![
    Transform::InlineCss,
    Transform::InsertDnsPrefetch,
    Transform::RemoveComments,
    Transform::CollapseWhitespace,
    Transform::DeferJavascript,
]);
let _middleware = PageSpeedPipeline::new(pipeline);
```

`Pipeline::default()` runs all eight transforms in the recommended order: `InlineCss`, `ElideAttributes`, `InsertDnsPrefetch`, `RemoveComments`, `TrimUrls`, `RemoveQuotes`, `CollapseWhitespace`, `DeferJavascript`.

## Middleware registration order

When registering individual middleware on a route or group, remember that response middleware execute **inside-out** (last registered runs first on the response). For example, `InsertDnsPrefetch` needs to inspect `http://` and `https://` URLs before `TrimUrls` turns them into `//` URLs, so register `TrimUrls` outside `InsertDnsPrefetch` (or use `PageSpeedPipeline`, which always runs in forward vector order).

## Skipping individual responses

Handlers can opt a specific response out of all HTML PageSpeed middlewares by attaching the `SkipPageSpeed` extension:

```rust
use laravel::axum::response::Html;
use laravel::http::Response;
use laravel_rust_page_speed::SkipPageSpeed;

async fn printable_report() -> Response {
    let mut response = Response::new(Html("<pre>Exact layout</pre>"));
    response.extensions_mut().insert(SkipPageSpeed);
    response
}
```

## Error handling

Core transform functions return `Result<String, PageSpeedError>`. When input exceeds `Limits::max_input_bytes`, they return `PageSpeedError::InputTooLarge { actual, max }`. Inside HTTP middleware, oversized or non-UTF-8 bodies pass through untouched rather than failing the request.
