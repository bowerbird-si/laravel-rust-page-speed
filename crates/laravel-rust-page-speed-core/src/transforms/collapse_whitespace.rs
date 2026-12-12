//! `CollapseWhitespace` HTML transform.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\CollapseWhitespace`.

use crate::scanner::{self, Token};
use crate::transforms::remove_comments::remove_comments_with_limits;
use crate::{Limits, PageSpeedError};

/// Removes comments and collapses redundant HTML whitespace while preserving formatted elements,
/// `<script>`, `<style>`, and attribute values verbatim.
///
/// Equivalent to `CollapseWhitespace::apply($buffer)` in PHP, with safety guards:
/// - returns input unchanged unless it contains `<html` or `<!doctype` (ASCII case-insensitive);
/// - runs [`remove_comments`](crate::remove_comments()) first;
/// - uses a single-pass lexical scanner with no placeholder strings;
/// - preserves `<pre>`, `<code>`, `<textarea>`, `<xmp>`, `<plaintext>`, `<script>`, `<style>`, and
///   all HTML attribute values (including Livewire `wire:snapshot`/`wire:effects` and Alpine
///   `x-data`/`x-init`) verbatim;
/// - keeps a single space between indented sibling tags (`> <`) for Livewire/Alpine compatibility.
pub fn collapse_whitespace(html: &str) -> Result<String, PageSpeedError> {
    collapse_whitespace_with_limits(html, &Limits::default())
}

/// Runs [`collapse_whitespace`] with explicit [`Limits`].
pub fn collapse_whitespace_with_limits(html: &str, limits: &Limits) -> Result<String, PageSpeedError> {
    limits.check_len(html.len())?;

    let bytes = html.as_bytes();
    if !contains_ascii_ci(bytes, b"<html") && !contains_ascii_ci(bytes, b"<!doctype") {
        return Ok(html.to_owned());
    }

    let without_comments = remove_comments_with_limits(html, limits)?;
    let tokens = scanner::scan(&without_comments);
    let mut out = String::with_capacity(without_comments.len());

    let mut preserve_depth: usize = 0;

    for tok in &tokens {
        match tok {
            Token::StartTag { span, name_span, .. } => {
                // HTML5 ignores trailing `/` on non-void elements like `<pre/>`, so enter
                // preservation regardless of the syntactic self-closing flag.
                let tag = &without_comments[name_span.clone()];
                if is_whitespace_preserved_tag(tag) {
                    preserve_depth = preserve_depth.saturating_add(1);
                }
                out.push_str(&without_comments[span.clone()]);
            }
            Token::EndTag { span, name_span } => {
                let tag = &without_comments[name_span.clone()];
                if is_whitespace_preserved_tag(tag) {
                    preserve_depth = preserve_depth.saturating_sub(1);
                }
                out.push_str(&without_comments[span.clone()]);
            }
            Token::RawText { content_span, .. } => {
                // `<script>`, `<style>`, `<textarea>`, `<title>`, `<xmp>`, `<plaintext>` contents
                // are preserved verbatim so JS ASI, CSS literals, and textarea content never break.
                out.push_str(&without_comments[content_span.clone()]);
            }
            Token::Doctype(s) | Token::Comment { span: s, .. } => {
                out.push_str(&without_comments[s.clone()]);
            }
            Token::Text(span) => {
                let text = &without_comments[span.clone()];
                if preserve_depth > 0 {
                    out.push_str(text);
                } else {
                    collapse_text_node(text, &mut out);
                }
            }
        }
    }

    Ok(out)
}

fn is_whitespace_preserved_tag(tag: &str) -> bool {
    tag.eq_ignore_ascii_case("pre")
        || tag.eq_ignore_ascii_case("code")
        || tag.eq_ignore_ascii_case("textarea")
        || tag.eq_ignore_ascii_case("xmp")
        || tag.eq_ignore_ascii_case("plaintext")
}

fn collapse_text_node(text: &str, out: &mut String) {
    if text.is_empty() {
        return;
    }

    // Whitespace-only text between tags:
    // - pure line-breaks (`\r`, `\n`) without spaces collapse to empty (matches `<!DOCTYPE html>\n<html>` -> `<!DOCTYPE html><html>`);
    // - indented whitespace containing spaces collapses to a single `' '` (preserving `> <` for Livewire/Alpine).
    if text.bytes().all(is_collapsible_space) {
        if text.bytes().any(|b| b == b' ') && !out.ends_with(' ') {
            out.push(' ');
        }
        return;
    }

    let mut prev_was_space = out.ends_with(' ');
    for ch in text.chars() {
        if ch.is_ascii() && is_collapsible_space(ch as u8) {
            if !prev_was_space {
                out.push(' ');
                prev_was_space = true;
            }
        } else {
            out.push(ch);
            prev_was_space = false;
        }
    }
}

fn is_collapsible_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

fn contains_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}
