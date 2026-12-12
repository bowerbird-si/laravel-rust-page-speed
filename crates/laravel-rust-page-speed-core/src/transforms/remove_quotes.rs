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
///   `:width`, etc.), only when the value is valid unquoted HTML5 (non-empty, containing no
///   whitespace, `"`, `'`, `=`, `<`, `>`, `` ` ``, or NUL, and not ending with `/` as the last
///   attribute), and only when the closing quote is separated from any following attribute or tag
///   delimiter so removing quotes can never absorb an adjacent attribute.
pub fn remove_quotes(html: &str) -> Result<String, PageSpeedError> {
    remove_quotes_with_limits(html, &Limits::default())
}

/// Runs [`remove_quotes`] with explicit [`Limits`].
pub fn remove_quotes_with_limits(html: &str, limits: &Limits) -> Result<String, PageSpeedError> {
    limits.check_len(html.len())?;

    let bytes = html.as_bytes();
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

            // Ensure the byte immediately after the closing quote cleanly terminates an unquoted
            // attribute value in HTML5 so removing quotes cannot merge the next attribute or a
            // non-void trailing `/` into this value.
            let next_byte = bytes.get(val.raw_span.end).copied();
            let boundary_safe = match next_byte {
                Some(b) if scanner::is_html_space(b) || b == b'>' => true,
                // Allow `/` only when it is the exact void-element closing slash being removed.
                Some(b'/') => is_last && strip_self_close && val.raw_span.end == span.end.saturating_sub(2),
                _ => false,
            };
            if !boundary_safe {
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
