//! ETag generation and `If-None-Match` evaluation.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiETag`.

use sha1::Sha1;
use sha2::{Digest, Sha256};

/// Hash algorithm used to generate ETags (`laravel-page-speed.api.etag_algorithm`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EtagAlgorithm {
    /// MD5 digest (PHP default: `md5`).
    #[default]
    Md5,
    /// SHA-1 digest (`sha1`).
    Sha1,
    /// SHA-256 digest (`sha256`).
    Sha256,
}

impl EtagAlgorithm {
    /// Parses an algorithm name (`"md5"`, `"sha1"`, `"sha256"`, case-insensitive).
    ///
    /// Unknown values fall back to [`Self::Md5`], matching PHP's `match` default branch.
    #[must_use]
    pub fn from_config_str(value: &str) -> Self {
        if value.eq_ignore_ascii_case("sha1") {
            Self::Sha1
        } else if value.eq_ignore_ascii_case("sha256") {
            Self::Sha256
        } else {
            Self::Md5
        }
    }
}

/// Computes a quoted strong ETag (`"<hex>"`) for `body` using `algorithm`.
///
/// Equivalent to `ApiETag::generateETag($content)` in PHP.
#[must_use]
pub fn compute_etag(body: &[u8], algorithm: EtagAlgorithm) -> String {
    let digest = match algorithm {
        EtagAlgorithm::Md5 => hex::encode(md5_rfc1321(body)),
        EtagAlgorithm::Sha1 => {
            let mut hasher = Sha1::new();
            hasher.update(body);
            hex::encode(hasher.finalize())
        }
        EtagAlgorithm::Sha256 => {
            let mut hasher = Sha256::new();
            hasher.update(body);
            hex::encode(hasher.finalize())
        }
    };
    format!("\"{digest}\"")
}

/// Returns `true` if `if_none_match` matches `etag` per RFC 9110 §13.1.2 weak comparison.
///
/// Parses quoted entity-tags without splitting on commas inside quotes, so a `*` or `,` inside
/// a quoted opaque tag (such as `"a,*,b"`) is never mistaken for the wildcard `*`.
#[must_use]
pub fn etag_matches(if_none_match: &str, etag: &str) -> bool {
    etag_matches_header_bytes([if_none_match.as_bytes()], etag.as_bytes())
}

/// Returns whether the combined `If-None-Match` fields weakly match `etag`.
#[must_use]
pub fn etag_matches_headers<'a>(headers: impl IntoIterator<Item = &'a str>, etag: &str) -> bool {
    etag_matches_header_bytes(headers.into_iter().map(str::as_bytes), etag.as_bytes())
}

/// Evaluates the PHP `ApiETag` equivalent against raw HTTP header bytes per RFC 9110.
///
/// ```
/// use laravel_rust_page_speed_core::api::etag_matches_header_bytes;
///
/// assert!(etag_matches_header_bytes([b"W/\"\xff\"".as_slice()], b"\"\xff\""));
/// ```
#[must_use]
pub fn etag_matches_header_bytes<'a>(headers: impl IntoIterator<Item = &'a [u8]>, etag: &[u8]) -> bool {
    let mut headers = headers.into_iter();
    let Some(first) = headers.next() else {
        return false;
    };
    if trim_ows(first) == b"*" {
        return headers.next().is_none();
    }

    let target = strip_weak_prefix(trim_ows(etag));
    let mut matched = false;
    for field in std::iter::once(first).chain(headers) {
        let Some(field_matches) = match_tag_list(field, target) else {
            return false;
        };
        matched |= field_matches;
    }
    matched
}

fn match_tag_list(mut field: &[u8], target: &[u8]) -> Option<bool> {
    let mut matched = false;
    while !field.is_empty() {
        field = trim_start(field, |byte| matches!(byte, b' ' | b'\t' | b','));
        if field.is_empty() {
            break;
        }

        let tag = strip_weak_prefix(field);
        let opaque = tag.strip_prefix(b"\"")?;
        let end = opaque.iter().position(|&byte| byte == b'"')?;
        if !opaque[..end]
            .iter()
            .all(|&byte| matches!(byte, 0x21 | 0x23..=0x7e | 0x80..=0xff))
        {
            return None;
        }
        let (quoted, rest) = tag.split_at(end + 2);
        matched |= quoted == target;

        let rest = trim_ows(rest);
        if rest.is_empty() {
            break;
        }
        field = rest.strip_prefix(b",")?;
    }
    Some(matched)
}

fn trim_ows(bytes: &[u8]) -> &[u8] {
    let is_ows = |byte| matches!(byte, b' ' | b'\t');
    let bytes = trim_start(bytes, is_ows);
    let end = bytes.iter().rposition(|&byte| !is_ows(byte)).map_or(0, |i| i + 1);
    &bytes[..end]
}

fn trim_start(bytes: &[u8], skip: impl Fn(u8) -> bool) -> &[u8] {
    let start = bytes.iter().position(|&byte| !skip(byte)).unwrap_or(bytes.len());
    &bytes[start..]
}

fn strip_weak_prefix(tag: &[u8]) -> &[u8] {
    tag.strip_prefix(b"W/").unwrap_or(tag)
}

/// Pure safe Rust RFC 1321 MD5 implementation (used only for non-cryptographic HTTP ETag parity).
fn md5_rfc1321(input: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15,
        21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];

    let mut a0: u32 = 0x67452301;
    let mut b0: u32 = 0xefcdab89;
    let mut c0: u32 = 0x98badcfe;
    let mut d0: u32 = 0x10325476;

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(input.len() + 72);
    msg.extend_from_slice(input);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            m[i] = u32::from_le_bytes(*word);
        }

        let mut a = a0;
        let mut b = b0;
        let mut c = c0;
        let mut d = d0;

        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }

        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}
