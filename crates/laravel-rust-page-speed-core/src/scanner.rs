//! Linear-time HTML5-aware lexical scanner.
//!
//! Splits an HTML document into exact byte-span tokens without backtracking so transforms only
//! inspect real HTML tags, attributes, comments, and rawtext elements.

use std::ops::Range;

/// Kind of rawtext or RCDATA element whose body must not be scanned as normal HTML markup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RawTextKind {
    Script,
    Style,
    Textarea,
    Title,
    Xmp,
    Plaintext,
    Iframe,
    Noembed,
    Noframes,
    Noscript,
}

impl RawTextKind {
    fn from_tag_name(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("script") {
            Some(Self::Script)
        } else if name.eq_ignore_ascii_case("style") {
            Some(Self::Style)
        } else if name.eq_ignore_ascii_case("textarea") {
            Some(Self::Textarea)
        } else if name.eq_ignore_ascii_case("title") {
            Some(Self::Title)
        } else if name.eq_ignore_ascii_case("xmp") {
            Some(Self::Xmp)
        } else if name.eq_ignore_ascii_case("plaintext") {
            Some(Self::Plaintext)
        } else if name.eq_ignore_ascii_case("iframe") {
            Some(Self::Iframe)
        } else if name.eq_ignore_ascii_case("noembed") {
            Some(Self::Noembed)
        } else if name.eq_ignore_ascii_case("noframes") {
            Some(Self::Noframes)
        } else if name.eq_ignore_ascii_case("noscript") {
            Some(Self::Noscript)
        } else {
            None
        }
    }

    fn closing_tag_name(self) -> Option<&'static str> {
        match self {
            Self::Script => Some("script"),
            Self::Style => Some("style"),
            Self::Textarea => Some("textarea"),
            Self::Title => Some("title"),
            Self::Xmp => Some("xmp"),
            Self::Plaintext => None,
            Self::Iframe => Some("iframe"),
            Self::Noembed => Some("noembed"),
            Self::Noframes => Some("noframes"),
            Self::Noscript => Some("noscript"),
        }
    }
}

/// Quote style of an HTML attribute value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Quote {
    Double,
    Single,
    Unquoted,
}

/// Parsed attribute value inside a start tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttrValue {
    /// Span including quotes (if any).
    pub(crate) raw_span: Range<usize>,
    /// Span of the inner value without surrounding quotes.
    pub(crate) value_span: Range<usize>,
    /// Quote style.
    pub(crate) quote: Quote,
}

/// Parsed attribute inside an HTML start tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Attr {
    /// Full span from attribute name start to end of value (or name end if boolean).
    pub(crate) span: Range<usize>,
    /// Span of the attribute name.
    pub(crate) name_span: Range<usize>,
    /// Value, if `=...` is present.
    pub(crate) value: Option<AttrValue>,
}

/// A lexical token produced by scanning an HTML string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Token {
    Doctype(Range<usize>),
    Comment {
        span: Range<usize>,
        is_conditional: bool,
    },
    StartTag {
        span: Range<usize>,
        name_span: Range<usize>,
        attrs: Vec<Attr>,
        self_closing: bool,
    },
    EndTag {
        span: Range<usize>,
        name_span: Range<usize>,
    },
    RawText {
        kind: RawTextKind,
        content_span: Range<usize>,
    },
    Text(Range<usize>),
}

/// Scans `input` in a single $O(n)$ pass into non-overlapping [`Token`]s covering all bytes.
pub(crate) fn scan(input: &str) -> Vec<Token> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < len {
        if bytes[i] != b'<' {
            let start = i;
            i += 1;
            while i < len && bytes[i] != b'<' {
                i += 1;
            }
            tokens.push(Token::Text(start..i));
            continue;
        }

        // At `<`
        if let Some(next_i) = try_scan_comment(bytes, i, &mut tokens) {
            i = next_i;
            continue;
        }

        if let Some(next_i) = try_scan_doctype(bytes, i, &mut tokens) {
            i = next_i;
            continue;
        }

        if let Some(next_i) = try_scan_end_tag(bytes, i, &mut tokens) {
            i = next_i;
            continue;
        }

        if let Some((next_i, raw_kind)) = try_scan_start_tag(input, bytes, i, &mut tokens) {
            i = next_i;
            if let Some(kind) = raw_kind {
                i = scan_rawtext(bytes, i, kind, &mut tokens);
            }
            continue;
        }

        // Literal `<` that does not start a valid tag/comment/doctype -> text
        let start = i;
        i += 1;
        while i < len && bytes[i] != b'<' {
            i += 1;
        }
        push_or_merge_text(&mut tokens, start..i);
    }

    tokens
}

fn push_or_merge_text(tokens: &mut Vec<Token>, span: Range<usize>) {
    if span.is_empty() {
        return;
    }
    if let Some(Token::Text(prev)) = tokens.last_mut()
        && prev.end == span.start
    {
        prev.end = span.end;
        return;
    }
    tokens.push(Token::Text(span));
}

fn try_scan_comment(bytes: &[u8], start: usize, tokens: &mut Vec<Token>) -> Option<usize> {
    if !bytes[start..].starts_with(b"<!--") {
        return None;
    }

    let len = bytes.len();
    // Handle HTML5 abrupt-closing comments `<!-->` and `<!--->`
    if bytes[start..].starts_with(b"<!-->") {
        tokens.push(Token::Comment {
            span: start..start + 5,
            is_conditional: false,
        });
        return Some(start + 5);
    }
    if bytes[start..].starts_with(b"<!--->") {
        tokens.push(Token::Comment {
            span: start..start + 6,
            is_conditional: false,
        });
        return Some(start + 6);
    }

    // HTML5 closes comments at either `-->` or `--!>` (comment end bang state).
    let search_start = start + 4;
    let end = find_comment_end(&bytes[search_start..])
        .map(|rel_end| search_start + rel_end)
        .unwrap_or(len);

    let slice = &bytes[start..end];
    let is_conditional = is_ie_conditional_comment(slice);

    tokens.push(Token::Comment {
        span: start..end,
        is_conditional,
    });
    Some(end)
}

/// Finds the end offset (exclusive) of the first `-->` or `--!>` in `haystack`.
fn find_comment_end(haystack: &[u8]) -> Option<usize> {
    let len = haystack.len();
    let mut i = 0;
    while i + 2 < len {
        if haystack[i] == b'-' && haystack[i + 1] == b'-' {
            if haystack[i + 2] == b'>' {
                return Some(i + 3);
            }
            if haystack[i + 2] == b'!' && haystack.get(i + 3) == Some(&b'>') {
                return Some(i + 4);
            }
        }
        i += 1;
    }
    None
}

fn is_ie_conditional_comment(comment: &[u8]) -> bool {
    // Downlevel-hidden / downlevel-revealed IE conditional comments:
    // <!--[if ...]>...<![endif]-->
    // <!--[if !IE]><!-->
    // <!--<![endif]-->
    if comment.len() >= 7 && comment[..7].eq_ignore_ascii_case(b"<!--[if") {
        return true;
    }
    if comment.len() >= 13 && comment[..13].eq_ignore_ascii_case(b"<!--<![endif]") {
        return true;
    }
    if comment.len() >= 12 && comment[comment.len() - 12..].eq_ignore_ascii_case(b"<![endif]-->") {
        return true;
    }
    false
}

fn try_scan_doctype(bytes: &[u8], start: usize, tokens: &mut Vec<Token>) -> Option<usize> {
    if bytes.len() < start + 9 || !bytes[start..start + 9].eq_ignore_ascii_case(b"<!doctype") {
        return None;
    }
    let end = bytes[start + 9..]
        .iter()
        .position(|&b| b == b'>')
        .map(|rel| start + 9 + rel + 1)
        .unwrap_or(bytes.len());
    tokens.push(Token::Doctype(start..end));
    Some(end)
}

fn try_scan_end_tag(bytes: &[u8], start: usize, tokens: &mut Vec<Token>) -> Option<usize> {
    if bytes.get(start + 1) != Some(&b'/') {
        return None;
    }
    let name_start = start + 2;
    let first = *bytes.get(name_start)?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    let mut j = name_start + 1;
    while j < bytes.len() && is_tag_name_char(bytes[j]) {
        j += 1;
    }
    let name_end = j;

    // HTML5 end tags share the same attribute-scanning states as start tags (so `>` inside quoted
    // end-tag attribute values does not prematurely close the end tag).
    let Some((end, _self_closing)) = scan_tag_attributes(bytes, j, None) else {
        // Unterminated end tag consumes to EOF as text (O(n), matches HTML5).
        push_or_merge_text(tokens, start..bytes.len());
        return Some(bytes.len());
    };

    tokens.push(Token::EndTag {
        span: start..end,
        name_span: name_start..name_end,
    });
    Some(end)
}

fn try_scan_start_tag(
    input: &str,
    bytes: &[u8],
    start: usize,
    tokens: &mut Vec<Token>,
) -> Option<(usize, Option<RawTextKind>)> {
    let name_start = start + 1;
    let first = *bytes.get(name_start)?;
    if !first.is_ascii_alphabetic() {
        return None;
    }

    let len = bytes.len();
    let mut j = name_start + 1;
    while j < len && is_tag_name_char(bytes[j]) {
        j += 1;
    }
    let name_end = j;

    // Must be followed by whitespace, `/`, or `>`
    if j < len && !is_html_space(bytes[j]) && bytes[j] != b'/' && bytes[j] != b'>' {
        return None;
    }

    let mut attrs = Vec::new();
    let Some((end, self_closing)) = scan_tag_attributes(bytes, j, Some(&mut attrs)) else {
        // Unterminated tag reaches EOF; treat whole tail as text (O(n), no backtracking).
        push_or_merge_text(tokens, start..len);
        return Some((len, None));
    };

    // In HTML5, rawtext/RCDATA elements (`<script>`, `<style>`, `<textarea>`, `<title>`, `<xmp>`,
    // `<plaintext>`, `<iframe>`, `<noembed>`, `<noframes>`, `<noscript>`) are NOT self-closing in
    // HTML content even if a trailing `/` is written (`<script/>` still enters script data state).
    let raw_kind = RawTextKind::from_tag_name(&input[name_start..name_end]);

    tokens.push(Token::StartTag {
        span: start..end,
        name_span: name_start..name_end,
        attrs,
        self_closing,
    });
    Some((end, raw_kind))
}

/// Scans HTML5 tag attributes starting at `j` (just after the tag name) until the closing `>`.
///
/// Returns `Some((end_after_gt, self_closing))` or `None` if EOF is reached before `>`.
fn scan_tag_attributes(
    bytes: &[u8],
    mut j: usize,
    mut attrs: Option<&mut Vec<Attr>>,
) -> Option<(usize, bool)> {
    let len = bytes.len();

    while j < len {
        while j < len && is_html_space(bytes[j]) {
            j += 1;
        }
        if j >= len {
            return None;
        }

        if bytes[j] == b'>' {
            return Some((j + 1, false));
        }

        if bytes[j] == b'/' {
            if bytes.get(j + 1) == Some(&b'>') {
                return Some((j + 2, true));
            }
            // Stray `/` in before-attribute-name state (HTML5 self-closing state fallback).
            j += 1;
            continue;
        }

        // HTML5 before-attribute-name state: a leading `=` starts a new attribute whose name
        // begins with `=` (e.g. `=style="color:red"` is named `=style`, not `style`).
        let attr_name_start = j;
        if bytes[j] == b'=' {
            j += 1;
        }
        // HTML5 attribute-name state: terminates at whitespace, `/`, `>`, or `=`.
        while j < len && !is_html_space(bytes[j]) && bytes[j] != b'=' && bytes[j] != b'>' && bytes[j] != b'/'
        {
            j += 1;
        }
        let attr_name_end = j;

        // Skip whitespace after attribute name
        let after_name = j;
        while j < len && is_html_space(bytes[j]) {
            j += 1;
        }

        if j < len && bytes[j] == b'=' {
            j += 1;
            while j < len && is_html_space(bytes[j]) {
                j += 1;
            }
            if j >= len {
                return None;
            }
            if bytes[j] == b'>' {
                // `<tag attr=>` (HTML5 before-attribute-value `>` parse error: empty value + emit).
                if let Some(list) = attrs.as_deref_mut() {
                    list.push(Attr {
                        span: attr_name_start..j,
                        name_span: attr_name_start..attr_name_end,
                        value: Some(AttrValue {
                            raw_span: j..j,
                            value_span: j..j,
                            quote: Quote::Unquoted,
                        }),
                    });
                }
                return Some((j + 1, false));
            }

            let val_start = j;
            let (raw_span, value_span, quote, next_j) = if bytes[j] == b'"' || bytes[j] == b'\'' {
                let q_byte = bytes[j];
                let quote = if q_byte == b'"' {
                    Quote::Double
                } else {
                    Quote::Single
                };
                let inner_start = j + 1;
                let mut v = inner_start;
                while v < len && bytes[v] != q_byte {
                    v += 1;
                }
                if v >= len {
                    return None;
                }
                (val_start..v + 1, inner_start..v, quote, v + 1)
            } else {
                // HTML5 attribute value (unquoted) state: terminates ONLY at whitespace or `>`.
                // `/` is part of the unquoted value (e.g. `<img src=https://example.com/>` has
                // value `https://example.com/` and is NOT self-closing).
                let mut v = j;
                while v < len && !is_html_space(bytes[v]) && bytes[v] != b'>' {
                    v += 1;
                }
                (val_start..v, val_start..v, Quote::Unquoted, v)
            };

            j = next_j;
            if let Some(list) = attrs.as_deref_mut() {
                list.push(Attr {
                    span: attr_name_start..raw_span.end,
                    name_span: attr_name_start..attr_name_end,
                    value: Some(AttrValue {
                        raw_span,
                        value_span,
                        quote,
                    }),
                });
            }
        } else {
            // Boolean attribute without `=`
            if let Some(list) = attrs.as_deref_mut() {
                list.push(Attr {
                    span: attr_name_start..after_name,
                    name_span: attr_name_start..attr_name_end,
                    value: None,
                });
            }
        }
    }

    None
}

fn scan_rawtext(bytes: &[u8], start: usize, kind: RawTextKind, tokens: &mut Vec<Token>) -> usize {
    let len = bytes.len();
    let Some(close_name) = kind.closing_tag_name() else {
        // `<plaintext>` runs to EOF in HTML5.
        tokens.push(Token::RawText {
            kind,
            content_span: start..len,
        });
        return len;
    };

    let close_bytes = close_name.as_bytes();
    let mut i = start;

    while i + 2 + close_bytes.len() <= len {
        if bytes[i] == b'<'
            && bytes[i + 1] == b'/'
            && bytes[i + 2..i + 2 + close_bytes.len()].eq_ignore_ascii_case(close_bytes)
        {
            let after = i + 2 + close_bytes.len();
            if after < len && (is_html_space(bytes[after]) || bytes[after] == b'/' || bytes[after] == b'>') {
                tokens.push(Token::RawText {
                    kind,
                    content_span: start..i,
                });
                return i;
            }
        }
        i += 1;
    }

    // Unterminated rawtext element consumes to EOF.
    tokens.push(Token::RawText {
        kind,
        content_span: start..len,
    });
    len
}

fn is_tag_name_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b':' | b'_' | b'.')
}

pub(crate) fn is_html_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0C)
}
