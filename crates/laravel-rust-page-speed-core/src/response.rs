//! Response eligibility checks for HTML and API middlewares.
//!
//! Pure functions operating on HTTP status codes, header byte pairs, and HTML metadata,
//! independent of any web framework.

use crate::scanner::{self, Token};

const DISALLOWED_TRANSFORM_HEADERS: [&[u8]; 10] = [
    b"content-disposition",
    b"content-range",
    b"trailer",
    b"transfer-encoding",
    b"etag",
    b"last-modified",
    b"content-md5",
    b"content-digest",
    b"repr-digest",
    b"digest",
];

const CSP_HASH_PREFIXES: [&[u8]; 3] = [b"'sha256-", b"'sha384-", b"'sha512-"];

/// Returns `true` if a response with `status` and `headers` is eligible for HTML optimization.
///
/// Rejects:
/// - informational, bodyless, and partial statuses (`1xx`, `204`, `205`, `206`, `304`);
/// - downloads, byte ranges, trailers, chunked transfer encoding, and pre-computed validators or
///   digests (`Content-Disposition`, `Content-Range`, `Trailer`, `Transfer-Encoding`, `ETag`,
///   `Last-Modified`, `Content-MD5`, `Content-Digest`, `Repr-Digest`, `Digest`);
/// - non-`identity` `Content-Encoding`;
/// - `Cache-Control: no-transform`;
/// - `Content-Security-Policy` or `Content-Security-Policy-Report-Only` containing inline hashes
///   (`'sha256-'`, `'sha384-'`, `'sha512-'`);
/// - missing `Content-Type` header or any `Content-Type` whose media type essence is not
///   `text/html`.
pub fn is_html_eligible(
    status: u16,
    headers: impl IntoIterator<Item = (impl AsRef<[u8]>, impl AsRef<[u8]>)>,
) -> bool {
    if (100..200).contains(&status) || matches!(status, 204 | 205 | 206 | 304) {
        return false;
    }

    let mut saw_html_content_type = false;

    for (name, value) in headers {
        let name = name.as_ref();
        let value = value.as_ref();

        if DISALLOWED_TRANSFORM_HEADERS.iter().any(|h| ascii_eq(name, h)) {
            return false;
        }

        if ascii_eq(name, b"content-encoding") {
            if !ascii_eq(trim_ows(value), b"identity") {
                return false;
            }
        } else if ascii_eq(name, b"cache-control") {
            if cache_control_has_directive(value, b"no-transform") {
                return false;
            }
        } else if ascii_eq(name, b"content-security-policy")
            || ascii_eq(name, b"content-security-policy-report-only")
        {
            if CSP_HASH_PREFIXES
                .iter()
                .any(|prefix| ascii_contains(value, prefix))
            {
                return false;
            }
        } else if ascii_eq(name, b"content-type") {
            if !is_html_content_type(value) {
                return false;
            }
            saw_html_content_type = true;
        }
    }

    saw_html_content_type
}

/// Returns `true` if a response with `status` and `headers` is eligible for an API body-rewriting
/// middleware (`MinifyJson` or `ApiResponseCompression`).
///
/// Rejects informational/bodyless/partial statuses (`1xx`, `204`, `205`, `206`, `304`), downloads,
/// byte ranges, trailers, transfer encodings, pre-computed validators or digests, non-`identity`
/// `Content-Encoding`, and `Cache-Control: no-transform`.
pub fn is_api_transform_eligible(
    status: u16,
    headers: impl IntoIterator<Item = (impl AsRef<[u8]>, impl AsRef<[u8]>)>,
) -> bool {
    if (100..200).contains(&status) || matches!(status, 204 | 205 | 206 | 304) {
        return false;
    }

    for (name, value) in headers {
        let name = name.as_ref();
        let value = value.as_ref();

        if DISALLOWED_TRANSFORM_HEADERS.iter().any(|h| ascii_eq(name, h)) {
            return false;
        }
        if ascii_eq(name, b"content-encoding") && !ascii_eq(trim_ows(value), b"identity") {
            return false;
        }
        if ascii_eq(name, b"cache-control") && cache_control_has_directive(value, b"no-transform") {
            return false;
        }
    }

    true
}

/// Returns `true` if the response's CSP headers allow hoisting inline `style="..."` attributes
/// into a `<style>` element without changing whether styles are allowed or blocked.
///
/// Returns `false` when any `Content-Security-Policy` or `Content-Security-Policy-Report-Only`
/// header differentiates between `style-src-attr` and `style-src-elem`, or uses nonces/hashes
/// (`'nonce-'`, `'sha256-'`, `'sha384-'`, `'sha512-'`, `'unsafe-hashes'`) on the effective style
/// directives.
pub fn csp_allows_inline_css_hoist(
    headers: impl IntoIterator<Item = (impl AsRef<[u8]>, impl AsRef<[u8]>)>,
) -> bool {
    for (name, value) in headers {
        let name = name.as_ref();
        if (ascii_eq(name, b"content-security-policy")
            || ascii_eq(name, b"content-security-policy-report-only"))
            && let Ok(policy) = std::str::from_utf8(value.as_ref())
            && !csp_policy_allows_inline_css_hoist(policy)
        {
            return false;
        }
    }
    true
}

/// Returns `true` if `html` contains a `<meta http-equiv="Content-Security-Policy">` tag whose
/// decoded `content` attribute includes an inline hash (`'sha256-'`, `'sha384-'`, or `'sha512-'`),
/// or contains an undecodable character reference in a meta CSP policy.
#[must_use]
pub fn has_meta_csp_hashes(html: &str) -> bool {
    for policy in extract_meta_csp_policies(html) {
        match policy {
            MetaCspPolicy::Ambiguous => return true,
            MetaCspPolicy::Decoded(decoded) => {
                let bytes = decoded.as_bytes();
                if CSP_HASH_PREFIXES
                    .iter()
                    .any(|prefix| ascii_contains(bytes, prefix))
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Returns `true` if all `<meta http-equiv="Content-Security-Policy">` tags in `html` allow
/// hoisting inline `style="..."` attributes into a `<style>` element.
#[must_use]
pub fn meta_csp_allows_inline_css_hoist(html: &str) -> bool {
    for policy in extract_meta_csp_policies(html) {
        match policy {
            MetaCspPolicy::Ambiguous => return false,
            MetaCspPolicy::Decoded(decoded) => {
                if !csp_policy_allows_inline_css_hoist(&decoded) {
                    return false;
                }
            }
        }
    }
    true
}

enum MetaCspPolicy {
    Decoded(String),
    Ambiguous,
}

fn extract_meta_csp_policies(html: &str) -> Vec<MetaCspPolicy> {
    if !ascii_contains(html.as_bytes(), b"<meta") {
        return Vec::new();
    }

    let tokens = scanner::scan(html);
    let mut policies = Vec::new();

    for tok in &tokens {
        let Token::StartTag { name_span, attrs, .. } = tok else {
            continue;
        };
        if !html[name_span.clone()].eq_ignore_ascii_case("meta") {
            continue;
        }

        let mut http_equiv: Option<&str> = None;
        let mut content: Option<&str> = None;
        for attr in attrs {
            let name = &html[attr.name_span.clone()];
            let Some(val) = &attr.value else {
                continue;
            };
            let v = html[val.value_span.clone()].trim();
            if name.eq_ignore_ascii_case("http-equiv") && http_equiv.is_none() {
                http_equiv = Some(v);
            } else if name.eq_ignore_ascii_case("content") && content.is_none() {
                content = Some(v);
            }
        }

        let Some(raw_equiv) = http_equiv else {
            continue;
        };
        let (decoded_equiv, equiv_unknown_entity) = decode_html_attr_entities(raw_equiv);
        let is_csp = decoded_equiv.eq_ignore_ascii_case("content-security-policy")
            || decoded_equiv.eq_ignore_ascii_case("content-security-policy-report-only");

        if equiv_unknown_entity {
            policies.push(MetaCspPolicy::Ambiguous);
            continue;
        }
        if !is_csp {
            continue;
        }

        if let Some(raw_content) = content {
            let (decoded_content, content_unknown_entity) = decode_html_attr_entities(raw_content);
            if content_unknown_entity {
                policies.push(MetaCspPolicy::Ambiguous);
            } else {
                policies.push(MetaCspPolicy::Decoded(decoded_content));
            }
        }
    }

    policies
}

/// Decodes numeric (`&#N;`, `&#xH;`) and common named HTML attribute character references.
/// Returns `(decoded, had_unknown_entity)`.
fn decode_html_attr_entities(raw: &str) -> (String, bool) {
    if !raw.contains('&') {
        return (raw.to_owned(), false);
    }

    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    let mut unknown = false;

    while i < len {
        if bytes[i] != b'&' {
            let end = next_char_end(raw, i);
            out.push_str(&raw[i..end]);
            i = end;
            continue;
        }

        let semi = bytes[i + 1..]
            .iter()
            .take(16)
            .position(|&b| b == b';')
            .map(|rel| i + 1 + rel);

        if let Some(semi_pos) = semi {
            let body = &raw[i + 1..semi_pos];
            if let Some(decoded_ch) = decode_single_entity(body) {
                out.push(decoded_ch);
                i = semi_pos + 1;
                continue;
            }
            if !body.is_empty() && body.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'#') {
                unknown = true;
            }
        } else if i + 1 < len && bytes[i + 1] == b'#' {
            // Semicolon-less numeric character reference (valid in HTML5, e.g. `&#39`).
            let mut j = i + 2;
            let is_hex = j < len && matches!(bytes[j], b'x' | b'X');
            if is_hex {
                j += 1;
            }
            let digits_start = j;
            while j < len
                && ((is_hex && bytes[j].is_ascii_hexdigit()) || (!is_hex && bytes[j].is_ascii_digit()))
            {
                j += 1;
            }
            if j > digits_start
                && let Some(ch) = decode_numeric_entity(&raw[digits_start..j], is_hex)
            {
                out.push(ch);
                i = j;
                continue;
            }
            unknown = true;
        }

        out.push('&');
        i += 1;
    }

    (out, unknown)
}

fn decode_single_entity(body: &str) -> Option<char> {
    if let Some(rest) = body.strip_prefix('#') {
        if let Some(hex) = rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
            return decode_numeric_entity(hex, true);
        }
        return decode_numeric_entity(rest, false);
    }

    match body {
        "apos" | "APOS" => Some('\''),
        "quot" | "QUOT" => Some('"'),
        "amp" | "AMP" => Some('&'),
        "lt" | "LT" => Some('<'),
        "gt" | "GT" => Some('>'),
        "semi" | "SEMI" => Some(';'),
        "colon" | "COLON" => Some(':'),
        "comma" | "COMMA" => Some(','),
        "Tab" => Some('\t'),
        "NewLine" => Some('\n'),
        _ => None,
    }
}

fn decode_numeric_entity(digits: &str, is_hex: bool) -> Option<char> {
    if digits.is_empty() {
        return None;
    }
    let radix = if is_hex { 16 } else { 10 };
    let code = u32::from_str_radix(digits, radix).ok()?;
    char::from_u32(code)
}

fn next_char_end(s: &str, idx: usize) -> usize {
    let mut end = idx + 1;
    while end < s.len() && !s.is_char_boundary(end) {
        end += 1;
    }
    end
}

fn csp_policy_allows_inline_css_hoist(policy: &str) -> bool {
    // A single header may hold comma-separated policies.
    for single in policy.split(',') {
        let mut style_attr: Option<Vec<&str>> = None;
        let mut style_elem: Option<Vec<&str>> = None;
        let mut style_src: Option<Vec<&str>> = None;
        let mut default_src: Option<Vec<&str>> = None;

        for directive in single.split(';') {
            let mut parts = directive.split_ascii_whitespace();
            let Some(name) = parts.next() else {
                continue;
            };
            let sources: Vec<&str> = parts.collect();
            if name.eq_ignore_ascii_case("style-src-attr") && style_attr.is_none() {
                style_attr = Some(sources);
            } else if name.eq_ignore_ascii_case("style-src-elem") && style_elem.is_none() {
                style_elem = Some(sources);
            } else if name.eq_ignore_ascii_case("style-src") && style_src.is_none() {
                style_src = Some(sources);
            } else if name.eq_ignore_ascii_case("default-src") && default_src.is_none() {
                default_src = Some(sources);
            }
        }

        let eff_attr = style_attr
            .as_deref()
            .or(style_src.as_deref())
            .or(default_src.as_deref());
        let eff_elem = style_elem
            .as_deref()
            .or(style_src.as_deref())
            .or(default_src.as_deref());

        let (Some(a), Some(e)) = (eff_attr, eff_elem) else {
            if eff_attr.is_some() != eff_elem.is_some() {
                return false;
            }
            continue;
        };

        if csp_list_has_nonce_or_hash(a) || csp_list_has_nonce_or_hash(e) {
            return false;
        }

        let a_allows = csp_list_allows_unsafe_inline(a);
        let e_allows = csp_list_allows_unsafe_inline(e);
        if a_allows != e_allows {
            return false;
        }
    }

    true
}

fn csp_list_has_nonce_or_hash(list: &[&str]) -> bool {
    list.iter().any(|tok| {
        let b = tok.as_bytes();
        ascii_starts_with(b, b"'nonce-")
            || ascii_starts_with(b, b"'sha256-")
            || ascii_starts_with(b, b"'sha384-")
            || ascii_starts_with(b, b"'sha512-")
            || tok.eq_ignore_ascii_case("'unsafe-hashes'")
    })
}

fn csp_list_allows_unsafe_inline(list: &[&str]) -> bool {
    list.iter().any(|tok| tok.eq_ignore_ascii_case("'unsafe-inline'"))
}

/// Returns `true` if a `Cache-Control` header value contains a top-level `directive`
/// (case-insensitive, ignoring commas inside quoted directive arguments per RFC 9111).
#[must_use]
pub fn cache_control_has_directive(value: &[u8], directive: &[u8]) -> bool {
    let mut found = false;
    for_each_cache_control_directive(value, |name, _| {
        if ascii_eq(name, directive) {
            found = true;
        }
    });
    found
}

/// Returns `true` if a `Cache-Control` header value specifies a top-level `directive=0`
/// (e.g. `max-age=0`).
#[must_use]
pub fn cache_control_directive_is_zero(value: &[u8], directive: &[u8]) -> bool {
    cache_control_directive_u64(value, directive) == Some(0)
}

/// Parses a top-level numeric `Cache-Control` directive value (e.g. `max-age=60` or `s-maxage=30`),
/// ignoring commas inside quoted directive arguments per RFC 9111.
#[must_use]
pub fn cache_control_directive_u64(value: &[u8], directive: &[u8]) -> Option<u64> {
    let mut parsed: Option<u64> = None;
    for_each_cache_control_directive(value, |name, raw_val| {
        if parsed.is_none()
            && ascii_eq(name, directive)
            && let Some(val) = raw_val
            && let Ok(s) = std::str::from_utf8(val)
            && let Ok(num) = s.parse::<u64>()
        {
            parsed = Some(num);
        }
    });
    parsed
}

/// Iterates over top-level RFC 9111 `Cache-Control` directives without splitting on commas inside
/// quoted-string values (`"..."` with `\` escapes).
fn for_each_cache_control_directive<'a>(value: &'a [u8], mut visit: impl FnMut(&'a [u8], Option<&'a [u8]>)) {
    let len = value.len();
    let mut i = 0;

    while i < len {
        while i < len && matches!(value[i], b' ' | b'\t' | b',') {
            i += 1;
        }
        if i >= len {
            break;
        }

        let name_start = i;
        while i < len && !matches!(value[i], b' ' | b'\t' | b'=' | b',') {
            i += 1;
        }
        let name = &value[name_start..i];

        while i < len && matches!(value[i], b' ' | b'\t') {
            i += 1;
        }

        let arg = if i < len && value[i] == b'=' {
            i += 1;
            while i < len && matches!(value[i], b' ' | b'\t') {
                i += 1;
            }
            if i < len && value[i] == b'"' {
                let inner_start = i + 1;
                i += 1;
                let mut escaped = false;
                while i < len {
                    if escaped {
                        escaped = false;
                        i += 1;
                        continue;
                    }
                    if value[i] == b'\\' {
                        escaped = true;
                        i += 1;
                        continue;
                    }
                    if value[i] == b'"' {
                        let slice = &value[inner_start..i];
                        i += 1;
                        // Advance to next comma.
                        while i < len && value[i] != b',' {
                            i += 1;
                        }
                        if !name.is_empty() {
                            visit(name, Some(slice));
                        }
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            let val_start = i;
            while i < len && value[i] != b',' {
                i += 1;
            }
            Some(trim_ows(&value[val_start..i]))
        } else {
            while i < len && value[i] != b',' {
                i += 1;
            }
            None
        };

        if !name.is_empty() {
            visit(name, arg);
        }
    }
}

/// Returns `true` if the `Content-Type` header value has media type essence `text/html`.
#[must_use]
pub fn is_html_content_type(value: &[u8]) -> bool {
    ascii_eq(media_type_essence(value), b"text/html")
}

/// Returns `true` if `value` is a JSON API `Content-Type` (`application/json` or
/// `application/vnd.api+json`).
#[must_use]
pub fn is_json_content_type(value: &[u8]) -> bool {
    let essence = media_type_essence(value);
    ascii_eq(essence, b"application/json") || ascii_eq(essence, b"application/vnd.api+json")
}

/// Returns `true` if `value` is an API `Content-Type` (`application/json`, `application/xml`,
/// `application/vnd.api+json`, and optionally `text/json`).
#[must_use]
pub fn is_api_content_type(value: &[u8], include_text_json: bool) -> bool {
    let essence = media_type_essence(value);
    ascii_eq(essence, b"application/json")
        || ascii_eq(essence, b"application/xml")
        || ascii_eq(essence, b"application/vnd.api+json")
        || (include_text_json && ascii_eq(essence, b"text/json"))
}

fn media_type_essence(value: &[u8]) -> &[u8] {
    let trimmed = trim_ows(value);
    let end = trimmed.iter().position(|&b| b == b';').unwrap_or(trimmed.len());
    trim_ows(&trimmed[..end])
}

fn trim_ows(value: &[u8]) -> &[u8] {
    let start = value
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t'))
        .unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|b| !matches!(b, b' ' | b'\t'))
        .map_or(start, |idx| idx + 1);
    &value[start..end]
}

fn ascii_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

fn ascii_starts_with(haystack: &[u8], prefix: &[u8]) -> bool {
    haystack.len() >= prefix.len() && ascii_eq(&haystack[..prefix.len()], prefix)
}

fn ascii_contains(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack
        .windows(needle.len())
        .any(|window| ascii_eq(window, needle))
}
