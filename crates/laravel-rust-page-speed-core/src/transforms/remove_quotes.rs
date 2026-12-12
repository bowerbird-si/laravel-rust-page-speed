//! `RemoveQuotes` HTML transform.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\RemoveQuotes`.

use crate::html_specs::is_void_element;
use crate::scanner::{self, Quote, Token};
use crate::{Limits, PageSpeedError};

const UNQUOTABLE_ATTRS: [&str; 9] = [
    "src",
    "width",
    "height",
    "name",
    "charset",
    "align",
    "border",
    "crossorigin",
    "type",
];

/// Removes self-closing `/>` slashes on HTML5 void elements and strips optional double quotes from
/// safe targeted attributes (`src`, `width`, `height`, `name`, `charset`, `align`, `border`,
/// `crossorigin`, `type`).
///
/// Equivalent to `RemoveQuotes::apply($buffer)` in PHP, with HTML5 syntax safety:
/// - removes trailing `/>` only on HTML5 void elements (`VOID_ELEMENTS`), never touching non-void
///   elements such as SVG `<path .../>` or `/>` inside quoted attribute values;
/// - strips double quotes only on exact targeted attribute names (preserving `:src`, `:type`,
///   `:width`, etc.) and only when the value is valid unquoted HTML5 (non-empty, containing no
///   whitespace, `"`, `'`, `=`, `<`, `>`, `` ` ``, or NUL, and not ending with `/` as the last
///   attribute).
pub fn remove_quotes(html: &str) -> Result<String, PageSpeedError> {
    remove_quotes_with_limits(html, &Limits::default())
}

/// Runs [`remove_quotes`] with explicit [`Limits`].
pub fn remove_quotes_with_limits(html: &str, limits: &Limits) -> Result<String, PageSpeedError> {
    limits.check_len(html.len())?;

    let tokens = scanner::scan(html);
    let mut out = String::with_capacity(html.len());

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

        let tag_name = &html[name_span.clone()];
        let strip_self_close = *self_closing && is_void_element(tag_name);

        let mut cursor = span.start;
        let mut modified = false;

        for (idx, attr) in attrs.iter().enumerate() {
            let attr_name = &html[attr.name_span.clone()];
            if !UNQUOTABLE_ATTRS
                .iter()
                .any(|target| attr_name.eq_ignore_ascii_case(target))
            {
                continue;
            }
            let Some(val) = &attr.value else {
                continue;
            };
            if val.quote != Quote::Double {
                continue;
            }
            let inner = &html[val.value_span.clone()];
            let is_last = idx + 1 == attrs.len();
            if !is_safe_unquoted_html5_value(inner, is_last) {
                continue;
            }

            out.push_str(&html[cursor..val.raw_span.start]);
            out.push_str(inner);
            cursor = val.raw_span.end;
            modified = true;
        }

        if strip_self_close {
            // Span ends with `/>`; copy up to `/` and emit `>`.
            let slash_pos = span.end.saturating_sub(2);
            if cursor <= slash_pos {
                out.push_str(&html[cursor..slash_pos]);
            }
            out.push('>');
        } else if modified {
            out.push_str(&html[cursor..span.end]);
        } else {
            out.push_str(&html[span.clone()]);
        }
    }

    Ok(out)
}

fn is_safe_unquoted_html5_value(val: &str, is_last_attr: bool) -> bool {
    if val.is_empty() {
        return false;
    }
    if val
        .bytes()
        .any(|b| scanner::is_html_space(b) || matches!(b, b'"' | b'\'' | b'=' | b'<' | b'>' | b'`' | 0))
    {
        return false;
    }
    if is_last_attr && val.ends_with('/') {
        return false;
    }
    true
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
