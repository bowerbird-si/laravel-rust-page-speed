#![no_main]

use laravel_rust_page_speed_core::Limits;
use laravel_rust_page_speed_core::api::{
    CompressionConfig, DynamicTaggingConfig, EtagAlgorithm, accepts_gzip,
    build_dynamic_path_tags, compress_gzip_if_smaller, compute_etag, etag_matches,
    minify_json_with_limits,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let etag = compute_etag(data, EtagAlgorithm::Md5);
    let _ = compute_etag(data, EtagAlgorithm::Sha1);
    let _ = compute_etag(data, EtagAlgorithm::Sha256);

    if data.len() <= 32 * 1024 {
        let _ = compress_gzip_if_smaller(data, &CompressionConfig::default());
    }

    if let Ok(s) = std::str::from_utf8(data) {
        let _ = minify_json_with_limits(s, &Limits::new(32 * 1024));
        let _ = etag_matches(s, &etag);
        let _ = accepts_gzip(s);
        let _ = build_dynamic_path_tags(s, &DynamicTaggingConfig::default());
    }
});
