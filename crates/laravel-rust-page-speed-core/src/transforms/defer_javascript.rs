//! `DeferJavascript` HTML transform.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\DeferJavascript`.

use crate::scanner::{self, Token};
use crate::{Limits, PageSpeedError};

/// Adds `defer` to external `<script src="...">` tags unless `defer` or `data-pagespeed-no-defer`
/// is already present.
///
/// Equivalent to `DeferJavascript::apply($buffer)` in PHP, scoped safely to real HTML `<script>`
/// start tags:
/// - never modifies inline `<script>` elements (without an exact `src` attribute);
/// - never modifies `<script>` substrings inside inline JavaScript strings, comments, or
///   `<textarea>`;
/// - ignores non-`src` attributes such as `data-src`;
/// - appends ` defer` cleanly with a single space before `>`.
pub fn defer_javascript(html: &str) -> Result<String, PageSpeedError> {
    defer_javascript_with_limits(html, &Limits::default())
}

/// Runs [`defer_javascript`] with explicit [`Limits`].
pub fn defer_javascript_with_limits(html: &str, limits: &Limits) -> Result<String, PageSpeedError> {
    limits.check_len(html.len())?;

    if !contains_ascii_ci(html.as_bytes(), b"<script") {
        return Ok(html.to_owned());
    }

    let tokens = scanner::scan(html);
    let mut out = String::with_capacity(html.len() + 32);

    for tok in &tokens {
        let Token::StartTag {
            span,
            name_span,
            attrs,
            self_closing,
        } = tok
        else {
            out.push_str(&html[token_span(tok)]);
            continue;
        };

        if !html[name_span.clone()].eq_ignore_ascii_case("script") {
            out.push_str(&html[span.clone()]);
            continue;
        }

        let mut has_src = false;
        let mut has_defer_or_opt_out = false;
        for attr in attrs {
            let name = &html[attr.name_span.clone()];
            if name.eq_ignore_ascii_case("src") {
                has_src = true;
            } else if name.eq_ignore_ascii_case("defer")
                || name.eq_ignore_ascii_case("data-pagespeed-no-defer")
            {
                has_defer_or_opt_out = true;
            }
        }

        if has_src && !has_defer_or_opt_out {
            let close_len = if *self_closing { 2 } else { 1 };
            let insert_at = span.end.saturating_sub(close_len);
            let before = html[span.start..insert_at]
                .trim_end_matches(|c: char| c.is_ascii() && scanner::is_html_space(c as u8));
            out.push_str(before);
            out.push_str(" defer");
            out.push_str(&html[insert_at..span.end]);
        } else {
            out.push_str(&html[span.clone()]);
        }
    }

    Ok(out)
}

fn token_span(tok: &Token) -> std::ops::Range<usize> {
    match tok {
        Token::Doctype(s)
        | Token::Comment { span: s, .. }
        | Token::StartTag { span: s, .. }
        | Token::EndTag { span: s, .. }
        | Token::RawText { content_span: s, .. }
        | Token::Text(s) => s.clone(),
    }
}

fn contains_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}
