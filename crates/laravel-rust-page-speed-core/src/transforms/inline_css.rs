//! `InlineCss` HTML transform.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\InlineCss`.

use std::collections::HashMap;

use crate::scanner::{self, Quote, Token};
use crate::{Limits, PageSpeedError};

/// Extracts safe inline `style="..."` attributes into a `<style>` block before `</head>`.
///
/// Equivalent to `InlineCss::apply($buffer)` in PHP, with safety guards:
/// - only inspects real HTML start tags (never inside `<script>`, `<style>`, `<textarea>`,
///   `<xmp>`, `<plaintext>`, or comments);
/// - requires a real `</head>` closing tag (leaves HTML unchanged if absent);
/// - skips any `style` value that could break out of a `<style>` block or CSS rule (e.g.
///   `</style`, `<!--`, `-->`, NUL, `{`, `}`, `@import`, or unbalanced quotes/parentheses);
/// - uses deterministic per-call class names (`page_speed_1`, `page_speed_2`, …) that never
///   collide with existing `page_speed_<N>` tokens in the document;
/// - consolidates exact `class="..."` attributes while preserving framework attributes such as
///   `ng-class`, `:class`, `v-bind:class`, and `data-*-class`.
pub fn inline_css(html: &str) -> Result<String, PageSpeedError> {
    inline_css_with_limits(html, &Limits::default())
}

/// Runs [`inline_css`] with explicit [`Limits`].
pub fn inline_css_with_limits(html: &str, limits: &Limits) -> Result<String, PageSpeedError> {
    limits.check_len(html.len())?;

    if !contains_ascii_case_insensitive(html.as_bytes(), b"style=") {
        return Ok(html.to_owned());
    }

    let tokens = scanner::scan(html);

    // Find the first real `</head>` end tag.
    let head_close_idx = tokens.iter().position(|tok| match tok {
        Token::EndTag { name_span, .. } => html[name_span.clone()].eq_ignore_ascii_case("head"),
        _ => false,
    });
    let Some(head_close_idx) = head_close_idx else {
        return Ok(html.to_owned());
    };

    // Start counter past any existing `page_speed_<N>` token in the input to avoid collisions.
    let mut next_id = max_existing_page_speed_id(html).saturating_add(1);

    let mut style_to_class: HashMap<&str, String> = HashMap::new();
    let mut ordered_rules: Vec<(String, &str)> = Vec::new();
    let mut tag_rewrites: HashMap<usize, String> = HashMap::new();

    for (idx, tok) in tokens.iter().enumerate() {
        let Token::StartTag {
            span,
            name_span,
            attrs,
            self_closing,
        } = tok
        else {
            continue;
        };

        // Find the first double-quoted exact `style` attribute whose value is safe to hoist.
        let mut extracted_style_attr: Option<(usize, String)> = None;
        for (a_idx, attr) in attrs.iter().enumerate() {
            let attr_name = &html[attr.name_span.clone()];
            if !attr_name.eq_ignore_ascii_case("style") {
                continue;
            }
            let Some(val) = &attr.value else {
                continue;
            };
            if val.quote != Quote::Double {
                continue;
            }
            let css = &html[val.value_span.clone()];
            if !is_safe_inline_css_value(css) {
                continue;
            }
            let class_name = if let Some(existing) = style_to_class.get(css) {
                existing.clone()
            } else {
                let name = format!("page_speed_{next_id}");
                next_id = next_id.saturating_add(1);
                style_to_class.insert(css, name.clone());
                ordered_rules.push((name.clone(), css));
                name
            };
            extracted_style_attr = Some((a_idx, class_name));
            break;
        }

        let Some((style_idx, new_class)) = extracted_style_attr else {
            continue;
        };

        // Check if this tag already has exact `class="..."` attribute(s).
        let mut existing_classes: Vec<&str> = Vec::new();
        let mut class_attr_indices: Vec<usize> = Vec::new();
        for (a_idx, attr) in attrs.iter().enumerate() {
            let attr_name = &html[attr.name_span.clone()];
            if attr_name.eq_ignore_ascii_case("class")
                && let Some(val) = &attr.value
                && val.quote == Quote::Double
            {
                existing_classes.push(&html[val.value_span.clone()]);
                class_attr_indices.push(a_idx);
            }
        }

        if class_attr_indices.is_empty() {
            // Simple replacement of `style="..."` with `class="page_speed_N"`.
            let style_span = &attrs[style_idx].span;
            let mut rebuilt = String::with_capacity(span.len() + new_class.len());
            rebuilt.push_str(&html[span.start..style_span.start]);
            rebuilt.push_str("class=\"");
            rebuilt.push_str(&new_class);
            rebuilt.push('"');
            rebuilt.push_str(&html[style_span.end..span.end]);
            tag_rewrites.insert(idx, rebuilt);
        } else {
            // Consolidate existing `class="..."` attributes with the new `page_speed_N` class at
            // the end of the tag, preserving all other attributes (including `ng-class`, `:class`,
            // `v-bind:class`, `data-*-class`).
            let mut rebuilt = String::with_capacity(span.len() + new_class.len() + 16);
            rebuilt.push('<');
            rebuilt.push_str(&html[name_span.clone()]);
            for (a_idx, attr) in attrs.iter().enumerate() {
                if a_idx == style_idx || class_attr_indices.contains(&a_idx) {
                    continue;
                }
                rebuilt.push(' ');
                rebuilt.push_str(&html[attr.span.clone()]);
            }
            rebuilt.push_str(" class=\"");
            for (c_i, cls) in existing_classes.iter().enumerate() {
                if c_i > 0 {
                    rebuilt.push(' ');
                }
                rebuilt.push_str(cls);
            }
            if !existing_classes.is_empty() {
                rebuilt.push(' ');
            }
            rebuilt.push_str(&new_class);
            rebuilt.push('"');
            if *self_closing {
                rebuilt.push_str("/>");
            } else {
                rebuilt.push('>');
            }
            tag_rewrites.insert(idx, rebuilt);
        }
    }

    if ordered_rules.is_empty() {
        return Ok(html.to_owned());
    }

    // Build `<style>` block.
    let mut style_block = String::from("\n<style>");
    for (i, (class_name, css)) in ordered_rules.iter().enumerate() {
        if i > 0 {
            style_block.push(' ');
        }
        style_block.push('.');
        style_block.push_str(class_name);
        style_block.push_str("{ ");
        style_block.push_str(css);
        style_block.push_str(" }");
    }
    style_block.push_str("</style>\n");

    let mut out = String::with_capacity(html.len() + style_block.len());
    for (idx, tok) in tokens.iter().enumerate() {
        if idx == head_close_idx {
            out.push_str(&style_block);
        }
        if let Some(rewritten) = tag_rewrites.get(&idx) {
            out.push_str(rewritten);
        } else {
            out.push_str(&html[token_span(tok)]);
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

/// Validates that an inline CSS declaration list can safely live inside `<style>.cls{ ... }</style>`.
fn is_safe_inline_css_value(css: &str) -> bool {
    if css.trim().is_empty() {
        return false;
    }

    let bytes = css.as_bytes();
    if bytes.contains(&0) {
        return false;
    }

    if contains_ascii_case_insensitive(bytes, b"</style")
        || contains_ascii_case_insensitive(bytes, b"<!--")
        || contains_ascii_case_insensitive(bytes, b"-->")
        || contains_ascii_case_insensitive(bytes, b"@import")
    {
        return false;
    }

    let mut in_single = false;
    let mut in_double = false;
    let mut paren_depth: usize = 0;
    let mut escaped = false;

    for &b in bytes {
        if escaped {
            escaped = false;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            continue;
        }
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            continue;
        }
        if in_double {
            if b == b'"' {
                in_double = false;
            }
            continue;
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'{' | b'}' | b'<' | b'>' => return false,
            b'(' => paren_depth = paren_depth.saturating_add(1),
            b')' => {
                if paren_depth == 0 {
                    return false;
                }
                paren_depth -= 1;
            }
            _ => {}
        }
    }

    !escaped && !in_single && !in_double && paren_depth == 0
}

fn max_existing_page_speed_id(html: &str) -> u64 {
    let prefix = b"page_speed_";
    let bytes = html.as_bytes();
    let mut max_id = 0u64;
    let mut i = 0;
    while i + prefix.len() < bytes.len() {
        if &bytes[i..i + prefix.len()] == prefix {
            let mut j = i + prefix.len();
            let start = j;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > start
                && let Ok(num) = html[start..j].parse::<u64>()
                && num > max_id
            {
                max_id = num;
            }
            i = j;
        } else {
            i += 1;
        }
    }
    max_id
}

fn contains_ascii_case_insensitive(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}
