#![no_main]

use laravel_rust_page_speed_core::{
    Limits, Pipeline, collapse_whitespace_with_limits, defer_javascript_with_limits,
    elide_attributes_with_limits, inline_css_with_limits, insert_dns_prefetch_with_limits,
    remove_comments_with_limits, remove_quotes_with_limits, trim_urls_with_limits,
};
use libfuzzer_sys::fuzz_target;

fn count_ci(haystack: &str, needle: &[u8]) -> usize {
    haystack
        .as_bytes()
        .windows(needle.len())
        .filter(|w| w.eq_ignore_ascii_case(needle))
        .count()
}

fuzz_target!(|data: &[u8]| {
    let Ok(html) = std::str::from_utf8(data) else {
        return;
    };
    let limits = Limits::new(64 * 1024);
    let orig_close_script = count_ci(html, b"</script");
    let orig_close_style = count_ci(html, b"</style");

    if let Ok(out) = inline_css_with_limits(html, &limits) {
        assert!(out.len() <= html.len().saturating_mul(4).saturating_add(4096));
    }
    if let Ok(out) = elide_attributes_with_limits(html, &limits) {
        assert!(out.len() <= html.len());
    }
    if let Ok(out) = insert_dns_prefetch_with_limits(html, &limits) {
        assert!(out.len() <= html.len().saturating_mul(4).saturating_add(4096));
    }
    if let Ok(out) = remove_comments_with_limits(html, &limits) {
        assert!(count_ci(&out, b"</script") <= orig_close_script);
        assert!(count_ci(&out, b"</style") <= orig_close_style);
    }
    if let Ok(out) = trim_urls_with_limits(html, &limits) {
        assert!(out.len() <= html.len());
    }
    if let Ok(out) = remove_quotes_with_limits(html, &limits) {
        assert!(out.len() <= html.len());
    }
    if let Ok(out) = collapse_whitespace_with_limits(html, &limits) {
        assert!(count_ci(&out, b"</script") <= orig_close_script);
        assert!(count_ci(&out, b"</style") <= orig_close_style);
    }
    if let Ok(out) = defer_javascript_with_limits(html, &limits) {
        assert!(out.len() <= html.len().saturating_mul(2).saturating_add(1024));
    }
    let _ = Pipeline::default().with_limits(limits).run(html);
});
