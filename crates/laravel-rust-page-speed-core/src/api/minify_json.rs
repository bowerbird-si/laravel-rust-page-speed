//! JSON minification helper.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\MinifyJson`.

use crate::{Limits, PageSpeedError};

/// Compacts valid JSON by removing insignificant whitespace while preserving Unicode characters
/// and unescaped slashes (`/`).
///
/// Equivalent to `MinifyJson::apply($buffer)` in PHP (without the upstream `JSON_NO_ERROR`
/// typo): returns `input` unchanged if it is not valid JSON.
pub fn minify_json(input: &str) -> Result<String, PageSpeedError> {
    minify_json_with_limits(input, &Limits::default())
}

/// Runs [`minify_json`] with explicit [`Limits`].
pub fn minify_json_with_limits(input: &str, limits: &Limits) -> Result<String, PageSpeedError> {
    limits.check_len(input.len())?;

    let Ok(value) = serde_json::from_str::<serde_json::Value>(input) else {
        return Ok(input.to_owned());
    };

    match serde_json::to_string(&value) {
        Ok(compact) => Ok(compact),
        Err(_) => Ok(input.to_owned()),
    }
}
