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

    let search_start = start + 4;
    let end = find_bytes(&bytes[search_start..], b"-->")
        .map(|rel| search_start + rel + 3)
        .unwrap_or(len);

    let slice = &bytes[start..end];
    let is_conditional = is_ie_conditional_comment(slice);

    tokens.push(Token::Comment {
        span: start..end,
        is_conditional,
    });
    Some(end)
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
    // Skip until `>`; an unterminated end tag consumes to EOF as text (O(n), matches HTML5).
    while j < bytes.len() && bytes[j] != b'>' {
        j += 1;
    }
    if j >= bytes.len() {
        push_or_merge_text(tokens, start..bytes.len());
        return Some(bytes.len());
    }
    let end = j + 1;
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
    let mut self_closing = false;

    while j < len {
        while j < len && is_html_space(bytes[j]) {
            j += 1;
        }
        if j >= len {
            push_or_merge_text(tokens, start..len);
            return Some((len, None));
        }
        if bytes[j] == b'>' {
            let end = j + 1;
            let raw_kind = if self_closing {
                None
            } else {
                RawTextKind::from_tag_name(&input[name_start..name_end])
            };
            tokens.push(Token::StartTag {
                span: start..end,
                name_span: name_start..name_end,
                attrs,
                self_closing,
            });
            return Some((end, raw_kind));
        }
        if bytes[j] == b'/' {
            if bytes.get(j + 1) == Some(&b'>') {
                self_closing = true;
                j += 1;
                continue;
            }
            // Stray `/` inside tag: skip and continue
            j += 1;
            continue;
        }

        // Parse attribute name
        let attr_name_start = j;
        while j < len
            && !is_html_space(bytes[j])
            && bytes[j] != b'='
            && bytes[j] != b'>'
            && !(bytes[j] == b'/' && bytes.get(j + 1) == Some(&b'>'))
        {
            j += 1;
        }
        let attr_name_end = j;
        if attr_name_end == attr_name_start {
            j += 1;
            continue;
        }

        let mut after_name = j;
        while after_name < len && is_html_space(bytes[after_name]) {
            after_name += 1;
        }

        let (attr_end, value) = if bytes.get(after_name) == Some(&b'=') {
            let mut v = after_name + 1;
            while v < len && is_html_space(bytes[v]) {
                v += 1;
            }
            if v >= len {
                push_or_merge_text(tokens, start..len);
                return Some((len, None));
            }
            match bytes[v] {
                b'"' => {
                    let raw_start = v;
                    let val_start = v + 1;
                    let close = bytes[val_start..]
                        .iter()
                        .position(|&b| b == b'"')
                        .map(|rel| val_start + rel);
                    let Some(val_end) = close else {
                        push_or_merge_text(tokens, start..len);
                        return Some((len, None));
                    };
                    let raw_end = val_end + 1;
                    j = raw_end;
                    (
                        raw_end,
                        Some(AttrValue {
                            raw_span: raw_start..raw_end,
                            value_span: val_start..val_end,
                            quote: Quote::Double,
                        }),
                    )
                }
                b'\'' => {
                    let raw_start = v;
                    let val_start = v + 1;
                    let close = bytes[val_start..]
                        .iter()
                        .position(|&b| b == b'\'')
                        .map(|rel| val_start + rel);
                    let Some(val_end) = close else {
                        push_or_merge_text(tokens, start..len);
                        return Some((len, None));
                    };
                    let raw_end = val_end + 1;
                    j = raw_end;
                    (
                        raw_end,
                        Some(AttrValue {
                            raw_span: raw_start..raw_end,
                            value_span: val_start..val_end,
                            quote: Quote::Single,
                        }),
                    )
                }
                b'>' => {
                    j = v;
                    (
                        v,
                        Some(AttrValue {
                            raw_span: v..v,
                            value_span: v..v,
                            quote: Quote::Unquoted,
                        }),
                    )
                }
                _ => {
                    let val_start = v;
                    while v < len && !is_html_space(bytes[v]) && bytes[v] != b'>' {
                        v += 1;
                    }
                    // If the attribute ends with `/>`, leave `/` for tag closing
                    if v > val_start && bytes[v - 1] == b'/' && bytes.get(v) == Some(&b'>') {
                        v -= 1;
                    }
                    let val_end = v;
                    j = val_end;
                    (
                        val_end,
                        Some(AttrValue {
                            raw_span: val_start..val_end,
                            value_span: val_start..val_end,
                            quote: Quote::Unquoted,
                        }),
                    )
                }
            }
        } else {
            (attr_name_end, None)
        };

        attrs.push(Attr {
            span: attr_name_start..attr_end,
            name_span: attr_name_start..attr_name_end,
            value,
        });
    }

    push_or_merge_text(tokens, start..len);
    Some((len, None))
}

fn scan_rawtext(bytes: &[u8], start: usize, kind: RawTextKind, tokens: &mut Vec<Token>) -> usize {
    let len = bytes.len();
    let Some(close_name) = kind.closing_tag_name() else {
        // `<plaintext>` consumes the remainder of the document.
        if start < len {
            tokens.push(Token::RawText {
                kind,
                content_span: start..len,
            });
        }
        return len;
    };

    let close_bytes = close_name.as_bytes();
    let mut i = start;
    while i < len {
        if bytes[i] == b'<'
            && bytes.get(i + 1) == Some(&b'/')
            && i + 2 + close_bytes.len() <= len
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

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}
