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
/// `content` attribute includes an inline hash (`'sha256-'`, `'sha384-'`, or `'sha512-'`).
#[must_use]
pub fn has_meta_csp_hashes(html: &str) -> bool {
    for policy in extract_meta_csp_policies(html) {
        let bytes = policy.as_bytes();
        if CSP_HASH_PREFIXES
            .iter()
            .any(|prefix| ascii_contains(bytes, prefix))
        {
            return true;
        }
    }
    false
}

/// Returns `true` if all `<meta http-equiv="Content-Security-Policy">` tags in `html` allow
/// hoisting inline `style="..."` attributes into a `<style>` element.
#[must_use]
pub fn meta_csp_allows_inline_css_hoist(html: &str) -> bool {
    for policy in extract_meta_csp_policies(html) {
        if !csp_policy_allows_inline_css_hoist(policy) {
            return false;
        }
    }
    true
}

fn extract_meta_csp_policies(html: &str) -> Vec<&str> {
    if !ascii_contains(html.as_bytes(), b"content-security-policy") {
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

        let mut is_csp = false;
        let mut content: Option<&str> = None;
        for attr in attrs {
            let name = &html[attr.name_span.clone()];
            let Some(val) = &attr.value else {
                continue;
            };
            let v = html[val.value_span.clone()].trim();
            if name.eq_ignore_ascii_case("http-equiv")
                && (v.eq_ignore_ascii_case("content-security-policy")
                    || v.eq_ignore_ascii_case("content-security-policy-report-only"))
            {
                is_csp = true;
            } else if name.eq_ignore_ascii_case("content") && content.is_none() {
                content = Some(v);
            }
        }

        if is_csp && let Some(policy) = content {
            policies.push(policy);
        }
    }

    policies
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

/// Returns `true` if a `Cache-Control` header value contains `directive` (case-insensitive,
/// matching bare directive names or `directive=...`).
#[must_use]
pub fn cache_control_has_directive(value: &[u8], directive: &[u8]) -> bool {
    for part in value.split(|&b| b == b',') {
        let trimmed = trim_ows(part);
        let name_end = trimmed.iter().position(|&b| b == b'=').unwrap_or(trimmed.len());
        let name = trim_ows(&trimmed[..name_end]);
        if ascii_eq(name, directive) {
            return true;
        }
    }
    false
}

/// Returns `true` if a `Cache-Control` header value specifies `directive=0` (e.g. `max-age=0`).
#[must_use]
pub fn cache_control_directive_is_zero(value: &[u8], directive: &[u8]) -> bool {
    for part in value.split(|&b| b == b',') {
        let trimmed = trim_ows(part);
        if let Some(eq) = trimmed.iter().position(|&b| b == b'=') {
            let name = trim_ows(&trimmed[..eq]);
            let val = trim_ows(&trimmed[eq + 1..]);
            let val = val
                .strip_prefix(b"\"")
                .and_then(|s| s.strip_suffix(b"\""))
                .unwrap_or(val);
            if ascii_eq(name, directive) && val == b"0" {
                return true;
            }
        }
    }
    false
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
