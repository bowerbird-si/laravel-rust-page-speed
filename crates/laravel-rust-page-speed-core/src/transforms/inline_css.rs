//! `InlineCss` HTML transform.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\InlineCss`.

use std::collections::HashMap;
use std::ops::Range;

use crate::scanner::{self, Quote, Token};
use crate::{Limits, PageSpeedError};

/// Extracts safe inline `style="..."` attributes into a `<style>` block before `</head>`.
///
/// Equivalent to `InlineCss::apply($buffer)` in PHP, with safety guards:
/// - only inspects real HTML start tags outside foreign `<svg>`/`<math>` subtrees and never
///   inside rawtext elements or comments;
/// - requires a real `</head>` closing tag (leaves HTML unchanged if absent);
/// - skips any `style` value that could break out of a `<style>` block or CSS rule (e.g.
///   `</style`, `<!--`, `-->`, `/*`, `*/`, `&`, `\`, NUL, `{`, `}`, `<`, `>`, `@import`, or
///   unbalanced quotes/parentheses);
/// - uses deterministic per-call class names (`page_speed_1`, `page_speed_2`, …) that never
///   collide with existing `page_speed_<N>` tokens in the document;
/// - performs minimal span splicing on the tag without rebuilding unrelated attributes, handles
///   double-quoted, single-quoted, unquoted, and bare `class` attributes without creating
///   duplicate `class` attributes or promoting ignored duplicate attributes, and preserves
///   framework bindings (`ng-class`, `:class`, `v-bind:class`, `data-*-class`).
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
    let mut foreign_depth: usize = 0;

    for (idx, tok) in tokens.iter().enumerate() {
        match tok {
            Token::EndTag { name_span, .. } => {
                let tag = &html[name_span.clone()];
                if is_foreign_root(tag) {
                    foreign_depth = foreign_depth.saturating_sub(1);
                }
                continue;
            }
            Token::StartTag {
                span,
                name_span,
                attrs,
                self_closing,
            } => {
                let tag = &html[name_span.clone()];
                let enters_foreign = is_foreign_root(tag);
                if enters_foreign && !*self_closing {
                    foreign_depth = foreign_depth.saturating_add(1);
                }
                if foreign_depth > 0 || enters_foreign {
                    continue;
                }

                // Single O(a) pass: find `style` attributes and the first `class` attribute.
                // If a tag carries duplicate `style` attributes, skip hoisting it altogether so
                // removing the first `style` can never activate a previously ignored duplicate.
                let mut first_style_idx: Option<usize> = None;
                let mut has_duplicate_style = false;
                let mut first_class_idx: Option<usize> = None;

                for (a_idx, attr) in attrs.iter().enumerate() {
                    let attr_name = &html[attr.name_span.clone()];
                    if attr_name.eq_ignore_ascii_case("style") {
                        if first_style_idx.is_none() {
                            first_style_idx = Some(a_idx);
                        } else {
                            has_duplicate_style = true;
                        }
                    } else if first_class_idx.is_none() && attr_name.eq_ignore_ascii_case("class") {
                        first_class_idx = Some(a_idx);
                    }
                }

                if has_duplicate_style {
                    continue;
                }
                let Some(style_idx) = first_style_idx else {
                    continue;
                };
                let style_attr = &attrs[style_idx];
                let Some(style_val) = &style_attr.value else {
                    continue;
                };
                if style_val.quote != Quote::Double {
                    continue;
                }
                let css = &html[style_val.value_span.clone()];
                if !is_safe_inline_css_value(css) {
                    continue;
                }

                let new_class = if let Some(existing) = style_to_class.get(css) {
                    existing.clone()
                } else {
                    let name = format!("page_speed_{next_id}");
                    next_id = next_id.saturating_add(1);
                    style_to_class.insert(css, name.clone());
                    ordered_rules.push((name.clone(), css));
                    name
                };

                let rewritten = splice_tag_style_and_class(
                    html,
                    span.clone(),
                    &style_attr.span,
                    first_class_idx.map(|c_idx| &attrs[c_idx]),
                    &new_class,
                );
                tag_rewrites.insert(idx, rewritten);
            }
            _ => {}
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

/// Performs minimal span-level splicing on a start tag without rebuilding unrelated attributes.
///
/// - When no existing `class` attribute is present, replaces `style="..."` in-place with
///   `class="page_speed_N"`.
/// - When an existing first `class` attribute is present (double-quoted, single-quoted, unquoted,
///   or bare boolean), appends `page_speed_N` to that attribute and deletes the `style="..."`
///   attribute (plus at most one adjacent HTML space).
fn splice_tag_style_and_class(
    html: &str,
    tag_span: Range<usize>,
    style_span: &Range<usize>,
    first_class: Option<&scanner::Attr>,
    new_class: &str,
) -> String {
    let Some(class_attr) = first_class else {
        let mut out = String::with_capacity(tag_span.len() + new_class.len());
        out.push_str(&html[tag_span.start..style_span.start]);
        out.push_str("class=\"");
        out.push_str(new_class);
        out.push('"');
        out.push_str(&html[style_span.end..tag_span.end]);
        return out;
    };

    let bytes = html.as_bytes();
    // Compute removal range for `style="..."`, eating preceding HTML spaces so we do not leave
    // double spaces, while never crossing into the previous attribute's bytes.
    let mut remove_start = style_span.start;
    while remove_start > tag_span.start && scanner::is_html_space(bytes[remove_start - 1]) {
        remove_start -= 1;
    }
    // Keep a single space whenever deleting `style="..."` would fuse a preceding attribute (e.g.
    // an unquoted value like `src=/img`) with either another attribute or a trailing `/>`.
    let remove_end = style_span.end;
    let style_replacement = if remove_start < style_span.start
        && remove_end < tag_span.end
        && !scanner::is_html_space(bytes[remove_end])
        && bytes[remove_end] != b'>'
    {
        " "
    } else {
        ""
    };

    // Compute replacement for the first `class` attribute.
    let class_span = class_attr.span.clone();
    let class_replacement = match &class_attr.value {
        Some(val) => {
            let existing = &html[val.value_span.clone()];
            match val.quote {
                Quote::Double => {
                    if existing.trim().is_empty() {
                        format!("{}=\"{new_class}\"", &html[class_attr.name_span.clone()])
                    } else {
                        format!(
                            "{}=\"{existing} {new_class}\"",
                            &html[class_attr.name_span.clone()]
                        )
                    }
                }
                Quote::Single => {
                    if existing.trim().is_empty() {
                        format!("{}='{new_class}'", &html[class_attr.name_span.clone()])
                    } else {
                        format!("{}='{existing} {new_class}'", &html[class_attr.name_span.clone()])
                    }
                }
                Quote::Unquoted => {
                    // An unquoted attribute value cannot contain whitespace, so re-quote with `"`
                    // (or `'` if the existing unquoted value contains `"`).
                    let name = &html[class_attr.name_span.clone()];
                    if existing.is_empty() {
                        format!("{name}=\"{new_class}\"")
                    } else if !existing.contains('"') {
                        format!("{name}=\"{existing} {new_class}\"")
                    } else if !existing.contains('\'') {
                        format!("{name}='{existing} {new_class}'")
                    } else {
                        // Contains both quote styles; bail out safely by leaving tag untouched.
                        return html[tag_span].to_owned();
                    }
                }
            }
        }
        None => format!("{}=\"{new_class}\"", &html[class_attr.name_span.clone()]),
    };

    let style_edit = (remove_start..remove_end, style_replacement.to_owned());
    let class_edit = (class_span, class_replacement);

    // Ensure edits do not overlap (e.g. if `remove_start` backed into `class_span`, clamp it).
    let (first, second) = if class_edit.0.start < style_edit.0.start {
        let clamped_start = style_edit.0.start.max(class_edit.0.end);
        (class_edit, (clamped_start..style_edit.0.end, style_edit.1))
    } else {
        (style_edit, class_edit)
    };

    let mut out = String::with_capacity(tag_span.len() + new_class.len() + 8);
    out.push_str(&html[tag_span.start..first.0.start]);
    out.push_str(&first.1);
    out.push_str(&html[first.0.end..second.0.start]);
    out.push_str(&second.1);
    out.push_str(&html[second.0.end..tag_span.end]);
    out
}

fn is_foreign_root(tag: &str) -> bool {
    tag.eq_ignore_ascii_case("svg") || tag.eq_ignore_ascii_case("math")
}

fn token_span(tok: &Token) -> Range<usize> {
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
///
/// Rejects:
/// - empty or whitespace-only declarations;
/// - NUL bytes, CSS comments (`/*`, `*/`), CSS escape backslashes (`\`), HTML character references
///   (`&`, which decode in attributes but stay literal inside `<style>`), braces (`{`, `}`), and
///   angle brackets (`<`, `>`);
/// - `</style`, `<!--`, `-->`, `@import`;
/// - unbalanced single quotes, double quotes, or parentheses.
fn is_safe_inline_css_value(css: &str) -> bool {
    if css.trim().is_empty() {
        return false;
    }

    let bytes = css.as_bytes();
    if bytes.contains(&0)
        || bytes.contains(&b'&')
        || bytes.contains(&b'\\')
        || bytes.windows(2).any(|w| w == b"/*" || w == b"*/")
    {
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

    for &b in bytes {
        if in_single {
            if matches!(b, b'\n' | b'\r' | 0x0C) {
                // Unescaped newline inside a CSS string produces a CSS bad-string token.
                return false;
            }
            if b == b'\'' {
                in_single = false;
            }
            continue;
        }
        if in_double {
            if matches!(b, b'\n' | b'\r' | 0x0C) {
                return false;
            }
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

    !in_single && !in_double && paren_depth == 0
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
