//! JSON minification helper.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\MinifyJson`.

use serde::de::IgnoredAny;

use crate::{Limits, PageSpeedError};

/// Compacts valid JSON by removing insignificant whitespace outside string literals while
/// preserving every token (strings, escapes, unescaped `/`, key order, and arbitrary-precision
/// numbers) verbatim.
///
/// Returns `input` unchanged if it is not valid JSON.
pub fn minify_json(input: &str) -> Result<String, PageSpeedError> {
    minify_json_with_limits(input, &Limits::default())
}

/// Runs [`minify_json`] with explicit [`Limits`].
pub fn minify_json_with_limits(input: &str, limits: &Limits) -> Result<String, PageSpeedError> {
    limits.check_len(input.len())?;

    // Strict RFC 8259 validation without allocating a DOM tree or rounding numbers.
    if serde_json::from_str::<IgnoredAny>(input).is_err() {
        return Ok(input.to_owned());
    }

    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            let next_end = next_char_end(input, i);
            out.push_str(&input[i..next_end]);
            i = next_end;
            continue;
        }

        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
            continue;
        }

        if b == b'"' {
            in_string = true;
        }
        let next_end = next_char_end(input, i);
        out.push_str(&input[i..next_end]);
        i = next_end;
    }

    Ok(out)
}

fn next_char_end(s: &str, idx: usize) -> usize {
    let mut end = idx + 1;
    while end < s.len() && !s.is_char_boundary(end) {
        end += 1;
    }
    end
}
