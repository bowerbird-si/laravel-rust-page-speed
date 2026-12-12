//! Security invariants, HTML5 safety edge cases, size bounds, and linear-time scaling tests.

use std::time::{Duration, Instant};

use laravel_rust_page_speed_core::api::{
    CheckResult, CheckStatus, CircuitBreaker, CircuitBreakerConfig, CircuitScope, CircuitState,
    EtagAlgorithm, HealthCheckConfig, HealthChecker, ResponseCache, compute_etag, etag_matches,
    minify_json_with_limits,
};
use laravel_rust_page_speed_core::{
    Limits, PageSpeedError, Pipeline, Transform, collapse_whitespace, collapse_whitespace_with_limits,
    defer_javascript, elide_attributes, inline_css, inline_css_with_limits, insert_dns_prefetch,
    is_html_eligible, remove_comments, remove_quotes, should_skip_path, trim_urls,
};

#[test]
fn size_limit_rejects_oversized_inputs() {
    let limits = Limits::new(64);
    let large = "<!DOCTYPE html><html><body>".to_owned() + &"a".repeat(100) + "</body></html>";

    assert!(matches!(
        inline_css_with_limits(&large, &limits),
        Err(PageSpeedError::InputTooLarge { .. })
    ));
    assert!(matches!(
        collapse_whitespace_with_limits(&large, &limits),
        Err(PageSpeedError::InputTooLarge { .. })
    ));
    assert!(matches!(
        minify_json_with_limits(&large, &limits),
        Err(PageSpeedError::InputTooLarge { .. })
    ));
    assert!(matches!(
        Pipeline::default().with_limits(limits).run(&large),
        Err(PageSpeedError::InputTooLarge { .. })
    ));
}

#[test]
fn inline_css_blocks_style_breakout_and_missing_head() {
    // Missing </head> must not strip inline styles.
    let no_head = "<div style=\"color: red;\">Hi</div>";
    assert_eq!(inline_css(no_head).expect("ok"), no_head);

    // Unsafe style values containing `</style>`, braces, angle brackets, or `@import` must stay inline.
    let breakout = "<!DOCTYPE html><html><head></head><body>\
        <div style=\"color:red;</style><script>alert(1)</script>\">A</div>\
        <div style=\"color:red}body{display:none\">B</div>\
        <div style=\"@import url(https://evil.example/x.css)\">C</div>\
        <div style=\"color: blue;\">Safe</div>\
        </body></html>";
    let out = inline_css(breakout).expect("ok");
    assert!(out.contains("style=\"color:red;</style><script>alert(1)</script>\""));
    assert!(out.contains("style=\"color:red}body{display:none\""));
    assert!(out.contains("style=\"@import url(https://evil.example/x.css)\""));
    assert!(out.contains("<style>.page_speed_1{ color: blue; }</style>"));
    assert!(out.contains("<div class=\"page_speed_1\">Safe</div>"));

    // Existing page_speed_1 class in HTML must not collide with generated IDs.
    let collision = "<!DOCTYPE html><html><head></head><body><p class=\"page_speed_1\" style=\"margin: 0;\">X</p></body></html>";
    let out_col = inline_css(collision).expect("ok");
    assert!(out_col.contains(".page_speed_2{ margin: 0; }"));
    assert!(out_col.contains("class=\"page_speed_1 page_speed_2\""));
}

#[test]
fn insert_dns_prefetch_rejects_malformed_and_userinfo_urls() {
    let html = "<!DOCTYPE html><html><head lang=\"en\"></head><body>\
        <a href=\"https://user:pass@secret.example.com/a\">Userinfo</a>\
        <a href='https://evil.example\" onload=\"alert(1)/x'>Bad</a>\
        <a href=\"https://valid.example.com/page\">Good</a>\
        <!-- <a href=\"https://commented.example.com/x\">Commented</a> -->\
        </body></html>";
    let out = insert_dns_prefetch(html).expect("ok");
    assert!(out.contains("<head lang=\"en\">\n<link rel=\"dns-prefetch\" href=\"//valid.example.com\">"));
    assert!(!out.contains("href=\"//secret.example.com\""));
    assert!(!out.contains("href=\"//evil.example"));
    assert!(!out.contains("href=\"//commented.example.com\""));
}

#[test]
fn remove_comments_never_turns_inert_text_into_markup_or_breaks_css_js() {
    // Inert `<` followed by comment then `script>` must NOT fuse into `<script>`.
    let html_fuse = "<!DOCTYPE html><html><body><p>< <!-- comment -->script>alert(1)</script></p>\
        <p><!<!-- x -->--</p><p>&<!-- x -->lt;</p></body></html>";
    let out_fuse = remove_comments(html_fuse).expect("ok");
    assert!(!out_fuse.contains("<script>alert(1)"));
    assert!(!out_fuse.contains("&lt;"));

    // CSS `url(//...)` and string literals must NOT be damaged; `//` is not a CSS comment.
    let css_html = "<!DOCTYPE html><html><head><style>\
        .bg { background: url(//cdn.example.com/a.png); content: \"/* keep */ // keep\"; }\
        /* remove me */\
        </style></head><body></body></html>";
    let out_css = remove_comments(css_html).expect("ok");
    assert!(out_css.contains("url(//cdn.example.com/a.png)"));
    assert!(out_css.contains("\"/* keep */ // keep\""));
    assert!(!out_css.contains("remove me"));

    // JS comment between identifiers must keep separator (`return/*c*/x` -> `return x`),
    // and non-JS `<script type="application/ld+json">` must stay untouched.
    let js_html = "<!DOCTYPE html><html><body>\
        <script>function f(){return/*c*/x;} var a = `t ${1 /* inner */} // keep`;</script>\
        <script type=\"application/ld+json\">{\"comment\":\"/* keep */ // keep\"}</script>\
        </body></html>";
    let out_js = remove_comments(js_html).expect("ok");
    assert!(out_js.contains("return x;"));
    assert!(out_js.contains("`t ${1 } // keep`"));
    assert!(out_js.contains("{\"comment\":\"/* keep */ // keep\"}"));

    // Removing a JS comment must never fuse `<` and `/script>` into `</script>`.
    let script_splice = "<script>var s = '<'/*c*/+'/script>'; var t = < /* c */ /script>;</script>";
    let out_splice = remove_comments(script_splice).expect("ok");
    assert_eq!(out_splice.matches("</script>").count(), 1);
}

#[test]
fn collapse_whitespace_preserves_rawtext_and_has_no_placeholder_injection() {
    let html = "<!DOCTYPE html><html><body>\
        <p>___PRESERVED_CONTENT_0___</p>\
        <pre>  keep   spaces\n  and lines</pre>\
        <textarea>  keep\n  textarea  </textarea>\
        <xmp>  keep <tags>  </xmp>\
        <script>\nconst a = 1\nconst b = 2\n</script>\
        <style>\n.a { content: \"a   b\"; }\n</style>\
        </body></html>";
    let out = collapse_whitespace(html).expect("ok");
    // Attacker-controlled placeholder text stays literal and is never substituted.
    assert!(out.contains("<p>___PRESERVED_CONTENT_0___</p>"));
    assert!(out.contains("<pre>  keep   spaces\n  and lines</pre>"));
    assert!(out.contains("<textarea>  keep\n  textarea  </textarea>"));
    assert!(out.contains("<xmp>  keep <tags>  </xmp>"));
    // JS ASI newlines preserved verbatim!
    assert!(out.contains("const a = 1\nconst b = 2"));
    assert!(out.contains("content: \"a   b\""));
}

#[test]
fn elide_trim_quotes_and_defer_stay_within_html_start_tags() {
    // ElideAttributes must not touch text nodes, scripts, or non-form `method="get"`.
    let elide_in = "<!DOCTYPE html><html><body>\
        <p> method=\"get\" disabled=true selected=1</p>\
        <div method=\"get\"></div>\
        <form method=\"get\"><input disabled=\"foo bar\"></form>\
        <script>var s = ' method=\"get\" disabled=true';</script>\
        </body></html>";
    let elide_out = elide_attributes(elide_in).expect("ok");
    assert!(elide_out.contains("<p> method=\"get\" disabled=true selected=1</p>"));
    assert!(elide_out.contains("<div method=\"get\"></div>"));
    assert!(elide_out.contains("<form><input disabled></form>"));
    assert!(elide_out.contains("var s = ' method=\"get\" disabled=true';"));

    // TrimUrls must not touch data-src or text/script.
    let trim_in = "<!DOCTYPE html><html><body>\
        <img data-src=\"https://keep.example/a.png\" src=\"https://trim.example/a.png\">\
        <a href=\"http:not-protocol-relative\">X</a>\
        <p>href=\"https://text.example/a\"</p>\
        </body></html>";
    let trim_out = trim_urls(trim_in).expect("ok");
    assert!(trim_out.contains("data-src=\"https://keep.example/a.png\""));
    assert!(trim_out.contains("src=\"//trim.example/a.png\""));
    assert!(trim_out.contains("href=\"http:not-protocol-relative\""));
    assert!(trim_out.contains("<p>href=\"https://text.example/a\"</p>"));

    // RemoveQuotes must preserve quotes when HTML5 requires them (empty, special chars, trailing `/`).
    let quotes_in = "<!DOCTYPE html><html><body>\
        <input type=\"\" name=\"a=b\" src=\"https://example.com/\">\
        <img src=\"a'b\" width=\"100\" alt=\"x/>y\"/>\
        </body></html>";
    let quotes_out = remove_quotes(quotes_in).expect("ok");
    assert!(quotes_out.contains("type=\"\""));
    assert!(quotes_out.contains("name=\"a=b\""));
    assert!(quotes_out.contains("src=\"https://example.com/\""));
    assert!(quotes_out.contains("src=\"a'b\""));
    assert!(quotes_out.contains("width=100"));
    assert!(quotes_out.contains("alt=\"x/>y\">"));

    // DeferJavascript must not touch inline `<script>` body strings or `data-src`.
    let defer_in = "<!DOCTYPE html><html><body>\
        <script>document.write('<script src=\"/inner.js\"><\\/script>');</script>\
        <script data-src=\"/lazy.js\">init();</script>\
        <script src=\"/real.js\"></script>\
        </body></html>";
    let defer_out = defer_javascript(defer_in).expect("ok");
    assert!(defer_out.contains("document.write('<script src=\"/inner.js\"><\\/script>');"));
    assert!(defer_out.contains("<script data-src=\"/lazy.js\">init();</script>"));
    assert!(defer_out.contains("<script src=\"/real.js\" defer></script>"));
}

#[test]
fn html_eligibility_rejects_unsafe_statuses_and_headers() {
    assert!(!is_html_eligible(204, [("Content-Type", "text/html")]));
    assert!(!is_html_eligible(304, [("Content-Type", "text/html")]));
    assert!(!is_html_eligible(206, [("Content-Type", "text/html")]));
    assert!(!is_html_eligible(102, [("Content-Type", "text/html")]));
    assert!(!is_html_eligible(
        200,
        [
            ("Content-Type", "text/html"),
            ("Content-Disposition", "attachment")
        ]
    ));
    assert!(!is_html_eligible(
        200,
        [("Content-Type", "text/html"), ("Content-Encoding", "gzip")]
    ));
    assert!(is_html_eligible(
        200,
        [
            ("Content-Type", "text/html; charset=utf-8"),
            ("Content-Encoding", "identity")
        ]
    ));
    assert!(!is_html_eligible(
        200,
        [("Content-Type", "text/html"), ("ETag", "\"abc\"")]
    ));
    assert!(!is_html_eligible(
        200,
        [
            ("Content-Type", "text/html"),
            ("Content-Security-Policy", "script-src 'sha256-xyz'")
        ]
    ));
    assert!(!is_html_eligible(200, [("Content-Type", "text/htmlish")]));
}

#[test]
fn skip_path_handles_percent_encoding_and_many_wildcards_linearly() {
    assert!(should_skip_path("/_debugbar/open", &["_debugbar/*"]));
    assert!(should_skip_path("/%5Fdebugbar/open", &["_debugbar/*"]));
    assert!(!should_skip_path("/%FFinvalid", &["*"]));

    let pattern = "a*".repeat(200) + "z";
    let input = "a".repeat(2000);
    let started = Instant::now();
    assert!(!should_skip_path(&input, &[pattern.as_str()]));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn adversarial_unclosed_markup_runs_in_linear_time() {
    let inputs = [
        "<div a=\"".repeat(5_000),
        "<!-- ".repeat(5_000),
        "<script>".to_owned() + &"/a".repeat(5_000),
        "<div ".repeat(5_000),
    ];
    let pipeline = Pipeline::default();
    for sample in &inputs {
        let started = Instant::now();
        let _ = pipeline.run(sample).expect("within 2 MiB limit");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "pipeline took too long on adversarial input"
        );
    }
}

#[test]
fn api_etag_cache_circuit_breaker_and_health_behavior() {
    // ETag weak & list matching
    let tag = compute_etag(b"hello", EtagAlgorithm::Sha256);
    assert!(etag_matches(&format!("W/{tag}"), &tag));
    assert!(etag_matches(&format!("\"other\", {tag}"), &tag));
    assert!(etag_matches("*", &tag));
    assert!(!etag_matches("\"other\"", &tag));

    // Bounded ResponseCache eviction & tag invalidation
    let cache = ResponseCache::new(2);
    let make = |body: &[u8]| laravel_rust_page_speed_core::api::CachedResponse {
        body: body.to_vec(),
        status: 200,
        headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
        cached_at_secs: 0,
        expires_at_secs: 0,
    };
    cache.put(
        "k1".to_owned(),
        make(b"1"),
        &["collection:users".to_owned()],
        Duration::from_secs(60),
    );
    cache.put(
        "k2".to_owned(),
        make(b"2"),
        &["collection:users".to_owned()],
        Duration::from_secs(60),
    );
    cache.put(
        "k3".to_owned(),
        make(b"3"),
        &["collection:posts".to_owned()],
        Duration::from_secs(60),
    );
    assert!(cache.get("k3").is_some());
    assert!(cache.invalidate_tags(&["collection:users".to_owned()]) >= 1);
    assert!(cache.get("k3").is_some());

    // CircuitBreaker closed -> open -> half_open -> closed
    let mut cb_cfg = CircuitBreakerConfig::default();
    cb_cfg.enabled = true;
    cb_cfg.failure_threshold = 2;
    cb_cfg.timeout_seconds = 30;
    cb_cfg.scope = CircuitScope::Endpoint;
    let cb = CircuitBreaker::new(cb_cfg);
    let cid = cb.circuit_id("GET", "/api/users", None);
    assert_eq!(cid, "GET:api/users");
    assert_eq!(cb.evaluate(&cid, Some(100)).state, CircuitState::Closed);
    cb.record_failure(&cid, false, Some(100));
    assert_eq!(cb.evaluate(&cid, Some(101)).state, CircuitState::Closed);
    cb.record_failure(&cid, false, Some(102));
    let open = cb.evaluate(&cid, Some(110));
    assert_eq!(open.state, CircuitState::Open);
    assert_eq!(open.retry_after_secs, 22);
    let half = cb.evaluate(&cid, Some(135));
    assert_eq!(half.state, CircuitState::HalfOpen);
    cb.record_success(&cid, true, Some(136));
    assert_eq!(cb.evaluate(&cid, Some(137)).state, CircuitState::Closed);

    // HealthChecker 200 vs 503 and caching
    let mut h_cfg = HealthCheckConfig::default();
    h_cfg.cache_results = true;
    let checker = HealthChecker::new(h_cfg)
        .with_probe("db", || CheckResult {
            status: CheckStatus::Ok,
            message: "ok".to_owned(),
            response_time: Some("1ms".to_owned()),
        })
        .with_probe("queue", || CheckResult {
            status: CheckStatus::Error,
            message: "down".to_owned(),
            response_time: None,
        });
    assert!(checker.matches_endpoint("/health"));
    let first = checker.run();
    assert_eq!(first.status_code, 503);
    assert_eq!(first.status, "unhealthy");
    assert!(!first.from_cache);
    let second = checker.run();
    assert!(second.from_cache);
    assert_eq!(second.status_code, 503);
}

#[test]
fn full_pipeline_runs_all_eight_transforms_cleanly() {
    let html = "<!DOCTYPE html>\n<html>\n<head>\n<!-- comment -->\n<title>Demo</title>\n</head>\n<body>\n\
        <form method=\"get\"><input type=\"text\" disabled=\"true\"/></form>\n\
        <div style=\"color: red;\"><a href=\"https://example.com/a\">Link</a></div>\n\
        <script src=\"https://cdn.example.com/app.js\"></script>\n\
        </body>\n</html>";
    let pipeline = Pipeline::default();
    assert_eq!(pipeline.transforms().len(), 8);
    assert_eq!(pipeline.transforms()[0], Transform::InlineCss);
    let out = pipeline.run(html).expect("pipeline ok");
    assert!(out.contains("<link rel=\"dns-prefetch\" href=\"//example.com\">"));
    assert!(out.contains("<link rel=\"dns-prefetch\" href=\"//cdn.example.com\">"));
    assert!(out.contains("<style>.page_speed_1{ color: red; }</style>"));
    assert!(out.contains("<form><input type=text disabled></form>"));
    assert!(out.contains("href=\"//example.com/a\""));
    assert!(out.contains("src=//cdn.example.com/app.js defer></script>"));
    assert!(!out.contains("<!-- comment -->"));
}
