#![no_main]

use laravel_rust_page_speed_core::{
    Limits, Pipeline, collapse_whitespace_with_limits, defer_javascript_with_limits,
    elide_attributes_with_limits, inline_css_with_limits, insert_dns_prefetch_with_limits,
    remove_comments_with_limits, remove_quotes_with_limits, trim_urls_with_limits,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(html) = std::str::from_utf8(data) else {
        return;
    };
    let limits = Limits::new(64 * 1024);

    let _ = inline_css_with_limits(html, &limits);
    let _ = elide_attributes_with_limits(html, &limits);
    let _ = insert_dns_prefetch_with_limits(html, &limits);
    let _ = remove_comments_with_limits(html, &limits);
    let _ = trim_urls_with_limits(html, &limits);
    let _ = remove_quotes_with_limits(html, &limits);
    let _ = collapse_whitespace_with_limits(html, &limits);
    let _ = defer_javascript_with_limits(html, &limits);
    let _ = Pipeline::default().with_limits(limits).run(html);
});
