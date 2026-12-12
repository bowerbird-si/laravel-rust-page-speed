//! `ElideAttributes` HTML transform.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ElideAttributes`.

use crate::scanner::{self, Token};
use crate::{Limits, PageSpeedError};

/// Removes redundant default attributes and simplifies boolean attributes in HTML start tags.
///
/// Equivalent to `ElideAttributes::apply($buffer)` in PHP, scoped safely to HTML start tags:
/// - removes `method="get"` / `method='get'` / `method=get` on `<form>` elements;
/// - simplifies `disabled=<value>` to `disabled` and `selected=<value>` to `selected` on any
///   start tag;
/// - never modifies text nodes, comments, `<script>`, `<style>`, `<textarea>`, or prefixed
///   framework attributes such as `ng-disabled`.
pub fn elide_attributes(html: &str) -> Result<String, PageSpeedError> {
    elide_attributes_with_limits(html, &Limits::default())
}

/// Runs [`elide_attributes`] with explicit [`Limits`].
pub fn elide_attributes_with_limits(html: &str, limits: &Limits) -> Result<String, PageSpeedError> {
    limits.check_len(html.len())?;

    let tokens = scanner::scan(html);
    let mut out = String::with_capacity(html.len());

    for tok in &tokens {
        let Token::StartTag {
            span,
            name_span,
            attrs,
            ..
        } = tok
        else {
            out.push_str(&html[token_span(tok)]);
            continue;
        };

        let is_form = html[name_span.clone()].eq_ignore_ascii_case("form");
        let mut cursor = span.start;
        let mut modified = false;

        for attr in attrs {
            let attr_name = &html[attr.name_span.clone()];

            if is_form
                && attr_name.eq_ignore_ascii_case("method")
                && let Some(val) = &attr.value
                && html[val.value_span.clone()].eq_ignore_ascii_case("get")
            {
                // Drop preceding ASCII whitespace along with the attribute so `<form method="get">`
                // becomes `<form>` and `<form method="get" class="x">` becomes `<form class="x">`.
                let mut cut_start = attr.span.start;
                while cut_start > cursor && scanner::is_html_space(html.as_bytes()[cut_start - 1]) {
                    cut_start -= 1;
                }
                out.push_str(&html[cursor..cut_start]);
                cursor = attr.span.end;
                modified = true;
                continue;
            }

            if (attr_name.eq_ignore_ascii_case("disabled") || attr_name.eq_ignore_ascii_case("selected"))
                && attr.value.is_some()
            {
                out.push_str(&html[cursor..attr.name_span.end]);
                cursor = attr.span.end;
                modified = true;
            }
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
