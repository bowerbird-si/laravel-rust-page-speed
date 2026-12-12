//! `TrimUrls` HTML transform.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\TrimUrls`.

use crate::scanner::{self, Quote, Token};
use crate::{Limits, PageSpeedError};

/// Strips `http:` and `https:` prefixes from `src`, `href`, and `action` attributes in HTML start
/// tags, turning them into protocol-relative `//...` URLs.
///
/// Equivalent to `TrimUrls::apply($buffer)` in PHP, scoped safely to HTML start tags:
/// - only modifies exact `src`, `href`, and `action` attributes whose quoted value begins with
///   `http://` or `https://`;
/// - leaves `xmlns`, `data-src`, `data-href`, `<script>`, `<style>`, comments, and text nodes
///   unchanged.
pub fn trim_urls(html: &str) -> Result<String, PageSpeedError> {
    trim_urls_with_limits(html, &Limits::default())
}

/// Runs [`trim_urls`] with explicit [`Limits`].
pub fn trim_urls_with_limits(html: &str, limits: &Limits) -> Result<String, PageSpeedError> {
    limits.check_len(html.len())?;

    let bytes = html.as_bytes();
    if !contains_ascii_ci(bytes, b"http:") && !contains_ascii_ci(bytes, b"https:") {
        return Ok(html.to_owned());
    }

    let tokens = scanner::scan(html);
    let mut out = String::with_capacity(html.len());

    for tok in &tokens {
        let Token::StartTag { span, attrs, .. } = tok else {
            out.push_str(&html[token_span(tok)]);
            continue;
        };

        let mut cursor = span.start;
        let mut modified = false;

        for attr in attrs {
            let attr_name = &html[attr.name_span.clone()];
            if !(attr_name.eq_ignore_ascii_case("src")
                || attr_name.eq_ignore_ascii_case("href")
                || attr_name.eq_ignore_ascii_case("action"))
            {
                continue;
            }
            let Some(val) = &attr.value else {
                continue;
            };
            if !matches!(val.quote, Quote::Double | Quote::Single) {
                continue;
            }
            let inner = &html[val.value_span.clone()];
            let strip_len = if inner.len() >= 8 && inner.as_bytes()[..8].eq_ignore_ascii_case(b"https://") {
                6 // strip `https:` leaving `//...`
            } else if inner.len() >= 7 && inner.as_bytes()[..7].eq_ignore_ascii_case(b"http://") {
                5 // strip `http:` leaving `//...`
            } else {
                continue;
            };

            out.push_str(&html[cursor..val.value_span.start]);
            out.push_str(&inner[strip_len..]);
            cursor = val.value_span.end;
            modified = true;
        }

        if modified {
            out.push_str(&html[cursor..span.end]);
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
