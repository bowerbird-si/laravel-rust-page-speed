//! Security invariants, HTML5 safety edge cases, size bounds, and linear-time scaling tests.

use std::time::{Duration, Instant};

use laravel_rust_page_speed_core::api::{
    CheckResult, CheckStatus, CircuitBreaker, CircuitBreakerConfig, CircuitScope, CircuitState,
    EtagAlgorithm, HealthCheckConfig, HealthChecker, ResponseCache, compute_etag, etag_matches,
    etag_matches_header_bytes, etag_matches_headers, minify_json, minify_json_with_limits,
};
use laravel_rust_page_speed_core::{
    Limits, PageSpeedError, Pipeline, Transform, collapse_whitespace, collapse_whitespace_with_limits,
    csp_allows_inline_css_hoist, defer_javascript, elide_attributes, has_meta_csp_hashes, inline_css,
    inline_css_with_limits, insert_dns_prefetch, is_api_transform_eligible, is_html_eligible,
    meta_csp_allows_inline_css_hoist, remove_comments, remove_quotes, should_skip_path, trim_urls,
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
fn inline_css_guards_values_classes_foreign_subtrees_and_head() {
    // Missing </head> leaves document unchanged.
    let no_head = "<div style=\"color: red;\">Hi</div>";
    assert_eq!(inline_css(no_head).expect("ok"), no_head);

    // Unsafe style values (closing tags, braces, CSS comments, entities, escapes, `@import`)
    // remain inline instead of being hoisted into `<style>`.
    let guarded = "<!DOCTYPE html><html><head></head><body>\
        <div style=\"color:red;</style><p>x</p>\">A</div>\
        <div style=\"color:red}body{color:blue\">B</div>\
        <div style=\"@import url(https://example.test/x.css)\">C</div>\
        <div style=\"color:red; /* unterminated\">D</div>\
        <div style=\"font-family:&quot;Fira&quot;\">E</div>\
        <div style=\"content:'\\7d'\">F</div>\
        <div style=\"color: blue;\">Safe</div>\
        </body></html>";
    let out = inline_css(guarded).expect("ok");
    assert!(out.contains("style=\"color:red;</style><p>x</p>\""));
    assert!(out.contains("style=\"color:red}body{color:blue\""));
    assert!(out.contains("style=\"@import url(https://example.test/x.css)\""));
    assert!(out.contains("style=\"color:red; /* unterminated\""));
    assert!(out.contains("style=\"font-family:&quot;Fira&quot;\""));
    assert!(out.contains("style=\"content:'\\7d'\""));
    assert!(out.contains("<style>.page_speed_1{ color: blue; }</style>"));
    assert!(out.contains("<div class=\"page_speed_1\">Safe</div>"));

    // Existing page_speed_1 class in HTML must not collide with generated IDs.
    let collision = "<!DOCTYPE html><html><head></head><body><p class=\"page_speed_1\" style=\"margin: 0;\">X</p></body></html>";
    let out_col = inline_css(collision).expect("ok");
    assert!(out_col.contains(".page_speed_2{ margin: 0; }"));
    assert!(out_col.contains("class=\"page_speed_1 page_speed_2\""));

    // Single-quoted, unquoted, and duplicate `class` attributes: no duplicate class added, and
    // later ignored duplicate `class` attributes are never promoted. Duplicate `style` attributes
    // and CSS string newlines are left inline; unquoted attr before `/>` preserves separator.
    let quote_styles = "<!DOCTYPE html><html><head></head><body>\
        <div class='alpha' style=\"color: green;\">Single</div>\
        <div class=beta style=\"color: green;\">Unquoted</div>\
        <div class=\"first\" class=\"ignored\" style=\"color: green;\">Dup</div>\
        <div style=\"color: green;\" style=\"color: purple;\">DupStyle</div>\
        <div style=\"content:'a\nb'\">BadStr</div>\
        <img class=\"pic\" src=/img style=\"color: green;\"/>\
        <svg><rect style=\"fill: red;\"/></svg>\
        </body></html>";
    let out_qs = inline_css(quote_styles).expect("ok");
    assert!(out_qs.contains("<div class='alpha page_speed_1'>Single</div>"));
    assert!(out_qs.contains("<div class=\"beta page_speed_1\">Unquoted</div>"));
    assert!(out_qs.contains("<div class=\"first page_speed_1\" class=\"ignored\">Dup</div>"));
    assert!(out_qs.contains("<div style=\"color: green;\" style=\"color: purple;\">DupStyle</div>"));
    assert!(out_qs.contains("<div style=\"content:'a\nb'\">BadStr</div>"));
    assert!(out_qs.contains("<img class=\"pic page_speed_1\" src=/img />"));
    assert!(out_qs.contains("<svg><rect style=\"fill: red;\"/></svg>"));
}

#[test]
fn html5_scanner_alignment_protects_rawtext_end_tags_and_attributes() {
    // Leading `=` in attribute name is part of the name (`=style`), never promoted to `style`.
    let leading_eq =
        "<!DOCTYPE html><html><head></head><body><div =style=\"color: red;\">X</div></body></html>";
    assert_eq!(inline_css(leading_eq).expect("ok"), leading_eq);

    // Self-closing rawtext `<script/>` and `<iframe>` rawtext are not scanned as normal markup.
    let rawtext = "<!DOCTYPE html><html><head></head><body>\
        <script/>var s = \"<!-- keep -->\";</script>\
        <iframe src=\"/a\"><a href=\"https://example.test/x\">fallback</a></iframe>\
        </body></html>";
    let out_raw = Pipeline::default().run(rawtext).expect("ok");
    assert!(out_raw.contains("var s = \"<!-- keep -->\";"));
    assert!(out_raw.contains("<a href=\"https://example.test/x\">fallback</a>"));

    // Quoted `>` inside an end-tag attribute must not expose inert content as a start tag.
    let end_tag_attr =
        "<!DOCTYPE html><html><body></div a=\"><img src=https://example.test/a>\"></body></html>";
    assert_eq!(trim_urls(end_tag_attr).expect("ok"), end_tag_attr);

    // Unquoted attribute value keeps its trailing `/` (not treated as self-closing).
    let unquoted_slash = "<!DOCTYPE html><html><body><img src=https://example.test/img/></body></html>";
    assert_eq!(remove_quotes(unquoted_slash).expect("ok"), unquoted_slash);

    // HTML5 `--!>` bang-closed comment closes at `--!>` without swallowing following markup.
    let bang_comment = "<!DOCTYPE html><html><body><!-- note --!><p>Visible</p></body></html>";
    assert_eq!(
        remove_comments(bang_comment).expect("ok"),
        "<!DOCTYPE html><html><body><p>Visible</p></body></html>"
    );

    // HTML5 `<pre/>` opens a `<pre>` element and preserves inner whitespace.
    let pre_self_close = "<!DOCTYPE html><html><body><pre/>  keep   spaces\n</pre></body></html>";
    let out_pre = collapse_whitespace(pre_self_close).expect("ok");
    assert!(out_pre.contains("<pre/>  keep   spaces\n</pre>"));
}

#[test]
fn insert_dns_prefetch_rejects_malformed_and_userinfo_urls() {
    let html = "<!DOCTYPE html><html><head lang=\"en\"></head><body>\
        <a href=\"https://user:pass@secret.example.com/a\">Userinfo</a>\
        <a href='https://bad.example\" data-x=\"1/x'>Bad</a>\
        <a href=\"https://valid.example.com/page\">Good</a>\
        <!-- <a href=\"https://commented.example.com/x\">Commented</a> -->\
        </body></html>";
    let out = insert_dns_prefetch(html).expect("ok");
    assert!(out.contains("<head lang=\"en\">\n<link rel=\"dns-prefetch\" href=\"//valid.example.com\">"));
    assert!(!out.contains("href=\"//secret.example.com\""));
    assert!(!out.contains("href=\"//bad.example"));
    assert!(!out.contains("href=\"//commented.example.com\""));
}

#[test]
fn remove_comments_preserves_markup_css_tokens_and_js_asi() {
    // Inert `<` followed by comment then tag text must not fuse into a tag.
    let html_fuse = "<!DOCTYPE html><html><body><p>< <!-- comment -->em>hi</em></p>\
        <p><!<!-- x -->--</p><p>&<!-- x -->lt;</p></body></html>";
    let out_fuse = remove_comments(html_fuse).expect("ok");
    assert!(!out_fuse.contains("<em>hi"));
    assert!(!out_fuse.contains("&lt;"));

    // CSS `url(//...)`, string literals, adjacent tokens (`1px/*c*/solid`), and compound
    // selectors (`a/**/.active` must NEVER become descendant selector `a .active`).
    let css_html = "<!DOCTYPE html><html><head><style>\
        a/**/.active { background: url(//cdn.example.com/a.png); content: \"/* keep */ // keep\"; border: 1px/*c*/solid/*c*/#000; }\
        /* remove me */\
        </style></head><body></body></html>";
    let out_css = remove_comments(css_html).expect("ok");
    assert!(
        out_css.contains("a/**/.active"),
        "compound selector must not become descendant: {out_css}"
    );
    assert!(out_css.contains("url(//cdn.example.com/a.png)"));
    assert!(out_css.contains("\"/* keep */ // keep\""));
    assert!(out_css.contains("border: 1px/*c*/solid/*c*/#000;"));
    assert!(!out_css.contains("remove me"));

    // JS block comment with newline preserves ASI line terminator; Unicode line terminators
    // (U+2028/U+2029) terminate single-line comments; non-JS `<script>` stays untouched.
    let js_html = "<!DOCTYPE html><html><body>\
        <script>function f(){return/*\n*/1;} function g(){return/*c*/x;} var a = `t ${1 /* inner */} // keep`; // note\u{2028}const z = 1;</script>\
        <script type=\"application/ld+json\">{\"comment\":\"/* keep */ // keep\"}</script>\
        </body></html>";
    let out_js = remove_comments(js_html).expect("ok");
    assert!(
        out_js.contains("return\n1;"),
        "ASI newline must be preserved: {out_js}"
    );
    assert!(out_js.contains("return x;"));
    assert!(out_js.contains("`t ${1 } // keep`"));
    assert!(
        out_js.contains("\u{2028}const z = 1;"),
        "U+2028 must terminate line comment: {out_js}"
    );
    assert!(out_js.contains("{\"comment\":\"/* keep */ // keep\"}"));

    // Removing a JS comment must never fuse `<` and `/script>` into `</script>`.
    let script_splice = "<script>var s = '<'/*c*/+'/script>'; var t = < /* c */ /script>;</script>";
    let out_splice = remove_comments(script_splice).expect("ok");
    assert_eq!(out_splice.matches("</script>").count(), 1);
}

#[test]
fn collapse_whitespace_preserves_formatted_and_rawtext_elements() {
    let html = "<!DOCTYPE html><html><body>\
        <p>literal-marker-0</p>\
        <pre>  keep   spaces\n  and lines</pre>\
        <textarea>  keep\n  textarea  </textarea>\
        <xmp>  keep <tags>  </xmp>\
        <script>\nconst a = 1\nconst b = 2\nreturn/*\n*/3\n</script>\
        <style>\n.a { content: \"a   b\"; border: 1px/*c*/solid; }\n</style>\
        </body></html>";
    let out = collapse_whitespace(html).expect("ok");
    assert!(out.contains("<p>literal-marker-0</p>"));
    assert!(out.contains("<pre>  keep   spaces\n  and lines</pre>"));
    assert!(out.contains("<textarea>  keep\n  textarea  </textarea>"));
    assert!(out.contains("<xmp>  keep <tags>  </xmp>"));
    assert!(out.contains("const a = 1\nconst b = 2\nreturn\n3"));
    assert!(out.contains("content: \"a   b\"; border: 1px/*c*/solid;"));
}

#[test]
fn elide_trim_quotes_and_defer_stay_within_html_start_tags() {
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

    // RemoveQuotes preserves required quotes and never merges an adjacent attribute.
    let quotes_in = "<!DOCTYPE html><html><body>\
        <input type=\"\" name=\"a=b\" src=\"https://example.com/\">\
        <img src=\"a\"alt=\"b\">\
        <img src=\"a'b\" width=\"100\" alt=\"x/>y\"/>\
        </body></html>";
    let quotes_out = remove_quotes(quotes_in).expect("ok");
    assert!(quotes_out.contains("type=\"\""));
    assert!(quotes_out.contains("name=\"a=b\""));
    assert!(quotes_out.contains("src=\"https://example.com/\""));
    assert!(quotes_out.contains("<img src=\"a\"alt=\"b\">"));
    assert!(quotes_out.contains("src=\"a'b\""));
    assert!(quotes_out.contains("width=100"));
    assert!(quotes_out.contains("alt=\"x/>y\">"));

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
fn html_and_api_eligibility_and_csp_guards_work() {
    // Missing Content-Type is rejected for HTML.
    assert!(!is_html_eligible(200, Vec::<(&str, &str)>::new()));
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
    assert!(!is_html_eligible(
        200,
        [("Content-Type", "text/html"), ("Cache-Control", "no-transform")]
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

    // Meta CSP hash detection (including HTML character references) and style-src-attr vs elem.
    let meta_hash = "<!DOCTYPE html><html><head><meta http-equiv=\"Content-Security-Policy\" content=\"script-src 'sha256-abc'\"></head><body></body></html>";
    assert!(has_meta_csp_hashes(meta_hash));
    let meta_entity_hash = "<!DOCTYPE html><html><head><meta http-equiv=\"Content-Security-Policy\" content=\"script-src &#x27;sha256-abc&#x27;\"></head><body></body></html>";
    assert!(has_meta_csp_hashes(meta_entity_hash));
    assert!(!has_meta_csp_hashes(
        "<!DOCTYPE html><html><head></head><body></body></html>"
    ));

    // Quoted Cache-Control directive argument must NOT be mistaken for a top-level `public`.
    assert!(!laravel_rust_page_speed_core::cache_control_has_directive(
        b"private, ext=\"foo, public\"",
        b"public"
    ));
    assert!(laravel_rust_page_speed_core::cache_control_has_directive(
        b"private, public",
        b"public"
    ));

    assert!(!csp_allows_inline_css_hoist([(
        "Content-Security-Policy",
        "style-src-attr 'none'; style-src-elem 'unsafe-inline'"
    )]));
    assert!(!csp_allows_inline_css_hoist([(
        "Content-Security-Policy",
        "style-src 'unsafe-hashes' 'sha256-abc'"
    )]));
    assert!(csp_allows_inline_css_hoist([(
        "Content-Security-Policy",
        "default-src 'self' 'unsafe-inline'"
    )]));
    let meta_split_csp = "<!DOCTYPE html><html><head><meta http-equiv=\"Content-Security-Policy\" content=\"style-src-attr 'none'; style-src-elem 'unsafe-inline'\"></head><body></body></html>";
    assert!(!meta_csp_allows_inline_css_hoist(meta_split_csp));

    // API transform guards reject validators, digests, downloads, ranges, and no-transform.
    assert!(is_api_transform_eligible(
        200,
        [("Content-Type", "application/json")]
    ));
    assert!(!is_api_transform_eligible(
        206,
        [("Content-Type", "application/json")]
    ));
    assert!(!is_api_transform_eligible(
        200,
        [("Content-Type", "application/json"), ("ETag", "\"1\"")]
    ));
    assert!(!is_api_transform_eligible(
        200,
        [
            ("Content-Type", "application/json"),
            ("Content-Disposition", "attachment")
        ]
    ));
    assert!(!is_api_transform_eligible(
        200,
        [
            ("Content-Type", "application/json"),
            ("Cache-Control", "public, no-transform")
        ]
    ));
}

#[test]
fn skip_path_and_adversarial_inputs_scale_linearly() {
    assert!(should_skip_path("/_debugbar/open", &["_debugbar/*"]));
    assert!(should_skip_path("/%5Fdebugbar/open", &["_debugbar/*"]));
    assert!(!should_skip_path("/%FFinvalid", &["*"]));

    let pattern = "a*".repeat(200) + "z";
    let input = "a".repeat(2000);
    let started = Instant::now();
    assert!(!should_skip_path(&input, &[pattern.as_str()]));
    assert!(started.elapsed() < Duration::from_secs(1));

    // Adjacent HTML comments and many duplicate class attributes must stay linear, not quadratic.
    let many_comments = format!(
        "<!DOCTYPE html><html><body>{}<p>ok</p></body></html>",
        "<!---->".repeat(30_000)
    );
    let many_classes = format!(
        "<!DOCTYPE html><html><head></head><body><div {} style=\"color:red\">x</div></body></html>",
        "class=\"a\" ".repeat(5_000)
    );
    let inputs = [
        "<div a=\"".repeat(5_000),
        "<!-- ".repeat(5_000),
        "<script>".to_owned() + &"/a".repeat(5_000),
        "<div ".repeat(5_000),
        many_comments,
        many_classes,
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
    // ETag weak, quoted comma/wildcard, and multi-header matching
    let tag = compute_etag(b"hello", EtagAlgorithm::Sha256);
    assert!(etag_matches(&format!("W/{tag}"), &tag));
    assert!(etag_matches(&format!("\"other\", {tag}"), &tag));
    assert!(etag_matches("*", &tag));
    assert!(!etag_matches("\"other\"", &tag));
    assert!(!etag_matches("\"a,*,b\"", &tag));
    assert!(etag_matches_headers(["\"first\"", tag.as_str()], &tag));

    // Bounded ResponseCache eviction & full tag-index cleanup (zero memory leak)
    let cache = ResponseCache::new(1);
    let make = |body: &[u8]| laravel_rust_page_speed_core::api::CachedResponse {
        body: body.to_vec(),
        status: 200,
        headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
        cached_at_secs: 0,
        expires_at_secs: 0,
    };
    for i in 0..50 {
        cache.put(
            format!("k{i}"),
            make(b"payload"),
            &[format!("path:u{i}"), format!("fqn:u{i}")],
            Duration::from_secs(60),
        );
    }
    assert_eq!(cache.len(), 1);
    assert_eq!(
        cache.tag_index_len(),
        2,
        "evicted entries must not leave stale tag buckets"
    );
    assert_eq!(cache.invalidate_tags(&["path:u49".to_owned()]), 1);
    assert_eq!(cache.len(), 0);
    assert_eq!(
        cache.tag_index_len(),
        0,
        "invalidation must remove all cross-tag memberships"
    );

    // CircuitBreaker exclusive half-open probe & generation fencing
    let mut cb_cfg = CircuitBreakerConfig::default();
    cb_cfg.enabled = true;
    cb_cfg.failure_threshold = 2;
    cb_cfg.timeout_seconds = 30;
    cb_cfg.scope = CircuitScope::Endpoint;
    let cb = CircuitBreaker::new(cb_cfg);
    let cid = cb.circuit_id("GET", "/api/users", None);
    assert_eq!(cid, "GET:api/users");

    let s1 = cb.evaluate(&cid, Some(100));
    assert_eq!(s1.state, CircuitState::Closed);
    cb.record_failure(&cid, &s1, Some(100));
    let s2 = cb.evaluate(&cid, Some(101));
    assert_eq!(s2.state, CircuitState::Closed);
    cb.record_failure(&cid, &s2, Some(102));

    let open = cb.evaluate(&cid, Some(110));
    assert_eq!(open.state, CircuitState::Open);
    assert_eq!(open.retry_after_secs, 22);

    // Timeout elapses: first caller gets exclusive HalfOpen probe; concurrent second gets Open.
    let probe1 = cb.evaluate(&cid, Some(135));
    assert_eq!(probe1.state, CircuitState::HalfOpen);
    let concurrent = cb.evaluate(&cid, Some(135));
    assert_eq!(concurrent.state, CircuitState::Open);

    // Probe fails -> circuit reopens; a stale success from earlier generation cannot close it.
    cb.record_failure(&cid, &probe1, Some(136));
    cb.record_success(&cid, &s1, Some(137));
    cb.record_success(&cid, &probe1, Some(137));
    assert_eq!(cb.evaluate(&cid, Some(140)).state, CircuitState::Open);

    // After next timeout, a fresh probe succeeds -> circuit closes.
    let probe2 = cb.evaluate(&cid, Some(170));
    assert_eq!(probe2.state, CircuitState::HalfOpen);
    cb.record_success(&cid, &probe2, Some(171));
    assert_eq!(cb.evaluate(&cid, Some(172)).state, CircuitState::Closed);

    // Zero-timeout circuit still enforces exclusive half-open probe, and eviction + recreation
    // assigns a fresh global generation so stale tokens cannot affect the replacement entry.
    let mut zero_cfg = CircuitBreakerConfig::default();
    zero_cfg.enabled = true;
    zero_cfg.failure_threshold = 1;
    zero_cfg.timeout_seconds = 0;
    zero_cfg.max_circuits = 1;
    let zcb = CircuitBreaker::new(zero_cfg);
    let z0 = zcb.evaluate("c1", Some(10));
    zcb.record_failure("c1", &z0, Some(10));
    let zp1 = zcb.evaluate("c1", Some(10));
    assert_eq!(zp1.state, CircuitState::HalfOpen);
    assert_eq!(zcb.evaluate("c1", Some(10)).state, CircuitState::Open);
    // Evict `c1` by inserting `c2`, then recreate `c1`; old `zp1` cannot alter new `c1`.
    let _ = zcb.evaluate("c2", Some(11));
    let c1_new = zcb.evaluate("c1", Some(12));
    assert_ne!(c1_new.generation, zp1.generation);
    zcb.record_failure("c1", &zp1, Some(13));
    assert_eq!(zcb.evaluate("c1", Some(14)).state, CircuitState::Closed);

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

    // MinifyJson preserves arbitrary precision decimals
    let compacted = minify_json("{\n  \"v\": 0.123456789012345678901234\n}").expect("ok");
    assert_eq!(compacted, "{\"v\":0.123456789012345678901234}");
}

#[test]
fn etag_wildcard_requires_the_whole_field() {
    let target = "\"abc\"";
    for malformed in ["*, \"abc\"", "\"abc\", *", "*, *", ", *", "*,"] {
        assert!(!etag_matches(malformed, target), "{malformed}");
    }
    assert!(etag_matches(" \t* ", target));
    assert!(!etag_matches_headers(["*", target], target));
    assert!(!etag_matches_headers([target, "*"], target));
}

#[test]
fn etag_opaque_values_accept_obs_text_and_reject_invalid_bytes() {
    let target = b"\"a,\x80\xff\"";
    assert!(etag_matches_header_bytes(
        [b"\"other\"".as_slice(), b"W/\"a,\x80\xff\"".as_slice()],
        target,
    ));
    for invalid in [b"\"a b\"", b"\"a\tb\"", b"\"a\x00b\"", b"\"a\x7fb\"", b"\"a\"b\""] {
        assert!(!etag_matches_header_bytes([invalid.as_slice()], invalid));
    }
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
