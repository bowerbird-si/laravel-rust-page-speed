//! `RemoveComments` HTML transform.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\RemoveComments`.

use std::ops::Range;

use crate::scanner::{self, RawTextKind, Token};
use crate::{Limits, PageSpeedError};

/// Removes HTML, CSS (`<style>`), and JavaScript (`<script>`) comments while preserving IE
/// conditional comments, string/template/regex literals, URLs, CSS token boundaries, JavaScript
/// ASI line terminators, and safe markup boundaries.
///
/// Equivalent to `RemoveComments::apply($buffer)` in PHP, with safety guards:
/// - strictly linear $O(n)$ execution (precomputed next-token index with no per-comment lookahead);
/// - preserves IE conditional comments (`<!--[if ...]>`, `<!--[if !IE]><!-->`, `<!--<![endif]-->`);
/// - never fuses adjacent text into HTML markup when stripping a comment;
/// - strips `/* ... */` inside `<style>` while preserving CSS strings, token separators, and never
///   stripping `//`;
/// - strips `/* ... */` and `//` inside JavaScript `<script>` elements while preserving single/double
///   quoted strings, template literals (including nested `${...}` expressions), regex literals,
///   all ECMAScript line terminators (`\n`, `\r`, U+2028, U+2029) needed for automatic semicolon
///   insertion, and non-JS `<script>` types (such as `application/ld+json`).
pub fn remove_comments(html: &str) -> Result<String, PageSpeedError> {
    remove_comments_with_limits(html, &Limits::default())
}

/// Runs [`remove_comments`] with explicit [`Limits`].
pub fn remove_comments_with_limits(html: &str, limits: &Limits) -> Result<String, PageSpeedError> {
    limits.check_len(html.len())?;

    if html.is_empty() {
        return Ok(String::new());
    }

    let tokens = scanner::scan(html);

    // Precompute the next non-removable token span in one O(n) backward pass so adjacent HTML
    // comments never cause quadratic lookahead.
    let mut next_span: Vec<Option<Range<usize>>> = vec![None; tokens.len()];
    let mut upcoming: Option<Range<usize>> = None;
    for idx in (0..tokens.len()).rev() {
        next_span[idx] = upcoming.clone();
        match &tokens[idx] {
            Token::Comment {
                is_conditional: false,
                ..
            } => {}
            Token::Doctype(s)
            | Token::Comment { span: s, .. }
            | Token::StartTag { span: s, .. }
            | Token::EndTag { span: s, .. }
            | Token::RawText { content_span: s, .. }
            | Token::Text(s) => {
                if !s.is_empty() {
                    upcoming = Some(s.clone());
                }
            }
        }
    }

    let mut out = String::with_capacity(html.len());
    let mut last_script_is_js = true;

    for (idx, tok) in tokens.iter().enumerate() {
        match tok {
            Token::StartTag {
                span,
                name_span,
                attrs,
                ..
            } => {
                if html[name_span.clone()].eq_ignore_ascii_case("script") {
                    last_script_is_js = is_javascript_script_tag(html, attrs);
                }
                out.push_str(&html[span.clone()]);
            }
            Token::Comment { span, is_conditional } => {
                if *is_conditional {
                    out.push_str(&html[span.clone()]);
                } else {
                    let next_bytes = next_span[idx]
                        .as_ref()
                        .map_or(&b""[..], |s| html[s.clone()].as_bytes());
                    if comment_removal_would_create_markup(out.as_bytes(), next_bytes) {
                        out.push_str(&html[span.clone()]);
                    }
                }
            }
            Token::RawText { kind, content_span } => {
                let raw = &html[content_span.clone()];
                match kind {
                    RawTextKind::Style => {
                        out.push_str(&strip_css_comments(raw));
                    }
                    RawTextKind::Script if last_script_is_js => {
                        out.push_str(&strip_js_comments(raw));
                    }
                    _ => {
                        out.push_str(raw);
                    }
                }
            }
            Token::Doctype(s) | Token::EndTag { span: s, .. } | Token::Text(s) => {
                out.push_str(&html[s.clone()]);
            }
        }
    }

    Ok(out)
}

/// Prevents removing an HTML comment from fusing inert text on the left with bytes on the right
/// into an HTML tag, comment, declaration, or character reference.
fn comment_removal_would_create_markup(left: &[u8], right: &[u8]) -> bool {
    let Some(&r0) = right.first() else {
        return false;
    };
    let Some(&l0) = left.last() else {
        return false;
    };

    if l0 == b'<' && (r0.is_ascii_alphabetic() || matches!(r0, b'/' | b'!' | b'?')) {
        return true;
    }

    if left.ends_with(b"<!") && (r0 == b'-' || r0.is_ascii_alphabetic() || r0 == b'[') {
        return true;
    }

    if left.ends_with(b"</") && r0.is_ascii_alphabetic() {
        return true;
    }

    if left.ends_with(b"<!-") && r0 == b'-' {
        return true;
    }

    if l0 == b'&' && (r0.is_ascii_alphanumeric() || r0 == b'#') {
        return true;
    }

    false
}

fn is_javascript_script_tag(html: &str, attrs: &[scanner::Attr]) -> bool {
    for attr in attrs {
        if !html[attr.name_span.clone()].eq_ignore_ascii_case("type") {
            continue;
        }
        let Some(val) = &attr.value else {
            return true;
        };
        let ty = html[val.value_span.clone()].trim();
        let essence = ty.split(';').next().unwrap_or(ty).trim();
        if essence.is_empty() {
            return true;
        }
        return essence.eq_ignore_ascii_case("module")
            || essence.eq_ignore_ascii_case("text/javascript")
            || essence.eq_ignore_ascii_case("application/javascript")
            || essence.eq_ignore_ascii_case("text/ecmascript")
            || essence.eq_ignore_ascii_case("application/ecmascript")
            || essence.eq_ignore_ascii_case("application/x-javascript")
            || essence.eq_ignore_ascii_case("text/x-javascript")
            || essence.eq_ignore_ascii_case("text/jscript")
            || essence.eq_ignore_ascii_case("text/livescript")
            || essence.eq_ignore_ascii_case("text/x-ecmascript")
            || essence.eq_ignore_ascii_case("application/x-ecmascript");
    }
    true
}

/// Linear CSS `/* ... */` comment stripper preserving string literals, token boundaries, and
/// closing-tag safety.
pub(crate) fn strip_css_comments(css: &str) -> String {
    let bytes = css.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    while i < len {
        let ch = bytes[i];

        if escaped {
            let next_end = next_char_end(css, i);
            out.push_str(&css[i..next_end]);
            i = next_end;
            escaped = false;
            continue;
        }

        if in_single || in_double {
            if ch == b'\\' {
                out.push('\\');
                escaped = true;
                i += 1;
                continue;
            }
            if (in_single && ch == b'\'') || (in_double && ch == b'"') {
                in_single = false;
                in_double = false;
            }
            let next_end = next_char_end(css, i);
            out.push_str(&css[i..next_end]);
            i = next_end;
            continue;
        }

        if ch == b'\'' {
            in_single = true;
            out.push('\'');
            i += 1;
            continue;
        }
        if ch == b'"' {
            in_double = true;
            out.push('"');
            i += 1;
            continue;
        }

        if ch == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let comment_start = i;
            i += 2;
            let mut closed = false;
            while i + 1 < len {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                // Unterminated CSS comment: preserve verbatim to avoid hiding trailing tokens.
                out.push_str(&css[comment_start..]);
                break;
            }
            let rest = &bytes[i..];
            // If removing this CSS comment sits directly between two non-delimiter tokens (for
            // example `a/**/.active` where inserting a space would turn a compound selector into a
            // descendant selector, or `1px/*c*/solid` where omitting it would merge tokens),
            // preserve the comment verbatim instead of guessing selector/value context.
            if css_comment_must_stay(out.as_bytes(), rest)
                || splice_creates_close_tag(out.as_bytes(), rest, b"</style")
            {
                out.push_str(&css[comment_start..i]);
            }
            continue;
        }

        let next_end = next_char_end(css, i);
        out.push_str(&css[i..next_end]);
        i = next_end;
    }

    out
}

/// Returns `true` if removing a CSS comment between `left` and `right` could merge adjacent tokens
/// or alter selector combinators (e.g. `a/**/.active` vs `a .active`, `1px/*c*/solid`, `/` + `*`).
fn css_comment_must_stay(left: &[u8], right: &[u8]) -> bool {
    let (Some(&l), Some(&r)) = (left.last(), right.first()) else {
        return false;
    };
    if l.is_ascii_whitespace() || r.is_ascii_whitespace() {
        return false;
    }
    if (l == b'/' && r == b'*') || (l == b'*' && r == b'/') {
        return true;
    }
    let left_delim = matches!(l, b'{' | b'}' | b';' | b',' | b'(' | b'[');
    let right_delim = matches!(r, b'{' | b'}' | b';' | b',' | b')' | b']');
    !(left_delim || right_delim)
}

/// Linear JavaScript `/* ... */` and `// ...` comment stripper preserving strings, template
/// literals (with nested `${...}` expressions), regex literals, ECMAScript line terminators
/// (`\n`, `\r`, U+2028, U+2029), and closing-tag safety.
pub(crate) fn strip_js_comments(js: &str) -> String {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum State {
        Code,
        SingleQuote,
        DoubleQuote,
        Template,
        Regex { in_char_class: bool },
    }

    let bytes = js.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    let mut state = State::Code;
    let mut template_brace_stack: Vec<usize> = Vec::new();
    let mut escaped = false;

    while i < len {
        let ch = bytes[i];

        if escaped {
            let next_end = next_char_end(js, i);
            out.push_str(&js[i..next_end]);
            i = next_end;
            escaped = false;
            continue;
        }

        match state {
            State::SingleQuote => {
                if ch == b'\\' {
                    out.push('\\');
                    escaped = true;
                    i += 1;
                    continue;
                }
                if ch == b'\'' {
                    state = State::Code;
                }
                let next_end = next_char_end(js, i);
                out.push_str(&js[i..next_end]);
                i = next_end;
            }
            State::DoubleQuote => {
                if ch == b'\\' {
                    out.push('\\');
                    escaped = true;
                    i += 1;
                    continue;
                }
                if ch == b'"' {
                    state = State::Code;
                }
                let next_end = next_char_end(js, i);
                out.push_str(&js[i..next_end]);
                i = next_end;
            }
            State::Template => {
                if ch == b'\\' {
                    out.push('\\');
                    escaped = true;
                    i += 1;
                    continue;
                }
                if ch == b'`' {
                    state = State::Code;
                    out.push('`');
                    i += 1;
                    continue;
                }
                if ch == b'$' && bytes.get(i + 1) == Some(&b'{') {
                    template_brace_stack.push(1);
                    state = State::Code;
                    out.push_str("${");
                    i += 2;
                    continue;
                }
                let next_end = next_char_end(js, i);
                out.push_str(&js[i..next_end]);
                i = next_end;
            }
            State::Regex { in_char_class } => {
                if ch == b'\\' {
                    out.push('\\');
                    escaped = true;
                    i += 1;
                    continue;
                }
                if in_char_class {
                    if ch == b']' {
                        state = State::Regex { in_char_class: false };
                    }
                    let next_end = next_char_end(js, i);
                    out.push_str(&js[i..next_end]);
                    i = next_end;
                    continue;
                }
                if ch == b'[' {
                    state = State::Regex { in_char_class: true };
                    out.push('[');
                    i += 1;
                    continue;
                }
                if ch == b'/' {
                    state = State::Code;
                    out.push('/');
                    i += 1;
                    while i < len && bytes[i].is_ascii_alphabetic() {
                        out.push(char::from(bytes[i]));
                        i += 1;
                    }
                    continue;
                }
                if js_line_terminator_len(&bytes[i..]) > 0 {
                    // Regex literals cannot span unescaped line terminators.
                    state = State::Code;
                }
                let next_end = next_char_end(js, i);
                out.push_str(&js[i..next_end]);
                i = next_end;
            }
            State::Code => {
                if ch == b'\'' {
                    state = State::SingleQuote;
                    out.push('\'');
                    i += 1;
                    continue;
                }
                if ch == b'"' {
                    state = State::DoubleQuote;
                    out.push('"');
                    i += 1;
                    continue;
                }
                if ch == b'`' {
                    state = State::Template;
                    out.push('`');
                    i += 1;
                    continue;
                }
                if ch == b'{'
                    && let Some(depth) = template_brace_stack.last_mut()
                {
                    *depth = depth.saturating_add(1);
                    out.push('{');
                    i += 1;
                    continue;
                }
                if ch == b'}'
                    && let Some(depth) = template_brace_stack.last_mut()
                {
                    *depth -= 1;
                    out.push('}');
                    i += 1;
                    if *depth == 0 {
                        template_brace_stack.pop();
                        state = State::Template;
                    }
                    continue;
                }

                // Multi-line comment `/* ... */`
                if ch == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    let comment_start = i;
                    i += 2;
                    let mut closed = false;
                    let mut had_line_terminator = false;
                    while i + 1 < len {
                        let lt_len = js_line_terminator_len(&bytes[i..]);
                        if lt_len > 0 {
                            had_line_terminator = true;
                            i += lt_len;
                            continue;
                        }
                        if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                            i += 2;
                            closed = true;
                            break;
                        }
                        i += 1;
                    }
                    if !closed {
                        out.push_str(&js[comment_start..]);
                        break;
                    }
                    let rest = &bytes[i..];
                    // Per ECMAScript §12.4, a multi-line comment containing any LineTerminator
                    // acts as a LineTerminator for automatic semicolon insertion (ASI). Preserve a
                    // newline whenever neither side already has a line terminator.
                    if had_line_terminator {
                        if !ends_with_js_line_terminator(out.as_bytes()) && js_line_terminator_len(rest) == 0
                        {
                            out.push('\n');
                        }
                    } else if needs_js_separator(out.as_bytes(), rest)
                        || splice_creates_close_tag(out.as_bytes(), rest, b"</script")
                        || splice_creates_html_comment_in_script(out.as_bytes(), rest)
                    {
                        out.push(' ');
                    }
                    continue;
                }

                // Single-line comment `// ...`
                if ch == b'/' && bytes.get(i + 1) == Some(&b'/') {
                    i += 2;
                    while i < len && js_line_terminator_len(&bytes[i..]) == 0 {
                        i += 1;
                    }
                    // Preserve the line terminator (including U+2028/U+2029) so ASI never breaks.
                    let lt_len = js_line_terminator_len(&bytes[i..]);
                    if lt_len > 0 {
                        out.push_str(&js[i..i + lt_len]);
                        i += lt_len;
                    } else if splice_creates_close_tag(out.as_bytes(), &bytes[i..], b"</script") {
                        out.push(' ');
                    }
                    continue;
                }

                // Potential regex literal `/`
                if ch == b'/' && is_regex_start_context(out.as_bytes()) {
                    state = State::Regex { in_char_class: false };
                    out.push('/');
                    i += 1;
                    continue;
                }

                let next_end = next_char_end(js, i);
                out.push_str(&js[i..next_end]);
                i = next_end;
            }
        }
    }

    out
}

/// Returns the byte length of an ECMAScript LineTerminator at the start of `bytes` (`\r\n`, `\n`,
/// `\r`, U+2028 LINE SEPARATOR, or U+2029 PARAGRAPH SEPARATOR), or `0` if none.
fn js_line_terminator_len(bytes: &[u8]) -> usize {
    match bytes {
        [b'\r', b'\n', ..] => 2,
        [b'\n' | b'\r', ..] => 1,
        [0xE2, 0x80, 0xA8 | 0xA9, ..] => 3,
        _ => 0,
    }
}

fn ends_with_js_line_terminator(bytes: &[u8]) -> bool {
    if matches!(bytes.last(), Some(b'\n' | b'\r')) {
        return true;
    }
    bytes.len() >= 3
        && bytes[bytes.len() - 3] == 0xE2
        && bytes[bytes.len() - 2] == 0x80
        && matches!(bytes[bytes.len() - 1], 0xA8 | 0xA9)
}

fn next_char_end(s: &str, idx: usize) -> usize {
    let mut end = idx + 1;
    while end < s.len() && !s.is_char_boundary(end) {
        end += 1;
    }
    end
}

fn is_regex_start_context(out: &[u8]) -> bool {
    let mut k = out.len();
    while k > 0 && out[k - 1].is_ascii_whitespace() {
        k -= 1;
    }
    if k == 0 {
        return true;
    }
    let prev = out[k - 1];
    if matches!(
        prev,
        b'=' | b'('
            | b'['
            | b','
            | b':'
            | b'?'
            | b'!'
            | b'{'
            | b'}'
            | b';'
            | b'+'
            | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'&'
            | b'|'
            | b'^'
            | b'~'
            | b'<'
            | b'>'
    ) {
        return true;
    }

    // Check keywords like `return`, `case`, `throw`, `typeof`, `void`, `delete`, `in`, `of`, `new`
    if is_js_ident_part(prev) {
        let end = k;
        while k > 0 && is_js_ident_part(out[k - 1]) {
            k -= 1;
        }
        let word = &out[k..end];
        return matches!(
            word,
            b"return"
                | b"case"
                | b"throw"
                | b"typeof"
                | b"void"
                | b"delete"
                | b"in"
                | b"instanceof"
                | b"of"
                | b"new"
                | b"else"
                | b"do"
                | b"yield"
                | b"await"
        );
    }

    false
}

fn is_js_ident_part(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$')
}

fn needs_js_separator(left: &[u8], right: &[u8]) -> bool {
    let (Some(&l), Some(&r)) = (left.last(), right.first()) else {
        return false;
    };
    if is_js_ident_part(l) && is_js_ident_part(r) {
        return true;
    }
    if (l == b'+' && r == b'+')
        || (l == b'-' && r == b'-')
        || (l == b'/' && matches!(r, b'/' | b'*'))
        || (l == b'<' && r == b'!')
        || (l == b'-' && r == b'>')
    {
        return true;
    }
    false
}

fn splice_creates_close_tag(left: &[u8], right: &[u8], close_tag: &[u8]) -> bool {
    let max_left = close_tag.len().saturating_sub(1).min(left.len());
    let max_right = close_tag.len().saturating_sub(1).min(right.len());
    if max_left == 0 || max_right == 0 {
        return false;
    }
    let mut combined = Vec::with_capacity(max_left + max_right);
    combined.extend_from_slice(&left[left.len() - max_left..]);
    combined.extend_from_slice(&right[..max_right]);
    combined
        .windows(close_tag.len())
        .any(|w| w.eq_ignore_ascii_case(close_tag))
}

fn splice_creates_html_comment_in_script(left: &[u8], right: &[u8]) -> bool {
    splice_creates_close_tag(left, right, b"<!--") || splice_creates_close_tag(left, right, b"-->")
}
