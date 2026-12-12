//! Response eligibility checks for HTML and API middlewares.
//!
//! Pure functions operating on HTTP status codes and header byte pairs, independent of any web
//! framework.

/// Returns `true` if a response with `status` and `headers` is eligible for HTML optimization.
///
/// Rejects:
/// - informational, bodyless, and partial statuses (`1xx`, `204`, `205`, `206`, `304`);
/// - downloads, byte ranges, trailers, chunked transfer encoding, and pre-computed validators or
///   digests (`Content-Disposition`, `Content-Range`, `Trailer`, `Transfer-Encoding`, `ETag`,
///   `Last-Modified`, `Content-MD5`, `Content-Digest`, `Repr-Digest`, `Digest`);
/// - non-`identity` `Content-Encoding`;
/// - `Content-Security-Policy` or `Content-Security-Policy-Report-Only` containing inline hashes
///   (`'sha256-'`, `'sha384-'`, `'sha512-'`);
/// - any `Content-Type` header whose media type essence is not `text/html`.
pub fn is_html_eligible(
    status: u16,
    headers: impl IntoIterator<Item = (impl AsRef<[u8]>, impl AsRef<[u8]>)>,
) -> bool {
    if (100..200).contains(&status) || matches!(status, 204 | 205 | 206 | 304) {
        return false;
    }

    const DISALLOWED_HEADERS: [&[u8]; 10] = [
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

    for (name, value) in headers {
        let name = name.as_ref();
        let value = value.as_ref();

        if DISALLOWED_HEADERS.iter().any(|h| ascii_eq(name, h)) {
            return false;
        }

        if ascii_eq(name, b"content-encoding") {
            if !ascii_eq(trim_ows(value), b"identity") {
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
        } else if ascii_eq(name, b"content-type") && !is_html_content_type(value) {
            return false;
        }
    }

    true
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

fn ascii_contains(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack
        .windows(needle.len())
        .any(|window| ascii_eq(window, needle))
}
